import asyncio
import logging
import os
import uuid
from datetime import datetime, timedelta
from pathlib import Path
from typing import Optional, Dict, Any, List
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy import select, func, update
from app.database import AsyncSessionLocal
from app.models.transcription import Transcription, TranscriptionStatus
from app.services.transcription import TranscriptionService
from app.services import glossary, transcript_review
from app.services.summary_queue import summary_queue
from app.config import settings
from app.services.notifications import notify_transcription_completed
from app.services.email import EmailService, EmailSettingsService
from app.models.user import User

logger = logging.getLogger(__name__)


class TranscriptionQueue:
    """In-memory queue manager backed by DB state.

    Processes one transcription at a time. Stores progress in the DB so
    any client can poll for real-time status.
    """

    def __init__(self):
        self._processing_lock = asyncio.Lock()
        self._worker_task: Optional[asyncio.Task] = None
        self._cleanup_task: Optional[asyncio.Task] = None
        self._running = False
        # True once a job ran since VoxHub was last asked to free its memory
        self._free_voxhub_pending = False
        # Event subscribers: transcription_id -> list of asyncio.Queue
        self._subscribers: Dict[uuid.UUID, List[asyncio.Queue]] = {}

    async def start(self):
        """Start the background worker."""
        if self._running:
            return
        self._running = True
        self._worker_task = asyncio.create_task(self._worker_loop())
        # Phase 6 follow-up — sweep expired failed-audio files.
        self._cleanup_task = asyncio.create_task(self._failed_audio_cleanup_loop())
        logger.info("Transcription queue worker started")

    async def stop(self):
        """Stop the background worker."""
        self._running = False
        for task_attr in ("_worker_task", "_cleanup_task"):
            task = getattr(self, task_attr, None)
            if task is None:
                continue
            task.cancel()
            try:
                await task
            except asyncio.CancelledError:
                pass
        logger.info("Transcription queue worker stopped")

    async def enqueue(self, transcription_id: uuid.UUID) -> int:
        """Add a transcription to the queue. Returns its queue position."""
        async with AsyncSessionLocal() as db:
            # Get current max queue position
            result = await db.execute(
                select(func.max(Transcription.queue_position)).where(
                    Transcription.status.in_([TranscriptionStatus.queued, TranscriptionStatus.processing])
                )
            )
            max_pos = result.scalar() or 0
            new_pos = max_pos + 1

            # Update the transcription
            await db.execute(
                update(Transcription)
                .where(Transcription.id == transcription_id)
                .values(
                    status=TranscriptionStatus.queued,
                    queue_position=new_pos,
                    queued_at=datetime.utcnow(),
                    progress=0,
                    progress_stage=None,
                )
            )
            await db.commit()

            logger.info("Transcription %s enqueued at position %d", transcription_id, new_pos)

            # Notify subscribers
            await self._notify(transcription_id, {
                "event": "queued",
                "queue_position": new_pos,
                "status": "queued",
            })

            return new_pos

    async def get_queue_status(self) -> Dict[str, Any]:
        """Get current queue status."""
        async with AsyncSessionLocal() as db:
            # Get all queued/processing items ordered by queue_position
            result = await db.execute(
                select(Transcription)
                .where(Transcription.status.in_([
                    TranscriptionStatus.queued,
                    TranscriptionStatus.processing,
                ]))
                .order_by(Transcription.queue_position.asc())
            )
            items = result.scalars().all()

            processing = None
            queued = []
            for item in items:
                if item.status == TranscriptionStatus.processing:
                    processing = item
                else:
                    queued.append(item)

            return {
                "queue": items,
                "total_in_queue": len(items),
                "currently_processing": processing,
            }

    async def get_user_queue_items(self, user_id: uuid.UUID) -> List[Transcription]:
        """Get queue items for a specific user."""
        async with AsyncSessionLocal() as db:
            result = await db.execute(
                select(Transcription)
                .where(
                    Transcription.user_id == user_id,
                    Transcription.status.in_([
                        TranscriptionStatus.queued,
                        TranscriptionStatus.processing,
                    ])
                )
                .order_by(Transcription.queue_position.asc())
            )
            return result.scalars().all()

    def subscribe(self, transcription_id: uuid.UUID) -> asyncio.Queue:
        """Subscribe to status updates for a transcription. Returns a Queue."""
        q = asyncio.Queue()
        if transcription_id not in self._subscribers:
            self._subscribers[transcription_id] = []
        self._subscribers[transcription_id].append(q)
        return q

    def unsubscribe(self, transcription_id: uuid.UUID, q: asyncio.Queue):
        """Unsubscribe from status updates."""
        if transcription_id in self._subscribers:
            self._subscribers[transcription_id] = [
                s for s in self._subscribers[transcription_id] if s is not q
            ]
            if not self._subscribers[transcription_id]:
                del self._subscribers[transcription_id]

    async def _notify(self, transcription_id: uuid.UUID, data: Dict[str, Any]):
        """Notify all subscribers of a transcription update."""
        if transcription_id in self._subscribers:
            for q in self._subscribers[transcription_id]:
                try:
                    q.put_nowait(data)
                except asyncio.QueueFull:
                    pass  # Drop if subscriber is too slow

    async def _send_completion_notification(
        self,
        *,
        transcription_id: uuid.UUID,
        user_id: uuid.UUID,
        display_name: str,
        failed: bool = False,
        error: Optional[str] = None,
    ) -> None:
        """Phase 6.5 — fire an in-app (and optional email) notification
        when a transcription finishes processing.

        Best-effort: any failure here is logged but never propagated, so
        the queue worker stays robust.
        """
        try:
            async with AsyncSessionLocal() as db:
                # Load the owner so we can honour their preferences.
                user_result = await db.execute(
                    select(User).where(User.id == user_id)
                )
                user = user_result.scalars().first()
                if not user:
                    return

                if user.notify_on_completion:
                    await notify_transcription_completed(
                        db,
                        user_id=user_id,
                        transcription_id=transcription_id,
                        display_name=display_name,
                        failed=failed,
                        error=error,
                        commit=True,
                    )

                if user.notify_email_on_completion and user.email:
                    smtp_ready = await EmailSettingsService.is_configured(db)
                    if smtp_ready:
                        base_url = (
                            getattr(settings, "app_base_url", "") or ""
                        ).rstrip("/")
                        link = f"{base_url}/transcriptions/{transcription_id}"
                        await EmailService.send_transcription_complete_email(
                            db,
                            to_email=user.email,
                            display_name=user.display_name or user.email,
                            transcription_name=display_name,
                            transcription_url=link,
                            failed=failed,
                            error=error,
                        )
        except Exception as e:  # pragma: no cover — best-effort path
            logger.warning(
                "Completion notification failed for transcription %s: %s",
                transcription_id, e,
            )


    async def cancel(self, transcription_id: uuid.UUID, user_id: uuid.UUID) -> bool:
        """Cancel a queued or processing transcription. Returns True if cancelled."""
        async with AsyncSessionLocal() as db:
            result = await db.execute(
                select(Transcription).where(Transcription.id == transcription_id)
            )
            transcription = result.scalars().first()
            if not transcription:
                return False

            # Only the owner can cancel
            if transcription.user_id != user_id:
                return False

            # Only cancel if queued or processing
            if transcription.status not in (TranscriptionStatus.queued, TranscriptionStatus.processing):
                return False

            # If processing with a VoxHub job, cancel it
            if transcription.voxhub_job_id and transcription.status == TranscriptionStatus.processing:
                await TranscriptionService.cancel_voxhub_job(transcription.voxhub_job_id, db)

            transcription.status = TranscriptionStatus.cancelled
            transcription.completed_at = datetime.utcnow()
            transcription.queue_position = None

            # Delete the audio file
            file_path = Path(settings.uploads_directory) / str(transcription.user_id) / transcription.filename
            if file_path.exists() and not transcription.keep_audio:
                try:
                    os.remove(str(file_path))
                except OSError:
                    pass
                transcription.audio_available = False

            await db.commit()

        # Notify subscribers
        await self._notify(transcription_id, {
            "event": "cancelled",
            "status": "cancelled",
        })

        # Recalculate positions
        async with AsyncSessionLocal() as db:
            await self._recalculate_positions(db)

        logger.info("Transcription %s cancelled by user %s", transcription_id, user_id)
        return True

    async def _recalculate_positions(self, db: AsyncSession):
        """Recalculate queue positions after a job completes."""
        result = await db.execute(
            select(Transcription)
            .where(Transcription.status == TranscriptionStatus.queued)
            .order_by(Transcription.queue_position.asc())
        )
        items = result.scalars().all()

        for i, item in enumerate(items, 1):
            if item.queue_position != i:
                item.queue_position = i
                # Notify about position change
                await self._notify(item.id, {
                    "event": "position_update",
                    "queue_position": i,
                    "status": "queued",
                })

        await db.commit()

    async def _worker_loop(self):
        """Main worker loop - processes one transcription at a time."""
        logger.info("Queue worker loop started")
        while self._running:
            try:
                await self._process_next()
                await asyncio.sleep(2)  # Poll interval
            except asyncio.CancelledError:
                break
            except Exception as e:
                logger.error("Queue worker error: %s", e, exc_info=True)
                await asyncio.sleep(5)  # Back off on errors

    async def _process_next(self):
        """Pick the next queued transcription and process it."""
        async with self._processing_lock:
            async with AsyncSessionLocal() as db:
                # Check if anything is already processing
                result = await db.execute(
                    select(Transcription).where(
                        Transcription.status == TranscriptionStatus.processing
                    )
                )
                if result.scalars().first():
                    return  # Already processing something

                # Get next queued item
                result = await db.execute(
                    select(Transcription)
                    .where(Transcription.status == TranscriptionStatus.queued)
                    .order_by(Transcription.queue_position.asc())
                    .limit(1)
                )
                transcription = result.scalars().first()

                if not transcription:
                    # Queue drained since the last job: let VoxHub release its GPU
                    # memory (no-op unless the admin enabled voxhub_free_after_queue).
                    if self._free_voxhub_pending:
                        self._free_voxhub_pending = False
                        await TranscriptionService.free_voxhub_resources(db)
                    return  # Nothing to process

                self._free_voxhub_pending = True

                # Mark as processing
                transcription.status = TranscriptionStatus.processing
                transcription.started_at = datetime.utcnow()
                transcription.queue_position = 0  # 0 = currently processing
                await db.commit()

                transcription_id = transcription.id
                user_id = transcription.user_id
                context_bias = glossary.bias_terms(await glossary.terms_for_transcription(db, transcription))
                # Whether these terms really go out (admin setting voxhub_context_bias)
                bias_sent = bool(context_bias) and (
                    await TranscriptionService._resolve_transcription_settings(db)
                )["context_bias"]
                stored_filename = transcription.filename
                language = transcription.language
                recording_type = transcription.recording_type
                num_speakers = transcription.num_speakers
                # The desktop app records the microphone and the other end of
                # the call on two channels
                tracks = "mic_others" if transcription.source_kind == "desktop" else None

            # Notify: processing started
            await self._notify(transcription_id, {
                "event": "processing_started",
                "status": "processing",
                "progress": 0,
                "stage": None,
            })

            # Recalculate positions for remaining items
            async with AsyncSessionLocal() as db:
                await self._recalculate_positions(db)

            # Build file path and run transcription
            file_path = f"{settings.uploads_directory}/{user_id}/{stored_filename}"

            async def on_progress(status_str: str, progress: float, stage: str = None):
                """Update progress in DB and notify subscribers."""
                # Don't forward VoxHub "completed" as a progress event — the
                # official "completed" event is sent after speaker identification
                # + DB commit.  Sending it early would cause the frontend to
                # close the SSE stream before the real data is saved.
                if status_str == "completed":
                    status_str = "processing"
                    stage = "finalizing"

                async with AsyncSessionLocal() as db:
                    await db.execute(
                        update(Transcription)
                        .where(Transcription.id == transcription_id)
                        .values(progress=progress, progress_stage=stage)
                    )
                    await db.commit()

                await self._notify(transcription_id, {
                    "event": "progress",
                    "status": status_str,
                    "progress": progress,
                    "stage": stage,
                })

            async def on_job_submitted(job_id: str):
                """Store VoxHub job_id in DB for cancellation support."""
                async with AsyncSessionLocal() as db:
                    await db.execute(
                        update(Transcription)
                        .where(Transcription.id == transcription_id)
                        .values(voxhub_job_id=job_id)
                    )
                    await db.commit()
                logger.info("Transcription %s: VoxHub job_id=%s stored", transcription_id, job_id)

            try:
                async with AsyncSessionLocal() as db:
                    from app.models.transcription import RecordingType
                    should_diarize = recording_type != RecordingType.whisper
                    voxhub_response = await TranscriptionService.transcribe_with_voxhub(
                        file_path, language=language, diarize=should_diarize, db=db,
                        on_progress=on_progress, on_job_submitted=on_job_submitted,
                        num_speakers=num_speakers, context_bias=context_bias,
                        tracks=tracks,
                    )

                parsed = TranscriptionService.parse_voxhub_response(voxhub_response)

                # Speaker identification: match embeddings against known voice
                # profiles (1:1 user assignment). The verdicts land in
                # speaker_matches so the UI can show them as confirmable badges.
                speaker_matches = None
                speaker_embeddings = parsed.get("speaker_embeddings")
                if speaker_embeddings:
                    try:
                        from app.services.speaker_identification import identify_speakers
                        async with AsyncSessionLocal() as db:
                            parsed["speakers"], speaker_matches = await identify_speakers(
                                db, speaker_embeddings, parsed["speakers"],
                                embedding_model=parsed.get("speaker_embedding_model"),
                                owner_id=user_id,
                            )
                    except Exception as e:
                        logger.warning("Speaker identification failed (non-fatal): %s", e)

                    # Optional retention of the embeddings themselves (admin flag),
                    # so a speaker can be saved as a voice profile later, audio or not.
                    try:
                        from app.services.speaker_identification import (
                            is_retention_enabled, store_transcription_embeddings,
                        )
                        async with AsyncSessionLocal() as db:
                            if await is_retention_enabled(db):
                                n = await store_transcription_embeddings(
                                    db, transcription_id, speaker_embeddings,
                                    embedding_model=parsed.get("speaker_embedding_model"),
                                )
                                logger.info("Retained %d speaker embedding(s) for %s", n, transcription_id)
                    except Exception as e:
                        logger.warning("Speaker embedding retention failed (non-fatal): %s", e)

                # Alone at the microphone: that voice is the one who recorded
                if parsed["speaker_tracks"]:
                    from app.models.user import User
                    from app.services.speaker_identification import attribute_local_voice
                    async with AsyncSessionLocal() as db:
                        owner = await db.get(User, user_id)
                    if owner is not None:
                        parsed["speakers"], speaker_matches = attribute_local_voice(
                            parsed["speakers"], speaker_matches, parsed["speaker_tracks"],
                            user_id, owner.display_name or owner.email,
                        )

                async with AsyncSessionLocal() as db:
                    result = await db.execute(
                        select(Transcription).where(Transcription.id == transcription_id)
                    )
                    transcription = result.scalars().first()
                    transcription.text = parsed["text"]
                    transcription.segments = parsed["segments"]
                    transcription.speakers = parsed["speakers"]
                    transcription.speaker_matches = speaker_matches or None
                    transcription.audio_duration = parsed["duration"]
                    transcription.untranscribed = parsed["untranscribed"]
                    if parsed.get("language") and not transcription.language:
                        transcription.language = parsed["language"]
                    transcription.status = TranscriptionStatus.completed
                    transcription.progress = 100
                    transcription.completed_at = datetime.utcnow()
                    transcription.queue_position = None

                    # Delete audio file unless keep_audio is set
                    if not transcription.keep_audio:
                        audio_path = Path(file_path)
                        if audio_path.exists():
                            try:
                                os.remove(str(audio_path))
                                logger.info("Deleted audio file: %s", audio_path)
                            except OSError as e:
                                logger.warning("Failed to delete audio %s: %s", audio_path, e)
                        transcription.audio_available = False

                    # The vocabulary went along: did the model take it?
                    if bias_sent:
                        ignored = any("context_bias ignored" in str(w) for w in parsed.get("warnings") or [])
                        transcription.vocabulary_bias = "ignored" if ignored else "used"

                    # Auto-summarize: queue the summary in the same commit, so
                    # the frontend already sees it (pending) when it reloads on
                    # the "completed" event below.
                    tpl_id = transcription.auto_summarize_template_id
                    will_summarize = bool(transcription.auto_summarize and tpl_id and transcription.text)
                    orig_filename = transcription.original_filename
                    # A review asked for with the transcription: the summary
                    # then waits for the reviewed text.
                    will_review = bool(
                        transcription.review_requested and transcription.text
                        and await transcript_review.is_enabled(db)
                    )
                    if will_review:
                        transcript_review.request(transcription, then_summarize=will_summarize)
                    elif will_summarize:
                        db.add(summary_queue.new_pending(transcription_id=transcription_id, template_id=tpl_id))

                    await db.commit()

                if will_review:
                    transcript_review.review_queue.wake()
                elif will_summarize:
                    summary_queue.wake()

                # Notify completion immediately so the frontend can load the
                # transcript — don't block on auto-summarize.
                await self._notify(transcription_id, {
                    "event": "completed",
                    "status": "completed",
                    "progress": 100,
                    "auto_summarize": will_summarize,
                    "review": will_review,
                })

                # Phase 6.5 — in-app + optional email notification
                await self._send_completion_notification(
                    transcription_id=transcription_id,
                    user_id=user_id,
                    display_name=orig_filename or stored_filename,
                    failed=False,
                )

                logger.info("Transcription %s completed successfully", transcription_id)

            except Exception as e:
                logger.error("Transcription %s failed: %s", transcription_id, e)
                async with AsyncSessionLocal() as db:
                    result = await db.execute(
                        select(Transcription).where(Transcription.id == transcription_id)
                    )
                    transcription = result.scalars().first()
                    if transcription:
                        # If already cancelled (by user), don't overwrite
                        if transcription.status == TranscriptionStatus.cancelled:
                            logger.info("Transcription %s was cancelled during processing", transcription_id)
                            return
                        # Giving up on our side (stale timeout, poll error, ...)
                        # does not stop VoxHub: the job would keep running as a
                        # zombie, burning Silero CPU, vLLM slots and GPU
                        # diarization in competition with the next jobs. Cancel
                        # it best-effort; VoxHub answers non-200 if it already
                        # finished or failed, which is fine.
                        if transcription.voxhub_job_id:
                            try:
                                await TranscriptionService.cancel_voxhub_job(transcription.voxhub_job_id, db)
                            except Exception as cancel_err:  # pragma: no cover — best-effort
                                logger.warning(
                                    "Could not cancel VoxHub job %s after failure: %s",
                                    transcription.voxhub_job_id, cancel_err,
                                )
                        transcription.status = TranscriptionStatus.failed
                        transcription.error_message = str(e)
                        transcription.completed_at = datetime.utcnow()
                        transcription.queue_position = None
                        # Phase 6 follow-up — preserve audio for 1 h so the
                        # user can download it to debug. Cleanup loop will
                        # remove it once the TTL expires.
                        transcription.audio_available = True
                        transcription.failed_audio_expires_at = (
                            datetime.utcnow() + timedelta(hours=1)
                        )
                        await db.commit()

                await self._notify(transcription_id, {
                    "event": "failed",
                    "status": "failed",
                    "error": str(e),
                })

                # Phase 6.5 — also notify the user when a job fails so
                # they don't have to keep polling the queue page.
                await self._send_completion_notification(
                    transcription_id=transcription_id,
                    user_id=user_id,
                    display_name=stored_filename,
                    failed=True,
                    error=str(e),
                )



    async def _failed_audio_cleanup_loop(self):
        """Sweep expired failed-audio files every 5 minutes."""
        while self._running:
            try:
                async with AsyncSessionLocal() as db:
                    now = datetime.utcnow()
                    res = await db.execute(
                        select(Transcription).where(
                            Transcription.status == TranscriptionStatus.failed,
                            Transcription.failed_audio_expires_at.is_not(None),
                            Transcription.failed_audio_expires_at <= now,
                            Transcription.audio_available == True,  # noqa: E712
                        )
                    )
                    expired = res.scalars().all()
                    for t in expired:
                        file_path = (
                            Path(settings.uploads_directory)
                            / str(t.user_id)
                            / t.filename
                        )
                        if file_path.exists():
                            try:
                                os.remove(str(file_path))
                                logger.info(
                                    "Deleted expired failed audio: %s", file_path
                                )
                            except OSError as e:
                                logger.warning(
                                    "Could not delete expired failed audio %s: %s",
                                    file_path, e,
                                )
                        t.audio_available = False
                        t.failed_audio_expires_at = None
                    if expired:
                        await db.commit()
            except asyncio.CancelledError:
                break
            except Exception as e:
                logger.warning("Failed-audio cleanup loop error: %s", e)
            try:
                await asyncio.sleep(300)
            except asyncio.CancelledError:
                break


# Singleton instance
transcription_queue = TranscriptionQueue()
