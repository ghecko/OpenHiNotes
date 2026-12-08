"""A person someone named in their meetings, with or without an account.

A voice profile (models/voice_profile.py) belongs either to a user of the
instance or to one of these. A person belongs to the user who named them:
only that user sees them, and their voice is only looked for in that user's
own transcriptions.
"""
import uuid
from datetime import datetime

from sqlalchemy import DateTime, ForeignKey, String
from sqlalchemy.orm import Mapped, mapped_column

from app.database import Base


class VoicePerson(Base):
    __tablename__ = "voice_persons"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True, default=uuid.uuid4)
    owner_id: Mapped[uuid.UUID] = mapped_column(
        ForeignKey("users.id", ondelete="CASCADE"), nullable=False, index=True
    )
    name: Mapped[str] = mapped_column(String(120), nullable=False)
    created_at: Mapped[datetime] = mapped_column(DateTime, default=datetime.utcnow, nullable=False)
    updated_at: Mapped[datetime] = mapped_column(
        DateTime, default=datetime.utcnow, onupdate=datetime.utcnow, nullable=False
    )

    def __repr__(self) -> str:
        return f"<VoicePerson(id={self.id}, owner_id={self.owner_id})>"
