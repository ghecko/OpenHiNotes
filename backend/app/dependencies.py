from fastapi import Depends, HTTPException, status
from fastapi.security import HTTPBearer, HTTPAuthorizationCredentials
from sqlalchemy.ext.asyncio import AsyncSession
from app.database import get_db
from app.services.auth import AuthService
from app.services.api_keys import ApiKeyService, is_api_key
from app.models.user import User, UserRole
from sqlalchemy import select
import uuid

security = HTTPBearer()


async def get_current_user(
    credentials: HTTPAuthorizationCredentials = Depends(security),
    db: AsyncSession = Depends(get_db),
) -> User:
    """Get the current authenticated user from the JWT token.

    API keys are refused here: a route accepts them only if it opts in with
    ``get_current_user_or_api_key``.
    """
    token = credentials.credentials
    if is_api_key(token):
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="API keys are not accepted on this endpoint",
        )
    payload = AuthService.decode_token(token)

    if payload is None:
        raise HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="Invalid or expired token",
            headers={"WWW-Authenticate": "Bearer"},
        )

    user_id_str = payload.get("sub")
    if not user_id_str:
        raise HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="Invalid token",
            headers={"WWW-Authenticate": "Bearer"},
        )

    try:
        user_id = uuid.UUID(user_id_str)
    except ValueError:
        raise HTTPException(
            status_code=status.HTTP_401_UNAUTHORIZED,
            detail="Invalid token",
            headers={"WWW-Authenticate": "Bearer"},
        )

    result = await db.execute(select(User).where(User.id == user_id))
    user = result.scalars().first()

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

    return user


def get_current_user_or_api_key(scope: str):
    """Dependency for the few routes an app may call with an API key.

    A browser session (JWT) passes exactly as with ``get_current_user``. An
    API key passes only if it carries ``scope``. Because every other route
    keeps ``get_current_user``, a key can never reach account, sharing or
    admin routes, including routes added later.
    """

    async def dependency(
        credentials: HTTPAuthorizationCredentials = Depends(security),
        db: AsyncSession = Depends(get_db),
    ) -> User:
        if is_api_key(credentials.credentials):
            _, user = await ApiKeyService.authenticate(db, credentials.credentials, scope)
            return user
        return await get_current_user(credentials, db)

    return dependency


async def require_admin(
    current_user: User = Depends(get_current_user),
) -> User:
    """Require the current user to be an admin."""
    if current_user.role != UserRole.admin:
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Admin access required",
        )
    return current_user


async def require_template_manager(
    current_user: User = Depends(get_current_user),
) -> User:
    """Require template management privileges.

    Allows both full admins and the scoped ``template_manager`` role.
    Used by endpoints in the templates router that moderate or manage
    templates system-wide (approve/reject, toggle, global delete/edit).
    """
    if current_user.role not in (UserRole.admin, UserRole.template_manager):
        raise HTTPException(
            status_code=status.HTTP_403_FORBIDDEN,
            detail="Template management access required",
        )
    return current_user
