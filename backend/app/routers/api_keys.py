from fastapi import APIRouter, Depends, HTTPException, status
from fastapi.security import HTTPAuthorizationCredentials
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy import select
from typing import List
import logging
import uuid
from app.database import get_db
from app.dependencies import get_current_user, require_admin, security
from app.models.api_key import ApiKey
from app.models.user import User
from app.schemas.api_key import (
    ApiKeyAdminResponse,
    ApiKeyCreate,
    ApiKeyCreated,
    ApiKeyIdentity,
    ApiKeyResponse,
)
from app.services.api_keys import ApiKeyService, is_api_key

logger = logging.getLogger(__name__)

router = APIRouter(prefix="/api-keys", tags=["api-keys"])

# Keys are managed from a browser session only: every route here except
# /current depends on get_current_user, which refuses API keys. A stolen key
# can therefore not list, create or revoke keys.


@router.get("", response_model=List[ApiKeyResponse])
async def list_api_keys(
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """The current user's API keys (never the keys themselves)."""
    result = await db.execute(
        select(ApiKey).where(ApiKey.user_id == current_user.id).order_by(ApiKey.created_at)
    )
    return list(result.scalars().all())


@router.post("", response_model=ApiKeyCreated, status_code=status.HTTP_201_CREATED)
async def create_api_key(
    payload: ApiKeyCreate,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Create a key. The answer is the only place the key is ever returned."""
    api_key, key = await ApiKeyService.create(
        db, current_user, payload.name, payload.scopes, payload.expires_in_days
    )
    return ApiKeyCreated(**ApiKeyResponse.model_validate(api_key).model_dump(), key=key)


@router.get("/current", response_model=ApiKeyIdentity)
async def describe_current_api_key(
    credentials: HTTPAuthorizationCredentials = Depends(security),
    db: AsyncSession = Depends(get_db),
):
    """Called WITH an API key: what the key is and whose it is.

    Lets an app check the key it was given and show "connected as ...".
    """
    if not is_api_key(credentials.credentials):
        raise HTTPException(
            status_code=status.HTTP_400_BAD_REQUEST,
            detail="Call this endpoint with an API key",
        )
    api_key, user = await ApiKeyService.authenticate(db, credentials.credentials, scope=None)
    return ApiKeyIdentity(
        name=api_key.name,
        prefix=api_key.prefix,
        scopes=api_key.scopes or [],
        expires_at=api_key.expires_at,
        user_email=user.email,
        user_display_name=user.display_name,
    )


@router.get("/admin/all", response_model=List[ApiKeyAdminResponse])
async def list_all_api_keys(
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Every user's API keys (admin only)."""
    result = await db.execute(
        select(ApiKey, User)
        .join(User, User.id == ApiKey.user_id)
        .order_by(User.email, ApiKey.created_at)
    )
    return [
        ApiKeyAdminResponse(
            **ApiKeyResponse.model_validate(api_key).model_dump(),
            user_id=user.id,
            user_email=user.email,
            user_display_name=user.display_name,
        )
        for api_key, user in result.all()
    ]


@router.delete("/admin/{key_id}", status_code=status.HTTP_204_NO_CONTENT)
async def revoke_any_api_key(
    key_id: uuid.UUID,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Revoke any user's key (admin only)."""
    api_key = (await db.execute(select(ApiKey).where(ApiKey.id == key_id))).scalars().first()
    if api_key is None:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="API key not found")
    logger.info("API key %s (%s) revoked by admin %s", api_key.id, api_key.prefix, current_user.email)
    await db.delete(api_key)
    await db.commit()


@router.delete("/{key_id}", status_code=status.HTTP_204_NO_CONTENT)
async def revoke_api_key(
    key_id: uuid.UUID,
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Revoke one of the current user's keys. It stops working at once."""
    api_key = (await db.execute(
        select(ApiKey).where(ApiKey.id == key_id, ApiKey.user_id == current_user.id)
    )).scalars().first()
    if api_key is None:
        raise HTTPException(status_code=status.HTTP_404_NOT_FOUND, detail="API key not found")
    logger.info("API key %s (%s) revoked by %s", api_key.id, api_key.prefix, current_user.email)
    await db.delete(api_key)
    await db.commit()
