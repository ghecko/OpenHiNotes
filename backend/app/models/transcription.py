from sqlalchemy import Boolean, String, Float, Enum as SQLEnum, DateTime, ForeignKey, Text, JSON
from sqlalchemy.orm import mapped_column, Mapped, relationship
import uuid
from datetime import datetime
from enum import Enum
from app.database import Base
from app.models.collection_transcription import CollectionTranscription


class RecordingType(str, Enum):
    """Whether the source audio is a multi-speaker recording or a single-speaker whisper memo."""
    record = "record"
    whisper = "whisper"


class TranscriptionStatus(str, Enum):
    """Transcription status enumeration."""
    pending = "pending"
    queued = "queued"
    processing = "processing"
    completed = "completed"
    failed = "failed"
    cancelled = "cancelled"


class Transcription(Base):
    """Transcription model for audio files and their transcripts."""

    __tablename__ = "transcriptions"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True, default=uuid.uuid4)
    user_id: Mapped[uuid.UUID] = mapped_column(ForeignKey("users.id"), nullable=False, index=True)
    filename: Mapped[str] = mapped_column(String(255), nullable=False)
    original_filename: Mapped[str] = mapped_column(String(255), nullable=False)
    recording_type: Mapped[RecordingType] = mapped_column(
        SQLEnum(RecordingType), default=RecordingType.record, nullable=False, server_default="record"
    )
    title: Mapped[str] = mapped_column(String(255), nullable=True)
    audio_duration: Mapped[float] = mapped_column(Float, nullable=True)
    language: Mapped[str] = mapped_column(String(10), nullable=True)
    text: Mapped[str] = mapped_column(Text, nullable=True)
    segments: Mapped[dict] = mapped_column(JSON, nullable=True, default=list)
    speakers: Mapped[dict] = mapped_column(JSON, nullable=True, default=dict)
    status: Mapped[TranscriptionStatus] = mapped_column(
        SQLEnum(TranscriptionStatus), default=TranscriptionStatus.pending, nullable=False
    )
    error_message: Mapped[str] = mapped_column(Text, nullable=True)
    notes: Mapped[str] = mapped_column(Text, nullable=True)
    queue_position: Mapped[int | None] = mapped_column(nullable=True)
    progress: Mapped[float | None] = mapped_column(Float, nullable=True)
    progress_stage: Mapped[str | None] = mapped_column(String(50), nullable=True)
    queued_at: Mapped[datetime | None] = mapped_column(DateTime, nullable=True)
    started_at: Mapped[datetime | None] = mapped_column(DateTime, nullable=True)
    completed_at: Mapped[datetime | None] = mapped_column(DateTime, nullable=True)
    voxhub_job_id: Mapped[str | None] = mapped_column(String(100), nullable=True)
    keep_audio: Mapped[bool] = mapped_column(Boolean, default=False, nullable=False, server_default="false")
    audio_available: Mapped[bool] = mapped_column(Boolean, default=True, nullable=False, server_default="true")
    auto_summarize: Mapped[bool] = mapped_column(Boolean, default=False, nullable=False, server_default="false")
    auto_summarize_template_id: Mapped[uuid.UUID | None] = mapped_column(
        ForeignKey("summary_templates.id", ondelete="SET NULL"), nullable=True
    )
    # Phase 6 follow-up — failed audio is preserved for a short window
    # so the user can download it to debug. NULL on non-failed rows or
    # when audio is intentionally not retained.
    failed_audio_expires_at: Mapped[datetime | None] = mapped_column(
        DateTime, nullable=True
    )
    # Phase 6 follow-up — for combined transcriptions, the ordered list of
    # source recording filenames that were merged into this one. NULL on
    # normal (single-source) transcriptions.
    combined_sources: Mapped[list | None] = mapped_column(JSON, nullable=True)
    # Speaker-count hint given by the user at upload, forwarded to VoxHub /
    # pyannote as num_speakers. NULL = let diarization decide.
    num_speakers: Mapped[int | None] = mapped_column(nullable=True)
    # Voice-fingerprint identification results, keyed by diarization label:
    #   {"SPEAKER_00": {"profile_id": "...", "user_id": "...",
    #                   "display_name": "Alice", "distance": 0.31,
    #                   "confidence": 0.69, "status": "auto"|"confirmed"|"rejected"}}
    # Lets the UI show "auto-identified" badges the user can confirm or reject
    # instead of silently overwriting the speaker name.
    speaker_matches: Mapped[dict | None] = mapped_column(JSON, nullable=True)
    # Where the audio came from: "device" (pulled from a HiDock), "upload"
    # (file uploaded in the browser) or "recording" (recorded in the browser).
    # NULL on combined recordings and rows that predate the column.
    source_kind: Mapped[str | None] = mapped_column(String(16), nullable=True)
    # The HiDock the audio was pulled from (serial + model id such as
    # "hidock-p1"). NULL unless source_kind is "device"; for rows that predate
    # the columns, PUT /devices/{serial}/files stamps them when a connected
    # device lists the file. Lets the UI tell "deleted from its device" from
    # "on a device that is not plugged in".
    source_device_serial: Mapped[str | None] = mapped_column(String(64), nullable=True)
    source_device_model: Mapped[str | None] = mapped_column(String(32), nullable=True)
    # Stretches with speech but no text, as VoxHub reports them:
    #   [{"start": 60.2, "end": 118.2, "reason": "error" | "no_text"}]
    # NULL when the transcript is complete.
    untranscribed: Mapped[list | None] = mapped_column(JSON, nullable=True)
    # What the transcription model did with the vocabulary it was sent
    # (context_bias): "used" or "ignored" (the model cannot take one). NULL
    # when no vocabulary was sent.
    vocabulary_bias: Mapped[str | None] = mapped_column(String(16), nullable=True)
    # Review by the LLM (services/transcript_review.py). review_requested:
    # asked for when the transcription was queued, it runs once the transcript
    # is there. review_status: NULL (never reviewed), pending, running,
    # completed or failed. review: what it did, and what it takes to undo it.
    review_requested: Mapped[bool] = mapped_column(Boolean, default=False, nullable=False, server_default="false")
    review_status: Mapped[str | None] = mapped_column(String(16), nullable=True, index=True)
    review: Mapped[dict | None] = mapped_column(JSON, nullable=True)
    created_at: Mapped[datetime] = mapped_column(DateTime, default=datetime.utcnow, nullable=False)
    updated_at: Mapped[datetime] = mapped_column(
        DateTime, default=datetime.utcnow, onupdate=datetime.utcnow, nullable=False
    )

    # Relationships
    user: Mapped["User"] = relationship(foreign_keys=[user_id])
    # Collections this transcription is in (see CollectionTranscription).
    # selectin: loaded with every query, so responses can list collection_ids.
    memberships: Mapped[list["CollectionTranscription"]] = relationship(
        lazy="selectin", cascade="all, delete-orphan", passive_deletes=True
    )

    @property
    def collection_ids(self) -> list[uuid.UUID]:
        return [m.collection_id for m in self.memberships]

    def __repr__(self) -> str:
        return f"<Transcription(id={self.id}, user_id={self.user_id}, status={self.status})>"
