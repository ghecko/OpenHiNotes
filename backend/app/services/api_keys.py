"""API keys: long-lived credentials for apps outside the browser.

A key is ``ohn_`` followed by 256 random bits. It is sent like a session
token (``Authorization: Bearer ohn_...``) but is accepted only by the routes
that opt in through ``dependencies.get_current_user_or_api_key(scope)``.
"""
import hashlib
import logging
import secrets
from datetime import datetime, timedelta
from typing import List, Optional, Tuple

from fastapi import HTTPException, status
from sqlalchemy import func, select
from sqlalchemy.ext.asyncio import AsyncSession

from app.models.api_key import ApiKey
from app.models.app_settings import AppSetting
from app.models.user import User

logger = logging.getLogger(__name__)

API_KEY_PREFIX = "ohn_"
# Admin switch (app_settings). Off by default; off also refuses existing keys.
ENABLED_SETTING_KEY = "api_keys_enabled"
MAX_KEYS_PER_USER = 20

SCOPE_TRANSCRIBE = "transcribe"
SCOPE_RECORD = "record"
# scope -> what a key carrying it may do
SCOPES = {
    SCOPE_TRANSCRIBE: "Send audio and get the text back (one-shot, nothing is stored)",
    SCOPE_RECORD: "Add recordings to the account: they are transcribed and kept like any other",
}
# A key only writes to the account when that was asked for at its creation
DEFAULT_SCOPES = [SCOPE_TRANSCRIBE]

_DISPLAY_PREFIX_LENGTH = len(API_KEY_PREFIX) + 6
# last_used_at is informative: one write a minute per key is enough
_LAST_USED_RESOLUTION = timedelta(minutes=1)


def is_api_key(token: str) -> bool:
    return token.startswith(API_KEY_PREFIX)


def generate_key() -> str:
    return API_KEY_PREFIX + secrets.token_urlsafe(32)


def hash_key(key: str) -> str:
    """The key is 256 random bits, so there is nothing to brute-force and a
    plain SHA-256 is enough (a slow password hash would only slow requests)."""
    return hashlib.sha256(key.encode("utf-8")).hexdigest()


class ApiKeyService:
    @staticmethod
    async def is_enabled(db: AsyncSession) -> bool:
        setting = (await db.execute(
            select(AppSetting).where(AppSetting.key == ENABLED_SETTING_KEY)
        )).scalars().first()
        return bool(setting and (setting.value or "").strip().lower() == "true")

    @staticmethod
    async def create(
        db: AsyncSession,
        user: User,
        name: str,
        scopes: Optional[List[str]] = None,
        expires_in_days: Optional[int] = None,
    ) -> Tuple[ApiKey, str]:
        """Create a key for ``user``. Returns the row and the key itself, which
        is not stored and cannot be shown again."""
        if not await ApiKeyService.is_enabled(db):
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail="API keys are disabled on this server",
            )
        scopes = list(dict.fromkeys(DEFAULT_SCOPES if scopes is None else scopes))
        unknown = [s for s in scopes if s not in SCOPES]
        if unknown or not scopes:
            raise HTTPException(
                status_code=status.HTTP_400_BAD_REQUEST,
                detail=f"Unknown scope: {', '.join(unknown)}" if unknown
                else f"A key needs at least one scope ({', '.join(SCOPES)})",
            )
        count = (await db.execute(
            select(func.count()).select_from(ApiKey).where(ApiKey.user_id == user.id)
        )).scalar_one()
        if count >= MAX_KEYS_PER_USER:
            raise HTTPException(
                status_code=status.HTTP_400_BAD_REQUEST,
                detail=f"You already have {MAX_KEYS_PER_USER} API keys. Revoke one first",
            )

        key = generate_key()
        now = datetime.utcnow()
        api_key = ApiKey(
            user_id=user.id,
            name=name,
            prefix=key[:_DISPLAY_PREFIX_LENGTH],
            key_hash=hash_key(key),
            scopes=scopes,
            created_at=now,
            expires_at=now + timedelta(days=expires_in_days) if expires_in_days else None,
        )
        db.add(api_key)
        await db.commit()
        await db.refresh(api_key)
        logger.info("API key %s (%s) created by %s", api_key.id, api_key.prefix, user.email)
        return api_key, key

    @staticmethod
    async def authenticate(
        db: AsyncSession, token: str, scope: Optional[str]
    ) -> Tuple[ApiKey, User]:
        """Resolve a key sent by a client to its row and its user.

        ``scope`` is what the called route requires; ``None`` accepts any
        valid key (used only to let a key describe itself).
        """
        if not await ApiKeyService.is_enabled(db):
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail="API keys are disabled on this server",
            )
        api_key = (await db.execute(
            select(ApiKey).where(ApiKey.key_hash == hash_key(token))
        )).scalars().first()
        if api_key is None:
            raise HTTPException(
                status_code=status.HTTP_401_UNAUTHORIZED,
                detail="Invalid API key",
                headers={"WWW-Authenticate": "Bearer"},
            )
        now = datetime.utcnow()
        if api_key.expires_at is not None and api_key.expires_at <= now:
            raise HTTPException(
                status_code=status.HTTP_401_UNAUTHORIZED,
                detail="API key expired",
                headers={"WWW-Authenticate": "Bearer"},
            )
        if scope is not None and scope not in (api_key.scopes or []):
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail=f"This API key does not have the '{scope}' scope",
            )

        user = (await db.execute(select(User).where(User.id == api_key.user_id))).scalars().first()
        if not user:
            raise HTTPException(
                status_code=status.HTTP_401_UNAUTHORIZED,
                detail="User not found",
                headers={"WWW-Authenticate": "Bearer"},
            )
        if not user.is_active:
            raise HTTPException(
                status_code=status.HTTP_403_FORBIDDEN,
                detail="User is inactive",
            )

        if api_key.last_used_at is None or now - api_key.last_used_at >= _LAST_USED_RESOLUTION:
            api_key.last_used_at = now
            await db.commit()
        return api_key, user
