import asyncio
import copy
import json
import logging
import os
import re
import time
import uuid
from typing import List, Optional
from pathlib import Path

from fastapi import (
    APIRouter,
    HTTPException,
    status,
    Depends,
    UploadFile,
    File,
    Form,
    Query,
)
from fastapi.responses import FileResponse, StreamingResponse
from pydantic import BaseModel, Field
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy import select, func, or_, false
from app.database import get_db
from app.config import settings
from app.schemas.transcription import (
    TranscriptionResponse,
    PaginatedTranscriptionResponse,
    SpeakersUpdate,
    NotesUpdate,
    TitleUpdate,
    SegmentSpeakerReassign,
    SegmentTextUpdate,
    SegmentTextsUpdate,
    TranscriptFindReplace,
    SpeakerMerge,
    SpeakerMatchDecision,
    SegmentSplit,
    SpeakerEnrollRequest,
    SpeakerEnrollResponse,
    VoiceSourcesResponse,
    ReviewCorrectionUpdate,
    ReviewSuggestionUpdate,
)
from app.schemas.search import (
    BatchIdsRequest,
    BatchPinRequest,
    BatchCollectionRequest,
    BatchShareRequest,
    BatchResultResponse,
)
from app.models.collection import Collection
from app.models.collection_transcription import CollectionTranscription
from app.models.resource_share import (
    ResourceShare,
    GranteeType,
    PermissionLevel,
)
from app.models.user_group import UserGroup, user_group_members
from app.models.transcription_pin import transcription_pins
from app.models.user import User, UserRole
from app.models.transcription import Transcription, TranscriptionStatus
from app.models.resource_share import ResourceType
from app.dependencies import get_current_user, get_current_user_or_api_key
from app.services.api_keys import SCOPE_RECORD, SCOPE_TRANSCRIBE
from app.services.transcription import TranscriptionService
from app.services.summary_queue import summary_queue
from app.services.permissions import PermissionService
from app.services import dictation, glossary, transcript_review
from app.services.llm import LLMError
from app.services.audio_concat import concat_audio_files, AudioConcatError
from app.services.word_realign import synthesize_words
from app.services.transcript_text import segment_with_text as _segment_with_text, full_text as _rebuild_full_text

logger = logging.getLogger(__name__)

router = APIRouter(prefix="/transcriptions", tags=["transcriptions"])


async def _enrich_with_permissions(
    transcription: Transcription,
    user: User,
    db: AsyncSession,
) -> dict:
    """Add ``permission_level`` and per-user ``is_pinned`` to a response."""
    level = await PermissionService.get_permission_level(
        db, user, ResourceType.transcription, transcription.id
    )
    data = TranscriptionResponse.model_validate(transcription).model_dump()
    data["permission_level"] = level
    # Per-user pin lookup. Lightweight: PK lookup on the join table.
    pin_res = await db.execute(
        select(transcription_pins.c.user_id).where(
            transcription_pins.c.user_id == user.id,
            transcription_pins.c.transcription_id == transcription.id,
        )
    )
    data["is_pinned"] = pin_res.scalars().first() is not None
    return data


@router.post("/upload", response_model=TranscriptionResponse, status_code=status.HTTP_201_CREATED)
async def upload_transcription(
    file: UploadFile = File(...),
    language: str = Form(None),
    auto_summarize: bool = Form(False),
    template_id: uuid.UUID = Form(None),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Upload audio file and create transcription."""
    # Normalize language: "auto" means let VoxHub auto-detect (omit param)
    if language and language.lower() == "auto":
        language = None

    # Validate file
    if not file.filename:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="No file provided",
        )

    # Save file
    try:
        stored_filename, original_filename = await TranscriptionService.save_uploaded_file(
            file, current_user.id
        )
    except Exception as e:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=f"Failed to save file: {str(e)}",
        )

    # Create transcription
    file_path = f"{settings.uploads_directory}/{current_user.id}/{stored_filename}"
    try:
        transcription = await TranscriptionService.create_transcription(
            db,
            user_id=current_user.id,
            file_path=file_path,
            stored_filename=stored_filename,
            original_filename=original_filename,
            language=language,
        )
    except Exception as e:
        raise HTTPException(
            status_code=status.HTTP_500_INTERNAL_SERVER_ERROR,
            detail=f"Failed to transcribe: {str(e)}",
        )

    # Auto-summarize if requested: queued, generated in the background
    if auto_summarize and template_id and transcription.text:
        try:
            await summary_queue.enqueue(db, transcription_id=transcription.id, template_id=template_id)
        except Exception as e:
            # Log error but don't fail the upload
            logger.error("Auto-summarization could not be queued: %s", e)

    return transcription


@router.post("/upload-stream")
async def upload_transcription_stream(
    file: UploadFile = File(...),
    language: str = Form(None),
    auto_summarize: bool = Form(False),
    template_id: uuid.UUID = Form(None),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Upload audio file and transcribe with SSE progress streaming.

    Returns a text/event-stream with events:
      - {"event": "progress", "status": "uploading|processing|completed", "progress": 0-100}
      - {"event": "complete", "transcription": { ... }}
      - {"event": "error", "message": "..."}
    """
    # Normalize language: "auto" means let VoxHub auto-detect (omit param)
    if language and language.lower() == "auto":
        language = None

    # Validate file
    if not file.filename:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="No file provided",
        )

    # Save file
    try:
        stored_filename, original_filename = await TranscriptionService.save_uploaded_file(
            file, current_user.id
        )
    except Exception as e:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=f"Failed to save file: {str(e)}",
        )

    file_path = f"{settings.uploads_directory}/{current_user.id}/{stored_filename}"

    # Use an asyncio.Queue to bridge the on_progress callback → SSE generator
    progress_queue: asyncio.Queue = asyncio.Queue()

    def on_progress(status_str: str, progress: float, stage: str = None):
        progress_queue.put_nowait(("progress", status_str, progress, stage))

    async def run_transcription():
        """Run the transcription and push the result/error into the queue."""
        try:
            transcription = await TranscriptionService.create_transcription(
                db,
                user_id=current_user.id,
                file_path=file_path,
                stored_filename=stored_filename,
                original_filename=original_filename,
                language=language,
                on_progress=on_progress,
            )

            # Auto-summarize if requested: queued, generated in the background
            if auto_summarize and template_id and transcription.text:
                try:
                    await summary_queue.enqueue(db, transcription_id=transcription.id, template_id=template_id)
                except Exception as e:
                    logger.error("Auto-summarization could not be queued: %s", e)

            progress_queue.put_nowait(("complete", transcription, None))
        except Exception as e:
            progress_queue.put_nowait(("error", str(e), None))

    async def event_generator():
        """SSE generator that yields progress events then the final result."""
        # Start the transcription task in the background
        task = asyncio.create_task(run_transcription())

        try:
            while True:
                try:
                    msg = await asyncio.wait_for(progress_queue.get(), timeout=1.0)
                except asyncio.TimeoutError:
                    # Send a keep-alive comment to prevent connection timeout
                    yield ": keep-alive\n\n"
                    continue

                event_type = msg[0]

                if event_type == "progress":
                    _, status_str, progress, stage = msg
                    data = json.dumps({
                        "event": "progress",
                        "status": status_str,
                        "progress": round(progress, 1),
                        "stage": stage,
                    })
                    yield f"data: {data}\n\n"

                elif event_type == "complete":
                    _, transcription, _ = msg
                    # Serialize the transcription via Pydantic
                    t_response = TranscriptionResponse.model_validate(transcription)
                    data = json.dumps({
                        "event": "complete",
                        "transcription": t_response.model_dump(mode="json"),
                        "stage": None,
                    })
                    yield f"data: {data}\n\n"
                    break

                elif event_type == "error":
                    _, error_msg, _ = msg
                    data = json.dumps({
                        "event": "error",
                        "message": error_msg,
                    })
                    yield f"data: {data}\n\n"
                    break
        finally:
            if not task.done():
                task.cancel()

    return StreamingResponse(
        event_generator(),
        media_type="text/event-stream",
        headers={
            "Cache-Control": "no-cache",
            "Connection": "keep-alive",
            "X-Accel-Buffering": "no",
        },
    )


@router.get("", response_model=PaginatedTranscriptionResponse)
async def list_transcriptions(
    skip: int = Query(0, ge=0),
    limit: int = Query(50, ge=1, le=200),
    sort: str = Query("newest", regex="^(newest|oldest)$"),
    filter: str = Query("all", regex="^(all|mine|shared)$"),
    recording_type: Optional[str] = Query(None, regex="^(record|whisper)$"),
    collection_id: Optional[List[str]] = Query(
        None, description="Repeatable; a collection id, or 'none' for transcriptions in none of your collections"
    ),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """List transcriptions. Supports filter: all (mine + shared), mine, shared.
    Optional recording_type filter: record, whisper.
    Optional collection_id filter (repeatable, any of them matches).

    Pinned items (per-user) always float to the top, regardless of the
    chosen sort order. Phase 6.2 → per-user pins in Phase 6 follow-up.
    """
    # LEFT JOIN to the per-user pin table so we can both order by pin and
    # return ``is_pinned`` cheaply in a single round-trip. ``pin_marker``
    # is non-null exactly when the current user has pinned the row.
    pin_marker = transcription_pins.c.transcription_id.label("pin_marker")
    pin_order = (
        select(transcription_pins.c.transcription_id)
        .where(transcription_pins.c.user_id == current_user.id)
    )
    secondary = (
        Transcription.created_at.desc()
        if sort == "newest"
        else Transcription.created_at.asc()
    )
    # Sort by "is this row's id in the user's pinned set", then by date.
    pinned_first = Transcription.id.in_(pin_order).desc()
    order = (pinned_first, secondary)

    if current_user.role == UserRole.admin:
        # Admins see everything
        query = select(Transcription).order_by(*order).offset(skip).limit(limit)
        count_query = select(func.count()).select_from(Transcription)
    else:
        # Get accessible IDs
        accessible_ids = await PermissionService.list_accessible_ids(
            db, current_user, ResourceType.transcription
        )

        if filter == "mine":
            query = (
                select(Transcription)
                .where(Transcription.user_id == current_user.id)
                .order_by(*order)
                .offset(skip)
                .limit(limit)
            )
            count_query = (
                select(func.count())
                .select_from(Transcription)
                .where(Transcription.user_id == current_user.id)
            )
        elif filter == "shared":
            shared_ids = [tid for tid in accessible_ids if tid not in
                          {r[0] for r in (await db.execute(
                              select(Transcription.id).where(Transcription.user_id == current_user.id)
                          ))}]
            query = (
                select(Transcription)
                .where(Transcription.id.in_(shared_ids))
                .order_by(*order)
                .offset(skip)
                .limit(limit)
            )
            count_query = (
                select(func.count())
                .select_from(Transcription)
                .where(Transcription.id.in_(shared_ids))
            )
        else:  # "all" — owned + shared
            query = (
                select(Transcription)
                .where(Transcription.id.in_(accessible_ids))
                .order_by(*order)
                .offset(skip)
                .limit(limit)
            )
            count_query = (
                select(func.count())
                .select_from(Transcription)
                .where(Transcription.id.in_(accessible_ids))
            )

    # Apply recording_type filter if specified
    if recording_type:
        type_condition = Transcription.recording_type == recording_type
        query = query.where(type_condition)
        count_query = count_query.where(type_condition)

    if collection_id:
        include_none = "none" in collection_id
        try:
            ids = [uuid.UUID(c) for c in collection_id if c != "none"]
        except ValueError:
            raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="Invalid collection_id")

        def in_collections(coll_ids):
            return (
                select(CollectionTranscription.transcription_id)
                .where(CollectionTranscription.collection_id.in_(coll_ids))
            )

        # Only the collections the user can see count, from both sides:
        # others may have filed the same transcription elsewhere.
        visible_collections = None
        if current_user.role != UserRole.admin:
            visible_collections = set(await PermissionService.list_accessible_ids(
                db, current_user, ResourceType.collection
            ))
            ids = [c for c in ids if c in visible_collections]
        conditions = []
        if ids:
            conditions.append(Transcription.id.in_(in_collections(ids)))
        if include_none:
            if visible_collections is None:
                filed = select(CollectionTranscription.transcription_id)
            else:
                filed = in_collections(visible_collections)
            conditions.append(Transcription.id.not_in(filed))
        if not conditions:  # only collections the user cannot see
            conditions.append(false())
        collection_condition = or_(*conditions)
        query = query.where(collection_condition)
        count_query = count_query.where(collection_condition)

    # Execute queries
    total = await db.scalar(count_query)
    result = await db.execute(query)
    transcriptions = result.scalars().all()

    # Resolve per-user pins in one round-trip and stamp ``is_pinned`` on
    # each response object before Pydantic serialization.
    if transcriptions:
        pinned_ids_res = await db.execute(
            select(transcription_pins.c.transcription_id).where(
                transcription_pins.c.user_id == current_user.id,
                transcription_pins.c.transcription_id.in_(
                    [t.id for t in transcriptions]
                ),
            )
        )
        pinned_ids = {row[0] for row in pinned_ids_res.all()}
    else:
        pinned_ids = set()

    items = []
    for t in transcriptions:
        data = TranscriptionResponse.model_validate(t).model_dump()
        data["is_pinned"] = t.id in pinned_ids
        items.append(data)

    return {
        "items": items,
        "total": total or 0,
        "skip": skip,
        "limit": limit,
    }


@router.get("/by-filenames", response_model=dict)
async def check_transcriptions_by_filenames(
    filenames: str = Query(..., description="Comma-separated list of original filenames"),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Check which filenames have existing transcriptions. Returns a mapping of filename -> transcription info."""
    filename_list = [f.strip() for f in filenames.split(",") if f.strip()]

    query = select(
        Transcription.original_filename,
        Transcription.id,
        Transcription.status,
        Transcription.title,
        Transcription.keep_audio,
        Transcription.audio_available,
    ).where(Transcription.original_filename.in_(filename_list))

    if current_user.role != UserRole.admin:
        # Include owned + accessible transcriptions
        accessible_ids = await PermissionService.list_accessible_ids(
            db, current_user, ResourceType.transcription
        )
        query = query.where(Transcription.id.in_(accessible_ids))

    result = await db.execute(query)
    rows = result.all()

    # Build mapping: filename -> {id, status, title, keep_audio, audio_available}
    mapping: dict = {}
    for row in rows:
        fname = row[0]
        # Keep the most recent (or completed) transcription per filename
        if fname not in mapping or row[2] == "completed":
            mapping[fname] = {
                "id": str(row[1]),
                "status": row[2],
                "title": row[3],
                "keep_audio": row[4],
                "audio_available": row[5],
            }

    return mapping


@router.post("/queue", response_model=TranscriptionResponse, status_code=status.HTTP_202_ACCEPTED)
async def queue_transcription(
    file: UploadFile = File(...),
    language: str = Form(None),
    keep_audio: bool = Form(False),
    auto_summarize: bool = Form(False),
    template_id: uuid.UUID = Form(None),
    review: bool = Form(False),
    recording_type: str = Form(None),
    num_speakers: Optional[int] = Form(None, ge=1, le=50),
    source_kind: Optional[str] = Form(None, max_length=16),
    source_device_serial: Optional[str] = Form(None, max_length=64),
    source_device_model: Optional[str] = Form(None, max_length=32),
    current_user: User = Depends(get_current_user_or_api_key(SCOPE_RECORD)),
    db: AsyncSession = Depends(get_db),
):
    """Upload audio file and add transcription to the background queue.
    Returns immediately with the transcription ID and queue position.
    Open to an API key that carries the "record" scope (the meeting recorder
    of the desktop app): the key adds the recording, it cannot read it back.
    Optional recording_type overrides auto-detection (for web uploads).
    Optional num_speakers is forwarded to the diarizer as an exact count.
    Optional review has the LLM put the vocabulary back in the transcript
    once it is there (ignored unless an admin allows reviews).
    Optional source_device_serial / source_device_model name the HiDock the
    file was pulled from; otherwise source_kind says whether the audio was
    uploaded ("upload"), recorded in the browser ("recording") or recorded
    by the desktop app during a meeting ("desktop")."""
    source_device_serial = (source_device_serial or "").strip() or None
    source_device_model = (source_device_model or "").strip() or None
    if source_device_serial:
        source_kind = "device"
    elif source_kind not in ("upload", "recording", "desktop"):
        source_kind = None
    # Enforce admin keep_audio setting
    if keep_audio:
        from app.models.app_settings import AppSetting
        ka_result = await db.execute(
            select(AppSetting).where(AppSetting.key == "keep_audio_enabled")
        )
        ka_setting = ka_result.scalars().first()
        if ka_setting and ka_setting.value.lower() != "true":
            keep_audio = False  # silently override if admin disabled

    if language and language.lower() == "auto":
        language = None

    if not file.filename:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="No file provided")

    try:
        stored_filename, original_filename = await TranscriptionService.save_uploaded_file(
            file, current_user.id
        )
    except Exception as e:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail=f"Failed to save file: {str(e)}")

    # Create transcription record with pending status
    from app.services.transcription import detect_recording_type
    from app.models.transcription import RecordingType as RT
    if recording_type in ("record", "whisper"):
        rec_type = RT(recording_type)
    else:
        rec_type = detect_recording_type(original_filename)

    transcription = Transcription(
        user_id=current_user.id,
        filename=stored_filename,
        original_filename=original_filename,
        recording_type=rec_type,
        language=language,
        num_speakers=num_speakers if rec_type != RT.whisper else None,
        status=TranscriptionStatus.pending,
        keep_audio=keep_audio,
        audio_available=True,
        auto_summarize=auto_summarize,
        auto_summarize_template_id=template_id,
        review_requested=review,
        source_kind=source_kind,
        source_device_serial=source_device_serial,
        source_device_model=source_device_model if source_device_serial else None,
    )
    db.add(transcription)
    await db.commit()
    await db.refresh(transcription)

    # Enqueue it
    from app.services.queue import transcription_queue
    queue_position = await transcription_queue.enqueue(transcription.id)

    # Re-fetch to get updated fields
    await db.refresh(transcription)

    return TranscriptionResponse.model_validate(transcription)


@router.get("/queue/status")
async def get_queue_status(
    current_user: User = Depends(get_current_user),
):
    """Get the current queue status (all items being processed/waiting)."""
    from app.services.queue import transcription_queue
    status_data = await transcription_queue.get_queue_status()

    return {
        "queue": [TranscriptionResponse.model_validate(t) for t in status_data["queue"]],
        "total_in_queue": status_data["total_in_queue"],
        "currently_processing": (
            TranscriptionResponse.model_validate(status_data["currently_processing"])
            if status_data["currently_processing"] else None
        ),
    }


@router.get("/queue/my")
async def get_my_queue_items(
    current_user: User = Depends(get_current_user),
):
    """Get the current user's queued/processing transcriptions."""
    from app.services.queue import transcription_queue
    items = await transcription_queue.get_user_queue_items(current_user.id)
    return [TranscriptionResponse.model_validate(t) for t in items]


@router.get("/queue/stream/{transcription_id}")
async def stream_queue_status(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """SSE stream for real-time status updates of a queued transcription."""
    # Verify user owns or has access to this transcription
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "read"
    )
    if not has_access:
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Not authorized")

    from app.services.queue import transcription_queue

    # If already completed or failed, return immediately
    if transcription.status in (TranscriptionStatus.completed, TranscriptionStatus.failed):
        async def immediate_response():
            data = json.dumps({
                "event": str(transcription.status.value),
                "status": str(transcription.status.value),
                "progress": transcription.progress or (100 if transcription.status == TranscriptionStatus.completed else 0),
                "stage": transcription.progress_stage,
            })
            yield f"data: {data}\n\n"

        return StreamingResponse(
            immediate_response(),
            media_type="text/event-stream",
            headers={"Cache-Control": "no-cache", "Connection": "keep-alive", "X-Accel-Buffering": "no"},
        )

    # Subscribe to updates
    sub_queue = transcription_queue.subscribe(transcription_id)

    async def event_generator():
        try:
            # Send current state first
            data = json.dumps({
                "event": "status",
                "status": str(transcription.status.value),
                "progress": transcription.progress or 0,
                "stage": transcription.progress_stage,
                "queue_position": transcription.queue_position,
            })
            yield f"data: {data}\n\n"

            while True:
                try:
                    msg = await asyncio.wait_for(sub_queue.get(), timeout=15.0)
                    data = json.dumps(msg)
                    yield f"data: {data}\n\n"

                    # Stop streaming after terminal events
                    if msg.get("event") in ("completed", "failed", "cancelled"):
                        break
                except asyncio.TimeoutError:
                    yield ": keep-alive\n\n"
        finally:
            transcription_queue.unsubscribe(transcription_id, sub_queue)

    return StreamingResponse(
        event_generator(),
        media_type="text/event-stream",
        headers={"Cache-Control": "no-cache", "Connection": "keep-alive", "X-Accel-Buffering": "no"},
    )


@router.post("/queue/cancel/{transcription_id}")
async def cancel_queued_transcription(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
):
    """Cancel a queued or processing transcription. Users can only cancel their own jobs."""
    from app.services.queue import transcription_queue
    success = await transcription_queue.cancel(transcription_id, current_user.id)
    if not success:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="Cannot cancel this transcription. It may not exist, not be yours, or already be finished."
        )
    return {"status": "cancelled", "transcription_id": str(transcription_id)}


@router.get("/queue/voxhub-info")
async def get_voxhub_queue_info(
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Get VoxHub server queue info (how many jobs are pending/processing).
    Also returns the user's current VoxHub job position if they have one."""
    from app.services.transcription import TranscriptionService

    voxhub_info = await TranscriptionService.get_voxhub_queue_info(db)

    # Find this user's active transcriptions to calculate their position
    result = await db.execute(
        select(Transcription).where(
            Transcription.user_id == current_user.id,
            Transcription.status.in_([TranscriptionStatus.queued, TranscriptionStatus.processing]),
        )
    )
    user_transcriptions = result.scalars().all()

    user_job_ids = {t.voxhub_job_id for t in user_transcriptions if t.voxhub_job_id}

    # Calculate jobs ahead of user's first job
    jobs_ahead = 0
    voxhub_jobs = voxhub_info.get("jobs", [])
    if user_job_ids and voxhub_jobs:
        # Jobs are sorted newest-first; find the user's job and count pending/processing before it
        for job in reversed(voxhub_jobs):
            if job.get("id") in user_job_ids:
                break
            if job.get("status") in ("pending", "processing"):
                jobs_ahead += 1

    counts = voxhub_info.get("counts", {})
    return {
        "pending": counts.get("pending", 0),
        "processing": counts.get("processing", 0),
        "total": voxhub_info.get("total", 0),
        "jobs_ahead": jobs_ahead,
    }


@router.get("/audio/{transcription_id}")
async def get_transcription_audio(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Serve the audio file for a transcription (if kept and available)."""
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "read"
    )
    if not has_access:
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Not authorized")

    if not transcription.audio_available:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Audio file not available")

    file_path = Path(settings.uploads_directory) / str(transcription.user_id) / transcription.filename
    if not file_path.exists():
        # Mark as unavailable in DB
        transcription.audio_available = False
        await db.commit()
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Audio file not found on disk")

    # Determine media type from extension
    ext = file_path.suffix.lower()
    media_types = {
        ".mp3": "audio/mpeg", ".wav": "audio/wav", ".m4a": "audio/mp4",
        ".ogg": "audio/ogg", ".flac": "audio/flac", ".webm": "audio/webm",
        ".hda": "application/octet-stream",
    }
    media_type = media_types.get(ext, "application/octet-stream")

    return FileResponse(
        path=str(file_path),
        media_type=media_type,
        filename=transcription.original_filename,
    )


@router.patch("/keep-audio/{transcription_id}", response_model=TranscriptionResponse)
async def toggle_keep_audio(
    transcription_id: uuid.UUID,
    keep_audio: bool = Query(...),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Toggle the keep_audio flag for a transcription. If turning off, deletes the audio file."""
    # Enforce admin keep_audio setting when enabling
    if keep_audio:
        from app.models.app_settings import AppSetting
        ka_result = await db.execute(
            select(AppSetting).where(AppSetting.key == "keep_audio_enabled")
        )
        ka_setting = ka_result.scalars().first()
        if ka_setting and ka_setting.value.lower() != "true":
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail="Keeping audio is disabled by administrator"
            )

    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Not authorized")

    transcription.keep_audio = keep_audio

    # If turning off keep_audio on a completed transcription, delete the file
    if not keep_audio and transcription.status == TranscriptionStatus.completed:
        file_path = Path(settings.uploads_directory) / str(transcription.user_id) / transcription.filename
        if file_path.exists():
            os.remove(str(file_path))
        transcription.audio_available = False

    await db.commit()
    await db.refresh(transcription)
    return transcription


@router.post("/{transcription_id}/audio", response_model=TranscriptionResponse)
async def attach_transcription_audio(
    transcription_id: uuid.UUID,
    file: UploadFile = File(...),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Re-attach the audio of an already transcribed recording.

    Used when a recording was transcribed with keep_audio off and the user
    later wants the audio on the server (playback without the HiDock, voice
    enrolment from audio, benchmark references). The frontend pulls the file
    from the device over WebUSB and posts it here. The file is stored under
    the transcription's existing ``filename`` so ``GET /audio/{id}`` keeps
    working unchanged.
    """
    from app.models.app_settings import AppSetting

    ka_result = await db.execute(
        select(AppSetting).where(AppSetting.key == "keep_audio_enabled")
    )
    ka_setting = ka_result.scalars().first()
    if ka_setting and ka_setting.value.lower() != "true":
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Keeping audio is disabled by administrator",
        )

    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Not authorized")

    if transcription.status != TranscriptionStatus.completed:
        raise HTTPException(
            status_code=status.HTTP_409_CONFLICT,
            detail="Audio can only be attached to a completed transcription",
        )

    if not file.filename:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="No file provided")
    if Path(file.filename).name != transcription.original_filename:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=(
                f"Filename mismatch: this transcription was made from "
                f"'{transcription.original_filename}', got '{file.filename}'"
            ),
        )

    file_path = Path(settings.uploads_directory) / str(transcription.user_id) / transcription.filename
    if transcription.audio_available and file_path.exists():
        raise HTTPException(
            status_code=status.HTTP_409_CONFLICT,
            detail="Audio is already stored on the server for this transcription",
        )

    file_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = file_path.with_name(file_path.name + ".part")
    try:
        with open(tmp_path, "wb") as out:
            while True:
                chunk = await file.read(1024 * 1024)
                if not chunk:
                    break
                out.write(chunk)
        if tmp_path.stat().st_size == 0:
            raise ValueError("empty file")
        os.replace(str(tmp_path), str(file_path))
    except Exception as e:
        if tmp_path.exists():
            os.remove(str(tmp_path))
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=f"Failed to save file: {str(e)}",
        )

    transcription.keep_audio = True
    transcription.audio_available = True
    await db.commit()
    await db.refresh(transcription)
    return transcription


@router.get("/{transcription_id}", response_model=TranscriptionResponse)
async def get_transcription(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Get a single transcription."""
    transcription = await TranscriptionService.get_transcription(db, transcription_id)

    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail="Transcription not found",
        )

    # Check authorization via PermissionService
    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "read"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to view this transcription",
        )

    return await _enrich_with_permissions(transcription, current_user, db)


@router.patch("/{transcription_id}/speakers", response_model=TranscriptionResponse)
async def update_speakers(
    transcription_id: uuid.UUID,
    speakers_update: SpeakersUpdate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Update speaker mappings for a transcription."""
    transcription = await TranscriptionService.get_transcription(db, transcription_id)

    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail="Transcription not found",
        )

    # Check write authorization
    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )

    updated = await TranscriptionService.update_speakers(
        db, transcription_id, speakers_update.speakers
    )
    return updated


@router.patch("/{transcription_id}/notes", response_model=TranscriptionResponse)
async def update_notes(
    transcription_id: uuid.UUID,
    notes_update: NotesUpdate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Update notes for a transcription."""
    transcription = await TranscriptionService.get_transcription(db, transcription_id)

    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail="Transcription not found",
        )

    # Check write authorization
    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )

    updated = await TranscriptionService.update_notes(db, transcription_id, notes_update.notes)
    return updated


@router.patch("/{transcription_id}/title", response_model=TranscriptionResponse)
async def update_title(
    transcription_id: uuid.UUID,
    title_update: TitleUpdate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Update title for a transcription."""
    transcription = await TranscriptionService.get_transcription(db, transcription_id)

    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail="Transcription not found",
        )

    # Check write authorization
    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )

    updated = await TranscriptionService.update_title(db, transcription_id, title_update.title)
    return updated


def _register_speaker(speakers: Optional[dict], label: str, display_name: Optional[str]) -> dict:
    """Return a copy of the `speakers` map that knows `label`.

    A label created from the UI ("+ New speaker") gets `display_name` as its
    name; an existing label keeps whatever name it already has.
    """
    out = dict(speakers or {})
    if label not in out:
        out[label] = (display_name or "").strip() or label
    return out


@router.patch("/{transcription_id}/segments/reassign-speaker", response_model=TranscriptionResponse)
async def reassign_segment_speaker(
    transcription_id: uuid.UUID,
    reassign: SegmentSpeakerReassign,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Reassign the speaker of specific segments to a different speaker."""
    transcription = await TranscriptionService.get_transcription(db, transcription_id)

    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail="Transcription not found",
        )

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )

    new_speaker = reassign.new_speaker.strip()
    if not new_speaker:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="new_speaker must not be empty")

    segments = list(transcription.segments or [])
    for idx in reassign.segment_indices:
        if 0 <= idx < len(segments):
            segments[idx] = {**segments[idx], "speaker": new_speaker}

    transcription.segments = segments
    transcription.speakers = _register_speaker(
        transcription.speakers, new_speaker, reassign.new_speaker_name
    )
    await db.commit()
    await db.refresh(transcription)
    return transcription


@router.patch("/{transcription_id}/speakers/merge", response_model=TranscriptionResponse)
async def merge_speakers(
    transcription_id: uuid.UUID,
    merge: SpeakerMerge,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Merge speaker `source` into `target`.

    Every segment labelled `source` is relabelled `target`; `source` is
    removed from the speakers dict and from the identification results. This
    is the fix for pyannote's most common error (one person split into two
    labels), which per-segment reassignment makes tedious.
    """
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )

    source, target = merge.source.strip(), merge.target.strip()
    if not source or not target or source == target:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="source and target must differ")

    segments = list(transcription.segments or [])
    labels = {seg.get("speaker") for seg in segments}
    if source not in labels:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail=f"Speaker {source} not found")
    if target not in labels:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail=f"Speaker {target} not found")

    merged = []
    for seg in segments:
        if seg.get("speaker") == source:
            seg = {**seg, "speaker": target}
        merged.append(seg)

    # Adjacent segments of the now-same speaker with a short gap read better
    # as one turn; keep words in order when both carry them.
    compacted = []
    for seg in merged:
        prev = compacted[-1] if compacted else None
        if (
            prev is not None
            and prev.get("speaker") == target
            and seg.get("speaker") == target
            and seg.get("start") is not None and prev.get("end") is not None
            and 0 <= float(seg["start"]) - float(prev["end"]) < 1.0
        ):
            joined = {**prev, "end": seg.get("end", prev.get("end")),
                      "text": f"{prev.get('text', '').rstrip()} {seg.get('text', '').lstrip()}".strip()}
            if prev.get("words") or seg.get("words"):
                joined["words"] = list(prev.get("words") or []) + list(seg.get("words") or [])
            if prev.get("confidence") is not None and seg.get("confidence") is not None:
                joined["confidence"] = round((prev["confidence"] + seg["confidence"]) / 2, 3)
            compacted[-1] = joined
        else:
            compacted.append(seg)

    speakers = dict(transcription.speakers or {})
    speakers.pop(source, None)
    speakers.setdefault(target, target)
    matches = dict(transcription.speaker_matches or {})
    matches.pop(source, None)

    transcription.segments = compacted
    transcription.speakers = speakers
    transcription.speaker_matches = matches or None
    transcription.text = " ".join(
        seg.get("text", "").strip() for seg in compacted if seg.get("text", "").strip()
    )
    await db.commit()
    await db.refresh(transcription)
    return transcription


@router.post("/{transcription_id}/speakers/{speaker_label}/match", response_model=TranscriptionResponse)
async def decide_speaker_match(
    transcription_id: uuid.UUID,
    speaker_label: str,
    decision: SpeakerMatchDecision,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Confirm or reject an automatic voice-fingerprint identification.

    * ``reject`` restores the generic label as display name and marks the
      match ``rejected`` (it will not be suggested again for this recording).
    * ``confirm`` marks it ``confirmed``. With ``enroll=true`` and the audio
      still available, this speaker's own segments are cut out of the
      recording and enrolled as an additional voice profile for the matched
      user, so identification improves with every confirmed meeting.
    """
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )

    matches = dict(transcription.speaker_matches or {})
    match = dict(matches.get(speaker_label) or {})
    if not match or not (match.get("user_id") or match.get("person_id")):
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail=f"No automatic identification recorded for {speaker_label}",
        )

    speakers = dict(transcription.speakers or {})
    if decision.action == "reject":
        match["status"] = "rejected"
        if speakers.get(speaker_label) == match.get("display_name"):
            speakers[speaker_label] = speaker_label
    else:
        match["status"] = "confirmed"
        if match.get("display_name"):
            speakers[speaker_label] = match["display_name"]

    # Persist the verdict first: a failed enrolment must not undo it.
    matches[speaker_label] = match
    transcription.speaker_matches = matches
    transcription.speakers = speakers
    await db.commit()

    if decision.action == "confirm" and decision.enroll:
        from app.services import speaker_identification as si
        audio_path = f"{settings.uploads_directory}/{transcription.user_id}/{transcription.filename}"
        try:
            embedding, source = await si.obtain_speaker_embedding(
                db, transcription, speaker_label, audio_path
            )
            label = f"From: {transcription.title or transcription.original_filename}"[:255]
            if match.get("person_id"):
                # One sample more for a named person: only the one who named them adds to it
                person = await si.get_person(db, current_user.id, uuid.UUID(match["person_id"]))
                if person is None:
                    raise LookupError("this voice is not one of your known voices")
                await si.create_voice_profile(db, None, embedding, label, person_id=person.id)
            else:
                await si.create_voice_profile(
                    db, user_id=uuid.UUID(match["user_id"]), embedding=embedding, label=label
                )
            logger.info(
                "Enrolled %s (%s) from transcription %s for %s",
                speaker_label, source, transcription_id,
                f"person {match['person_id']}" if match.get("person_id") else f"user {match['user_id']}",
            )
            matches[speaker_label] = {**match, "enrolled_as": label}
            transcription.speaker_matches = dict(matches)
            await db.commit()
        except LookupError as e:
            raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=f"Identification confirmed, but: {e}")
        except Exception as e:
            raise HTTPException(
                status_code=status.HTTP_502_BAD_GATEWAY,
                detail=f"Identification confirmed, but enrolling the voice sample failed: {e}",
            )

    await db.refresh(transcription)
    return transcription


@router.get("/{transcription_id}/speakers/voice-sources", response_model=VoiceSourcesResponse)
async def get_voice_sources(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """For each speaker: can it be saved as a voice profile, and from what?

    ``stored`` = a retained embedding exists (works without audio),
    ``audio`` = the recording is still on the server and can be cut,
    ``null`` = nothing usable.
    """
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")
    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "read"
    )
    if not has_access:
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Not authorized")

    from app.services import speaker_identification as si
    fingerprinting = await si.is_feature_enabled(db)
    retention = await si.is_retention_enabled(db)
    stored = set(await si.list_stored_embedding_labels(db, transcription_id)) if fingerprinting else set()
    audio_path = f"{settings.uploads_directory}/{transcription.user_id}/{transcription.filename}"
    audio_ok = bool(transcription.audio_available) and os.path.exists(audio_path)

    labels = {seg.get("speaker") for seg in (transcription.segments or []) if seg.get("speaker")}
    sources = {}
    for label in sorted(labels):
        if not fingerprinting:
            sources[label] = None
        elif label in stored:
            sources[label] = "stored"
        elif audio_ok:
            sources[label] = "audio"
        else:
            sources[label] = None
    return VoiceSourcesResponse(
        fingerprinting_enabled=fingerprinting,
        retention_enabled=retention,
        audio_available=audio_ok,
        sources=sources,
    )


@router.post("/{transcription_id}/speakers/{speaker_label}/enroll", response_model=SpeakerEnrollResponse)
async def enroll_speaker_from_transcription(
    transcription_id: uuid.UUID,
    speaker_label: str,
    body: SpeakerEnrollRequest,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Save one speaker of this transcription as a voice profile.

    Uses the retained embedding when the admin enabled retention, otherwise
    cuts the speaker's segments out of the audio (if still available) and
    asks VoxHub for an embedding. Enrolling yourself needs read access to the
    transcription; enrolling another user needs the admin role.

    With ``person_name`` the voice is kept for someone who has no account,
    under that name: one of the current user's known voices, looked for in
    the transcriptions that user owns. The same name again (whatever the
    case) adds a sample to the same person.
    """
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")
    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "read"
    )
    if not has_access:
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Not authorized")

    from app.services import speaker_identification as si
    if not await si.is_feature_enabled(db):
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Voice fingerprinting is disabled by the administrator")

    person_name = target = target_user_id = None
    if body.person_name is not None:
        if body.user_id:
            raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="Give a user or a name, not both")
        try:
            person_name = si.clean_person_name(body.person_name)
        except ValueError as e:
            raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail=str(e))
    else:
        target_user_id = body.user_id or current_user.id
        if target_user_id != current_user.id and current_user.role != UserRole.admin:
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail="Only an administrator can enrol a voice for another user",
            )
        target = (await db.execute(select(User).where(User.id == target_user_id, User.is_active == True))).scalars().first()  # noqa: E712
        if target is None:
            raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Target user not found")

    labels = {seg.get("speaker") for seg in (transcription.segments or [])}
    if speaker_label not in labels:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail=f"Speaker {speaker_label} not found")

    audio_path = f"{settings.uploads_directory}/{transcription.user_id}/{transcription.filename}"
    try:
        embedding, source = await si.obtain_speaker_embedding(db, transcription, speaker_label, audio_path)
    except LookupError as e:
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=str(e))
    except Exception as e:
        raise HTTPException(status_code=status.HTTP_502_BAD_GATEWAY, detail=f"Embedding extraction failed: {e}")

    label = (body.label or f"From: {transcription.title or transcription.original_filename}")[:255]
    if person_name:
        person = await si.get_or_create_person(db, current_user.id, person_name)
        person_id, display_name = person.id, person.name
        profile = await si.create_voice_profile(db, None, embedding, label, person_id=person_id)
        who = {"person_id": str(person_id)}
        # The name was given to this speaker, so it replaces what was there;
        # but only someone who may edit the transcription changes what it shows
        may_edit = await PermissionService.check_access(
            db, current_user, ResourceType.transcription, transcription_id, "write"
        )
        rename = True
    else:
        profile = await si.create_voice_profile(db, user_id=target_user_id, embedding=embedding, label=label)
        person_id, display_name = None, target.display_name or target.email
        who = {"user_id": str(target_user_id)}
        may_edit, rename = True, False  # only a speaker that has no name yet

    if may_edit:
        # Reflect it in the identification metadata so the UI shows a confirmed badge.
        matches = dict(transcription.speaker_matches or {})
        before = {k: v for k, v in (matches.get(speaker_label) or {}).items() if k not in ("user_id", "person_id")}
        matches[speaker_label] = {
            **before,
            "profile_id": str(profile.id),
            **who,
            "display_name": display_name,
            "status": "confirmed",
            "enrolled_as": label,
        }
        speakers = dict(transcription.speakers or {})
        if rename or speakers.get(speaker_label, speaker_label) == speaker_label:
            speakers[speaker_label] = display_name
        transcription.speaker_matches = matches
        transcription.speakers = speakers
        await db.commit()

    # Ids only: a person's name does not belong in the logs
    logger.info(
        "Enrolled %s from transcription %s (%s) for %s",
        speaker_label, transcription_id, source, f"person {person_id}" if person_id else f"user {target_user_id}",
    )
    return SpeakerEnrollResponse(
        profile_id=profile.id, user_id=target_user_id, person_id=person_id,
        person_name=display_name if person_id else None, label=label, source=source,
    )


@router.patch("/{transcription_id}/segments/split", response_model=TranscriptionResponse)
async def split_segment(
    transcription_id: uuid.UUID,
    split: SegmentSplit,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Split a segment in two before whitespace token `word_index`.

    With word timestamps (wordalign) the boundary is exact. Without them
    (legacy pipeline, older transcripts) the tokens of the segment are spread
    evenly over its time span, so the boundary is approximate; the two halves
    are then stored without `words` so nothing pretends to be aligned.

    The second half takes `new_speaker` when given (registered in `speakers`
    with `new_speaker_name` if it is new), otherwise it keeps the original
    speaker so the user can reassign it afterwards. This is how a diarization
    error inside one segment ("...d'accord. Alors moi je pense" where the
    second sentence is someone else) gets fixed precisely.
    """
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found")

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )

    segments = list(transcription.segments or [])
    if split.segment_index < 0 or split.segment_index >= len(segments):
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="segment_index out of range")
    seg = segments[split.segment_index]
    words = list(seg.get("words") or [])
    aligned = len(words) >= 2
    if not aligned:
        words = synthesize_words(str(seg.get("text") or ""), float(seg.get("start") or 0.0),
                                 float(seg.get("end") or 0.0))
    if len(words) < 2:
        raise HTTPException(
            status_code=status.HTTP_409_CONFLICT,
            detail="This segment has fewer than two words, nothing to split",
        )
    if split.word_index <= 0 or split.word_index >= len(words):
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="word_index out of range")

    left_words, right_words = words[:split.word_index], words[split.word_index:]

    def _conf(ws):
        scores = [w.get("score") for w in ws if w.get("score")]
        return round(sum(scores) / len(scores), 3) if scores else seg.get("confidence")

    new_speaker = (split.new_speaker or "").strip() or None
    left = {
        **seg,
        "end": left_words[-1]["end"],
        "text": " ".join(w["word"] for w in left_words),
        "confidence": _conf(left_words),
    }
    right = {
        **seg,
        "start": right_words[0]["start"],
        "text": " ".join(w["word"] for w in right_words),
        "confidence": _conf(right_words),
        "speaker": new_speaker or seg.get("speaker"),
    }
    if aligned:
        left["words"], right["words"] = left_words, right_words
    else:
        left.pop("words", None)
        right.pop("words", None)
    segments[split.segment_index:split.segment_index + 1] = [left, right]

    speakers = dict(transcription.speakers or {})
    if new_speaker:
        speakers = _register_speaker(speakers, new_speaker, split.new_speaker_name)

    transcription.segments = segments
    transcription.speakers = speakers
    await db.commit()
    await db.refresh(transcription)
    return transcription


async def _writable_transcription(
    db: AsyncSession, transcription_id: uuid.UUID, current_user: User
) -> Transcription:
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail="Transcription not found",
        )
    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "write"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to update this transcription",
        )
    return transcription


@router.patch("/{transcription_id}/segments/update-text", response_model=TranscriptionResponse)
async def update_segment_text(
    transcription_id: uuid.UUID,
    update: SegmentTextUpdate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Update the text of a specific segment (e.g. to fix a mis-transcribed word)."""
    transcription = await _writable_transcription(db, transcription_id, current_user)

    segments = list(transcription.segments or [])
    if update.segment_index < 0 or update.segment_index >= len(segments):
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=f"Segment index {update.segment_index} out of range (0-{len(segments) - 1})",
        )

    segments[update.segment_index] = _segment_with_text(segments[update.segment_index], update.text)
    transcription.segments = segments
    transcription.text = _rebuild_full_text(segments)

    await db.commit()
    await db.refresh(transcription)
    return transcription


@router.patch("/{transcription_id}/segments/texts", response_model=TranscriptionResponse)
async def update_segment_texts(
    transcription_id: uuid.UUID,
    payload: SegmentTextsUpdate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Set the text of several segments in one go.

    Used by the transcript editor to undo an edit or a find-and-replace
    (it sends the previous text of every segment the operation touched).
    """
    transcription = await _writable_transcription(db, transcription_id, current_user)

    segments = list(transcription.segments or [])
    for item in payload.updates:
        if item.segment_index < 0 or item.segment_index >= len(segments):
            raise HTTPException(
                status_code=status.HTTP_400_BAD_REQUEST,
                detail=f"Segment index {item.segment_index} out of range (0-{len(segments) - 1})",
            )
    for item in payload.updates:
        segments[item.segment_index] = _segment_with_text(segments[item.segment_index], item.text)
    transcription.segments = segments
    transcription.text = _rebuild_full_text(segments)

    await db.commit()
    await db.refresh(transcription)
    return transcription


@router.patch("/{transcription_id}/find-replace", response_model=TranscriptionResponse)
async def find_and_replace(
    transcription_id: uuid.UUID,
    payload: TranscriptFindReplace,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Find and replace a word or pattern across all segments of a transcription.

    ``segment_indices`` restricts the replacement to those segments (a single
    "replace this one" from the editor sends one index).
    """
    transcription = await _writable_transcription(db, transcription_id, current_user)

    if not payload.find:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="Search term cannot be empty",
        )

    segments = list(transcription.segments or [])
    only = set(payload.segment_indices) if payload.segment_indices is not None else None
    total_replacements = 0

    for i, seg in enumerate(segments):
        if only is not None and i not in only:
            continue
        text = seg.get("text", "")
        if payload.case_sensitive:
            count = text.count(payload.find)
            new_text = text.replace(payload.find, payload.replace)
        else:
            # Case-insensitive replace
            pattern = re.compile(re.escape(payload.find), re.IGNORECASE)
            matches = pattern.findall(text)
            count = len(matches)
            new_text = pattern.sub(lambda _m: payload.replace, text)

        if count > 0:
            segments[i] = _segment_with_text(seg, new_text)
            total_replacements += count

    if total_replacements == 0:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail=f"No occurrences of '{payload.find}' found in the transcript",
        )

    transcription.segments = segments
    transcription.text = _rebuild_full_text(segments)

    await db.commit()
    await db.refresh(transcription)
    return transcription


# ── Review by the LLM (services/transcript_review.py) ────────────────────────


def _review_record(transcription: Transcription) -> dict:
    """A copy of the review of ``transcription`` that can be changed, once it has ended."""
    if transcription.review_status in (transcript_review.PENDING, transcript_review.RUNNING):
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail="The review is still running")
    if not transcription.review:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="This transcription was not reviewed")
    return copy.deepcopy(transcription.review)


async def _keep_review(db: AsyncSession, transcription: Transcription, record: dict, segments: list) -> Transcription:
    transcription.review = record
    transcription.segments = segments
    transcription.text = _rebuild_full_text(segments)
    await db.commit()
    await db.refresh(transcription)
    return transcription


@router.post("/{transcription_id}/review", response_model=TranscriptionResponse, status_code=status.HTTP_202_ACCEPTED)
async def review_transcription(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Have the LLM review the transcript with the vocabulary, in the background.

    Words meant to be a vocabulary term are replaced; other words that look
    misheard are listed as suggestions. Poll the transcription for
    ``review_status`` and ``review``. Starting again forgets the previous
    review (its corrections stay in the text and can no longer be undone).
    """
    transcription = await _writable_transcription(db, transcription_id, current_user)
    if not await transcript_review.is_enabled(db):
        raise HTTPException(status_code=status.HTTP_403_FORBIDDEN, detail="Transcript review is not enabled on this server")
    if transcription.status != TranscriptionStatus.completed or not transcription.segments:
        raise HTTPException(status_code=status.HTTP_400_BAD_REQUEST, detail="There is no transcript to review yet")
    if transcription.review_status in (transcript_review.PENDING, transcript_review.RUNNING):
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail="A review of this transcription is already running")

    transcript_review.request(transcription)
    await db.commit()
    await db.refresh(transcription)
    transcript_review.review_queue.wake()
    return transcription


@router.post("/{transcription_id}/review/undo", response_model=TranscriptionResponse)
async def undo_review(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Take back everything the review changed. Passages edited since are left as they are."""
    transcription = await _writable_transcription(db, transcription_id, current_user)
    record = _review_record(transcription)
    segments, edited = transcript_review.undo_all(record, list(transcription.segments or []))
    record["left_edited"] = edited
    return await _keep_review(db, transcription, record, segments)


@router.patch("/{transcription_id}/review/corrections/{correction_id}", response_model=TranscriptionResponse)
async def update_review_correction(
    transcription_id: uuid.UUID,
    correction_id: int,
    payload: ReviewCorrectionUpdate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Take one correction of the review back everywhere it was made, or make it again."""
    transcription = await _writable_transcription(db, transcription_id, current_user)
    record = _review_record(transcription)
    try:
        segments = transcript_review.set_correction(
            record, list(transcription.segments or []), correction_id, payload.undone
        )
    except transcript_review.ReviewError as error:
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=str(error))
    return await _keep_review(db, transcription, record, segments)


@router.patch("/{transcription_id}/review/suggestions/{suggestion_id}", response_model=TranscriptionResponse)
async def update_review_suggestion(
    transcription_id: uuid.UUID,
    suggestion_id: int,
    payload: ReviewSuggestionUpdate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Apply a suggestion of the review where it was made, dismiss it, or reopen it.

    ``to`` puts the user's own words in place of what the review proposed
    (before ``state`` is looked at, so both can come in one request).
    """
    transcription = await _writable_transcription(db, transcription_id, current_user)
    record = _review_record(transcription)
    segments = list(transcription.segments or [])
    try:
        if payload.to is not None:
            segments = transcript_review.edit_suggestion(record, segments, suggestion_id, payload.to)
        if payload.state is not None:
            segments = transcript_review.set_suggestion(record, segments, suggestion_id, payload.state)
    except transcript_review.ReviewError as error:
        raise HTTPException(status_code=status.HTTP_409_CONFLICT, detail=str(error))
    return await _keep_review(db, transcription, record, segments)


@router.post("/{transcription_id}/review/suggestions/dismiss", response_model=TranscriptionResponse)
async def dismiss_review_suggestions(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Dismiss every suggestion still waiting for an answer. Nothing is undone."""
    transcription = await _writable_transcription(db, transcription_id, current_user)
    record = _review_record(transcription)
    transcript_review.dismiss_open_suggestions(record)
    return await _keep_review(db, transcription, record, list(transcription.segments or []))


@router.delete("/{transcription_id}", status_code=status.HTTP_204_NO_CONTENT)
async def delete_transcription(
    transcription_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Delete a transcription. Only owners and admins can delete."""
    transcription = await TranscriptionService.get_transcription(db, transcription_id)

    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND,
            detail="Transcription not found",
        )

    # Only owners and admins can delete
    level = await PermissionService.get_permission_level(
        db, current_user, ResourceType.transcription, transcription_id
    )
    if level != "owner":
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Only owners can delete transcriptions",
        )

    await TranscriptionService.delete_transcription(db, transcription_id)



# ============================================================
# Phase 6.2 — Pin / unpin
# ============================================================


@router.patch("/{transcription_id}/pin", response_model=TranscriptionResponse)
async def set_pinned(
    transcription_id: uuid.UUID,
    pinned: bool = Query(...),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Pin or unpin a transcription for the current user.

    Per-user — does NOT affect other users who can see the transcription.
    Read access is enough.
    """
    transcription = await TranscriptionService.get_transcription(db, transcription_id)
    if not transcription:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND, detail="Transcription not found"
        )

    has_access = await PermissionService.check_access(
        db, current_user, ResourceType.transcription, transcription_id, "read"
    )
    if not has_access:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to view this transcription",
        )

    from sqlalchemy.dialects.postgresql import insert as pg_insert
    from sqlalchemy import delete as sa_delete

    if pinned:
        # Upsert: ignore if the user already pinned it.
        stmt = pg_insert(transcription_pins).values(
            user_id=current_user.id,
            transcription_id=transcription_id,
        ).on_conflict_do_nothing()
        await db.execute(stmt)
    else:
        await db.execute(
            sa_delete(transcription_pins).where(
                transcription_pins.c.user_id == current_user.id,
                transcription_pins.c.transcription_id == transcription_id,
            )
        )
    await db.commit()
    return await _enrich_with_permissions(transcription, current_user, db)


# ============================================================
# Phase 6.3 — Batch operations
# ============================================================


async def _filter_ids_by_permission(
    db: AsyncSession,
    user: User,
    ids: list,
    required: str = "write",
):
    """Return (allowed_ids, skipped_count) for the given operation level."""
    allowed = []
    for tid in ids:
        if await PermissionService.check_access(
            db, user, ResourceType.transcription, tid, required
        ):
            allowed.append(tid)
    return allowed, len(ids) - len(allowed)


@router.post("/batch/delete", response_model=BatchResultResponse)
async def batch_delete(
    payload: BatchIdsRequest,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Delete multiple transcriptions in one call."""
    if not payload.ids:
        return BatchResultResponse(affected=0, message="No ids provided")

    deleted = 0
    skipped = 0
    for tid in payload.ids:
        level = await PermissionService.get_permission_level(
            db, current_user, ResourceType.transcription, tid
        )
        if level == "owner":
            try:
                await TranscriptionService.delete_transcription(db, tid)
                deleted += 1
            except Exception:
                skipped += 1
        else:
            skipped += 1

    return BatchResultResponse(affected=deleted, skipped=skipped)


@router.post("/batch/pin", response_model=BatchResultResponse)
async def batch_pin(
    payload: BatchPinRequest,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Pin / unpin multiple transcriptions for the current user only."""
    if not payload.ids:
        return BatchResultResponse(affected=0, message="No ids provided")

    allowed, skipped = await _filter_ids_by_permission(
        db, current_user, payload.ids, "read"
    )
    if not allowed:
        return BatchResultResponse(affected=0, skipped=skipped)

    from sqlalchemy.dialects.postgresql import insert as pg_insert
    from sqlalchemy import delete as sa_delete

    if payload.pinned:
        # Bulk upsert
        rows = [
            {"user_id": current_user.id, "transcription_id": tid} for tid in allowed
        ]
        stmt = pg_insert(transcription_pins).values(rows).on_conflict_do_nothing()
        await db.execute(stmt)
    else:
        await db.execute(
            sa_delete(transcription_pins).where(
                transcription_pins.c.user_id == current_user.id,
                transcription_pins.c.transcription_id.in_(allowed),
            )
        )
    await db.commit()
    return BatchResultResponse(affected=len(allowed), skipped=skipped)


@router.post("/batch/collection", response_model=BatchResultResponse)
async def batch_set_collection(
    payload: BatchCollectionRequest,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Add several transcriptions to a collection, or remove them from it.

    Adding needs write on the collection and read on each transcription
    (shared ones included; they stay in their other collections). Removing
    follows the rules of DELETE /collections/{id}/transcriptions/{id}.
    """
    from app.routers.collections import add_to_collection, can_remove_membership

    if not payload.ids:
        return BatchResultResponse(affected=0, message="No ids provided")

    collection = (await db.execute(
        select(Collection).where(Collection.id == payload.collection_id)
    )).scalars().first()
    if not collection:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="Collection not found")

    if payload.remove:
        memberships = (await db.execute(
            select(CollectionTranscription).where(
                CollectionTranscription.collection_id == payload.collection_id,
                CollectionTranscription.transcription_id.in_(payload.ids),
            )
        )).scalars().all()
        removed = 0
        for membership in memberships:
            if await can_remove_membership(db, current_user, membership):
                await db.delete(membership)
                removed += 1
        await db.commit()
        return BatchResultResponse(affected=removed, skipped=len(payload.ids) - removed)

    if not await PermissionService.check_access(
        db, current_user, ResourceType.collection, payload.collection_id, "write"
    ):
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Not authorized to add to this collection",
        )
    allowed, skipped = await _filter_ids_by_permission(db, current_user, payload.ids, "read")
    if allowed:
        await add_to_collection(db, payload.collection_id, allowed, current_user.id)
        await db.commit()
    return BatchResultResponse(affected=len(allowed), skipped=skipped)


@router.post("/batch/share", response_model=BatchResultResponse)
async def batch_share(
    payload: BatchShareRequest,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Share multiple owned transcriptions with a group."""
    if not payload.ids:
        return BatchResultResponse(affected=0, message="No ids provided")

    if payload.permission not in ("read", "write"):
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="permission must be 'read' or 'write'",
        )

    group_result = await db.execute(
        select(UserGroup).where(UserGroup.id == payload.group_id)
    )
    group = group_result.scalars().first()
    if not group:
        raise HTTPException(
            status_code=status.HTTP_404_NOT_FOUND, detail="Group not found"
        )

    is_admin = current_user.role == UserRole.admin
    is_owner = group.owner_id == current_user.id
    if not (is_admin or is_owner):
        m_result = await db.execute(
            select(user_group_members.c.user_id).where(
                user_group_members.c.group_id == payload.group_id,
                user_group_members.c.user_id == current_user.id,
            )
        )
        is_member = m_result.scalars().first() is not None
        if group.sharing_policy == "creator_only" and not is_owner:
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail="This group only allows its owner to share with it",
            )
        if not is_member:
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail="You are not a member of this group",
            )

    shared = 0
    skipped = 0
    perm = (
        PermissionLevel.write if payload.permission == "write" else PermissionLevel.read
    )
    for tid in payload.ids:
        level = await PermissionService.get_permission_level(
            db, current_user, ResourceType.transcription, tid
        )
        if level != "owner":
            skipped += 1
            continue

        existing = await db.execute(
            select(ResourceShare).where(
                ResourceShare.resource_type == ResourceType.transcription,
                ResourceShare.resource_id == tid,
                ResourceShare.grantee_type == GranteeType.group,
                ResourceShare.grantee_id == payload.group_id,
            )
        )
        row = existing.scalars().first()
        if row:
            row.permission = perm
            row.granted_by = current_user.id
        else:
            db.add(
                ResourceShare(
                    resource_type=ResourceType.transcription,
                    resource_id=tid,
                    grantee_type=GranteeType.group,
                    grantee_id=payload.group_id,
                    permission=perm,
                    granted_by=current_user.id,
                )
            )
        shared += 1

    await db.commit()
    return BatchResultResponse(affected=shared, skipped=skipped)


# ============================================================
# Phase 6 follow-up — combine multiple recordings into one transcription
# ============================================================


@router.post("/queue-combined", response_model=TranscriptionResponse, status_code=status.HTTP_202_ACCEPTED)
async def queue_combined_transcription(
    files: list[UploadFile] = File(..., description="Audio files in playback order"),
    title: str = Form(None),
    language: str = Form(None),
    keep_audio: bool = Form(False),
    auto_summarize: bool = Form(False),
    template_id: uuid.UUID = Form(None),
    review: bool = Form(False),
    recording_type: str = Form(None),
    num_speakers: Optional[int] = Form(None, ge=1, le=50),
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Concatenate the uploaded audio files in the order they were posted
    and queue the result as a single transcription.

    The order in ``files`` IS the playback order. Frontend should
    re-order before submitting if the user wants a different sequence.
    Whisper-vs-record detection runs against the first file's name.
    """
    if not files or len(files) < 2:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="At least two files are required for a combined transcription",
        )

    # Admin keep_audio gate (same logic as /queue)
    if keep_audio:
        from app.models.app_settings import AppSetting
        ka_result = await db.execute(
            select(AppSetting).where(AppSetting.key == "keep_audio_enabled")
        )
        ka_setting = ka_result.scalars().first()
        if ka_setting and ka_setting.value.lower() != "true":
            keep_audio = False

    if language and language.lower() == "auto":
        language = None

    # Persist each part to disk. We need them on disk for ffmpeg anyway.
    part_paths: list[str] = []
    part_names: list[str] = []
    try:
        for f in files:
            if not f.filename:
                raise HTTPException(
                    status_code=status.HTTP_400_BAD_REQUEST,
                    detail="One of the uploads has no filename",
                )
            stored, original = await TranscriptionService.save_uploaded_file(
                f, current_user.id
            )
            part_paths.append(
                f"{settings.uploads_directory}/{current_user.id}/{stored}"
            )
            part_names.append(original)
    except HTTPException:
        raise
    except Exception as e:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=f"Failed to save uploads: {e}",
        )

    # Build a fresh container for the concatenated output.
    combined_id = uuid.uuid4()
    combined_filename = f"{combined_id}.wav"
    combined_path = (
        f"{settings.uploads_directory}/{current_user.id}/{combined_filename}"
    )

    try:
        await concat_audio_files(part_paths, combined_path)
    except AudioConcatError as e:
        # Clean up the parts AND any half-baked output before bailing.
        for p in part_paths:
            try:
                os.remove(p)
            except OSError:
                pass
        raise HTTPException(
            status_code=status.HTTP_500_INTERNAL_SERVER_ERROR,
            detail=f"Audio concatenation failed: {e}",
        )

    # Drop the source parts now that we have the combined output. We
    # always discard the parts — the user only wants the merged result.
    for p in part_paths:
        try:
            os.remove(p)
        except OSError:
            pass

    # Recording type: explicit override > derive from first part's name.
    from app.services.transcription import detect_recording_type
    from app.models.transcription import RecordingType as RT
    if recording_type in ("record", "whisper"):
        rec_type = RT(recording_type)
    else:
        rec_type = detect_recording_type(part_names[0]) if part_names else RT.record

    display_title = title or (
        f"Combined: {part_names[0]} + {len(part_names) - 1} more"
        if part_names else "Combined recording"
    )

    transcription = Transcription(
        user_id=current_user.id,
        filename=combined_filename,
        original_filename=combined_filename,
        title=display_title,
        recording_type=rec_type,
        language=language,
        num_speakers=num_speakers if rec_type != RT.whisper else None,
        status=TranscriptionStatus.pending,
        keep_audio=keep_audio,
        audio_available=True,
        auto_summarize=auto_summarize,
        auto_summarize_template_id=template_id,
        review_requested=review,
        combined_sources=part_names or None,
    )
    db.add(transcription)
    await db.commit()
    await db.refresh(transcription)

    from app.services.queue import transcription_queue
    await transcription_queue.enqueue(transcription.id)
    await db.refresh(transcription)

    return TranscriptionResponse.model_validate(transcription)


# ============================================================
# Phase 6 follow-up — one-shot transcription (no persistence)
# ============================================================


@router.post("/oneshot", status_code=status.HTTP_200_OK)
async def oneshot_transcribe(
    file: UploadFile = File(...),
    language: str = Form(None),
    diarize: bool = Form(True),
    align: bool = Form(True),
    current_user: User = Depends(get_current_user_or_api_key(SCOPE_TRANSCRIBE)),
    db: AsyncSession = Depends(get_db),
):
    """Transcribe a single uploaded audio file and return the text right
    away. **Nothing is persisted** — no Transcription row, no summary,
    no audio file kept after the response is built.

    Useful for quick STT requests where the user just wants the text.

    The only transcription route that also accepts an API key (scope
    ``transcribe``): this is what the desktop dictation app calls.

    ``align=false`` is for dictation, where only the text is used: with
    diarization off, VoxHub then skips word alignment, so the segment times
    are approximate. ``timings`` in the answer gives the seconds spent here
    in total and, when VoxHub reports them, in each of its stages.
    """
    started = time.monotonic()
    if not file.filename:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="No file provided",
        )
    if language and language.lower() == "auto":
        language = None

    try:
        stored_filename, original_filename = await TranscriptionService.save_uploaded_file(
            file, current_user.id
        )
    except Exception as e:
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail=f"Failed to save upload: {e}",
        )

    file_path = (
        f"{settings.uploads_directory}/{current_user.id}/{stored_filename}"
    )

    try:
        voxhub_response = await TranscriptionService.transcribe_with_voxhub(
            file_path,
            language=language,
            diarize=bool(diarize),
            db=db,
            context_bias=glossary.bias_terms(await glossary.terms_for(db, [current_user.id])),
            align=bool(align),
        )
        parsed = TranscriptionService.parse_voxhub_response(voxhub_response)
        segments = parsed.get("segments") or []
        speakers = parsed.get("speakers") or {}

        if diarize:
            # Match detected speakers against known voice profiles — same as
            # the normal transcription flow — so segments carry real names.
            speaker_embeddings = parsed.get("speaker_embeddings")
            if speaker_embeddings:
                try:
                    from app.services.speaker_identification import (
                        match_speakers,
                        match_threshold,
                        apply_speaker_matches,
                    )
                    matches = await match_speakers(
                        db, speaker_embeddings, threshold=await match_threshold(db),
                        owner_id=current_user.id,
                    )
                    if matches:
                        speakers = apply_speaker_matches(speakers, matches)
                except Exception as e:
                    logger.warning(
                        "One-shot speaker identification failed (non-fatal): %s", e
                    )
        else:
            # Diarization off: VoxHub may still tag a lone SPEAKER_00. Strip
            # speaker info so the client renders plain text.
            for seg in segments:
                if isinstance(seg, dict):
                    seg["speaker"] = None
            speakers = {}

        voxhub_timings = voxhub_response.get("timings") if isinstance(voxhub_response, dict) else None
        total = round(time.monotonic() - started, 3)
        logger.info(
            "One-shot transcription: %.2fs for %ss of audio (VoxHub stages: %s)",
            total, parsed.get("duration"), voxhub_timings or "not reported",
        )
        return {
            "original_filename": original_filename,
            "language": parsed.get("language") or language,
            "duration": parsed.get("duration"),
            "text": parsed.get("text") or "",
            "segments": segments,
            "speakers": speakers,
            "timings": {"total": total, "voxhub": voxhub_timings},
        }
    except HTTPException:
        raise
    except Exception as e:
        raise HTTPException(
            status_code=status.HTTP_500_INTERNAL_SERVER_ERROR,
            detail=f"Transcription failed: {e}",
        )
    finally:
        # Always clean up — one-shot means no audio is retained.
        try:
            os.remove(file_path)
        except OSError:
            pass


class DictationCorrectionRequest(BaseModel):
    text: str = Field(..., min_length=1, max_length=dictation.MAX_TEXT_CHARS)


@router.post("/oneshot/correct", status_code=status.HTTP_200_OK)
async def oneshot_correct(
    body: DictationCorrectionRequest,
    current_user: User = Depends(get_current_user_or_api_key(SCOPE_TRANSCRIBE)),
    db: AsyncSession = Depends(get_db),
):
    """Restore the caller's vocabulary in a dictated text, with the
    configured LLM. **Nothing is persisted**, and the text is not logged.

    The second route that accepts an API key (scope ``transcribe``): the
    desktop dictation app calls it with the text ``/oneshot`` gave it.

    The LLM only says which words were misheard and for which term; the
    replacement is made here, and only with terms of the vocabulary. The
    answer is therefore always the text that was sent, with some words
    replaced by vocabulary terms (``replacements`` lists them), never text
    of the model's own. ``reason`` is ``no_vocabulary`` when the caller has
    no general vocabulary term: the LLM is then not called at all.

    502 when the LLM cannot be reached, takes too long or does not answer in
    the expected form: the caller keeps its text as it is.
    """
    try:
        correction = await dictation.correct(db, current_user.id, body.text)
    except LLMError as e:
        raise HTTPException(status_code=status.HTTP_502_BAD_GATEWAY, detail=str(e))
    return {
        "text": correction.text,
        "changed": bool(correction.replacements),
        "replacements": [{"from": r.heard, "to": r.term} for r in correction.replacements],
        "reason": correction.reason,
        "model": correction.model,
        "seconds": correction.seconds,
    }
