from sqlalchemy import String, DateTime, ForeignKey, JSON
from sqlalchemy.orm import mapped_column, Mapped
import uuid
from datetime import datetime
from app.database import Base


class ApiKey(Base):
    """A long-lived credential for an app that is not the browser.

    The desktop dictation app sends it as ``Authorization: Bearer ohn_...``.
    Only the SHA-256 of the key is stored: the key itself is shown once, when
    it is created. ``scopes`` lists what the key may do. A route accepts API
    keys only if it asks for one of these scopes (see ``dependencies.py``);
    every other route refuses them.
    """

    __tablename__ = "api_keys"

    id: Mapped[uuid.UUID] = mapped_column(primary_key=True, default=uuid.uuid4)
    user_id: Mapped[uuid.UUID] = mapped_column(
        ForeignKey("users.id", ondelete="CASCADE"), nullable=False, index=True
    )
    # Name the user gave the key ("Home PC"), to tell keys apart
    name: Mapped[str] = mapped_column(String(60), nullable=False)
    # First characters of the key, shown in lists next to the name
    prefix: Mapped[str] = mapped_column(String(16), nullable=False)
    key_hash: Mapped[str] = mapped_column(String(64), nullable=False, unique=True, index=True)
    scopes: Mapped[list] = mapped_column(JSON, nullable=False, default=list)
    created_at: Mapped[datetime] = mapped_column(DateTime, default=datetime.utcnow, nullable=False)
    # Updated at most once a minute (see ApiKeyService.authenticate)
    last_used_at: Mapped[datetime | None] = mapped_column(DateTime, nullable=True)
    # NULL = never expires
    expires_at: Mapped[datetime | None] = mapped_column(DateTime, nullable=True)

    def __repr__(self) -> str:
        return f"<ApiKey(id={self.id}, user_id={self.user_id}, prefix={self.prefix})>"
