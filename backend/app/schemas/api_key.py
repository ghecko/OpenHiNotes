from pydantic import BaseModel, Field, field_validator
from typing import List, Optional
from datetime import datetime
import uuid


class ApiKeyCreate(BaseModel):
    name: str = Field(..., max_length=60)
    # None = the default scopes (transcription only)
    scopes: Optional[List[str]] = Field(None, max_length=16)
    # None = the key never expires
    expires_in_days: Optional[int] = Field(None, ge=1, le=3650)

    @field_validator("name")
    @classmethod
    def _name_not_blank(cls, v: str) -> str:
        v = v.strip()
        if not v:
            raise ValueError("Give the key a name")
        return v


class ApiKeyResponse(BaseModel):
    id: uuid.UUID
    name: str
    prefix: str
    scopes: List[str] = []
    created_at: datetime
    last_used_at: Optional[datetime] = None
    expires_at: Optional[datetime] = None

    class Config:
        from_attributes = True


class ApiKeyCreated(ApiKeyResponse):
    """Answer to a creation: the only time the key itself is returned."""
    key: str


class ApiKeyAdminResponse(ApiKeyResponse):
    user_id: uuid.UUID
    user_email: str
    user_display_name: Optional[str] = None


class ApiKeyIdentity(BaseModel):
    """What a key is and whose it is, for the app that holds it."""
    name: str
    prefix: str
    scopes: List[str] = []
    expires_at: Optional[datetime] = None
    user_email: str
    user_display_name: Optional[str] = None
