from fastapi import APIRouter, Depends, HTTPException
from sqlalchemy.ext.asyncio import AsyncSession
from sqlalchemy import select
from pydantic import BaseModel
from typing import Optional
from app.database import get_db
from app.dependencies import require_admin, get_current_user
from app.models.user import User
from app.models.app_settings import AppSetting
from app.config import settings as env_settings
from app.services.registration import RegistrationSettingsService
from app.services.email import EmailSettingsService
from app.schemas.user import EmailSettingsUpdate, EmailSettingsResponse

router = APIRouter(prefix="/settings", tags=["settings"])

# Settings keys that can be configured through the admin UI
CONFIGURABLE_KEYS = {
    "voice_fingerprinting_enabled": {
        "description": "Enable speaker voice fingerprinting (users can record voice profiles for auto-identification)",
        "default_from_env": "",
    },
    "speaker_embedding_retention_enabled": {
        "description": "Keep the (encrypted) voice embedding of every diarized speaker with its transcription, so a speaker can later be saved as a voice profile without the audio",
        "default_from_env": "",
    },
    "speaker_match_threshold": {
        "description": "How close a voice must be to a known one to be recognised (cosine distance, 0.05 to 0.9; lower = stricter). Empty = 0.3",
        "default_from_env": "speaker_match_threshold",
    },
    "api_keys_enabled": {
        "description": "Let users create API keys for apps outside the browser (desktop dictation). Keys only work on the routes that accept them; turning this off refuses every existing key",
        "default_from_env": "",
    },
    "transcript_review_enabled": {
        "description": "Let users have the LLM review a transcript with their vocabulary: misheard terms are put back (and can be undone), other words that look misheard are suggested. Costs LLM time for each transcript reviewed",
        "default_from_env": "",
    },
    "voxhub_api_url": {
        "description": "VoxHub API base URL (e.g. http://server:8000)",
        "default_from_env": "voxhub_api_url",
    },
    "voxhub_api_key": {
        "description": "VoxHub API key (leave empty if no auth required)",
        "default_from_env": "voxhub_api_key",
        "sensitive": True,
    },
    "voxhub_model": {
        "description": "Transcription model (e.g. whisper:turbo, voxtral:mini-4b, large-v3)",
        "default_from_env": "voxhub_model",
    },
    "voxhub_job_mode": {
        "description": "Enable async Job Mode for long recordings (true/false)",
        "default_from_env": "voxhub_job_mode",
    },
    "voxhub_vad_mode": {
        "description": "VAD strategy for the legacy pipeline: empty = VoxHub server default, silero (no speaker labels!), pyannote, hybrid, none",
        "default_from_env": "voxhub_vad_mode",
    },
    "voxhub_pipeline": {
        "description": "VoxHub pipeline: empty = server default, wordalign (chunks + CTC word alignment + per-word speakers), legacy (diarize then transcribe turns)",
        "default_from_env": "voxhub_pipeline",
    },
    "voxhub_transcript_mode": {
        "description": "Cohere transcript style: empty = backend default, verbatim (fillers and repetitions), clean (without disfluencies). Other backends accept and ignore it",
        "default_from_env": "voxhub_transcript_mode",
    },
    "voxhub_context_bias": {
        "description": "Send the vocabulary terms (general + collection) to VoxHub as context_bias (true/false). Only transcription backends that support biasing use them",
        "default_from_env": "voxhub_context_bias",
    },
    "voxhub_free_after_queue": {
        "description": "Once the transcription queue is empty, ask VoxHub to free its GPU memory (pyannote, aligner, language detector; POST /models/free). They reload on the next job. Requires a VoxHub with /models/free (otherwise ignored)",
        "default_from_env": "voxhub_free_after_queue",
    },
    "llm_api_url": {
        "description": "LLM API base URL (OpenAI-compatible endpoint)",
        "default_from_env": "llm_api_url",
    },
    "llm_api_key": {
        "description": "LLM API key (leave empty for local models like Ollama)",
        "default_from_env": "llm_api_key",
        "sensitive": True,
    },
    "llm_model": {
        "description": "LLM model name (e.g. gpt-4, llama3, mistral)",
        "default_from_env": "llm_model",
    },
    "llm_system_prompt": {
        "description": "System prompt for summaries (empty = built-in meeting assistant prompt)",
        "default_from_env": "llm_system_prompt",
    },
    "llm_reasoning_control": {
        "description": "How the thinking level chosen for a summary is sent to the LLM. Empty = not sent, and users get no thinking selector",
        "default_from_env": "llm_reasoning_control",
    },
    "llm_reasoning_default": {
        "description": "Thinking level used when the user keeps 'Default' (empty = let the model decide)",
        "default_from_env": "llm_reasoning_default",
    },
    "llm_reasoning_review": {
        "description": "Thinking level for Review with AI (empty = as little as the thinking control allows: off, otherwise low)",
        "default_from_env": "llm_reasoning_review",
    },
    "llm_extra_body": {
        "description": "JSON object merged into every LLM request, e.g. {\"top_p\": 0.9} or {\"chat_template_kwargs\": {...}}",
        "default_from_env": "llm_extra_body",
    },
    "llm_idle_timeout": {
        "description": "Seconds without any token from the LLM before a request is abandoned (includes the prompt processing before the first token)",
        "default_from_env": "llm_idle_timeout",
    },
    "llm_max_duration": {
        "description": "Maximum seconds for one generation (summary or chat answer)",
        "default_from_env": "llm_max_duration",
    },
    "llm_summary_concurrency": {
        "description": "Summaries generated in parallel (1-8). Others wait in the queue",
        "default_from_env": "llm_summary_concurrency",
    },
}


def _validate_setting(key: str, value: str) -> None:
    """Reject values the services would silently ignore. Empty = default."""
    from app.services.llm import REASONING_CONTROLS, parse_extra_body

    v = (value or "").strip()
    if not v:
        return
    if key == "voxhub_transcript_mode" and v not in ("verbatim", "clean"):
        raise HTTPException(
            status_code=400,
            detail="voxhub_transcript_mode must be empty, 'verbatim' or 'clean'",
        )
    if key == "llm_reasoning_control" and v not in REASONING_CONTROLS:
        raise HTTPException(
            status_code=400,
            detail=f"Unknown reasoning control '{v}' (allowed: {', '.join(k for k in REASONING_CONTROLS if k)})",
        )
    if key in ("llm_reasoning_default", "llm_reasoning_review"):
        levels = {l for c in REASONING_CONTROLS.values() for l in c["levels"]}
        if v not in levels:
            raise HTTPException(status_code=400, detail=f"Unknown reasoning level '{v}'")
    if key == "llm_extra_body":
        try:
            parse_extra_body(v)
        except ValueError as e:
            raise HTTPException(status_code=400, detail=f"Invalid JSON for extra body: {e}")
    if key in ("llm_idle_timeout", "llm_max_duration"):
        try:
            if float(v) <= 0:
                raise ValueError
        except ValueError:
            raise HTTPException(status_code=400, detail=f"{key} must be a positive number of seconds")
    if key == "speaker_match_threshold":
        try:
            if not 0.05 <= float(v) <= 0.9:
                raise ValueError
        except ValueError:
            raise HTTPException(status_code=400, detail="speaker_match_threshold must be a number between 0.05 and 0.9")
    if key == "llm_summary_concurrency":
        try:
            if not 1 <= int(v) <= 8:
                raise ValueError
        except ValueError:
            raise HTTPException(status_code=400, detail="llm_summary_concurrency must be an integer between 1 and 8")


class SettingUpdate(BaseModel):
    value: str


class SettingsBulkUpdate(BaseModel):
    """Several settings saved at once (all validated first, one transaction)."""
    values: dict[str, str]


class SettingResponse(BaseModel):
    key: str
    value: str
    description: Optional[str] = None
    source: str  # "database" or "environment"


class SettingsResponse(BaseModel):
    settings: list[SettingResponse]


def _get_env_default(key: str) -> str:
    """Get the environment variable default for a setting."""
    env_attr = CONFIGURABLE_KEYS.get(key, {}).get("default_from_env", key)
    value = getattr(env_settings, env_attr, "")
    # A setting is text here, whatever its type in the environment (a number
    # there must not break the list of settings)
    return value if isinstance(value, str) else "" if value is None else str(value)


@router.get("", response_model=SettingsResponse)
async def get_settings(
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Get all configurable settings (admin only)."""
    # Fetch all saved settings from DB
    result = await db.execute(
        select(AppSetting).where(AppSetting.key.in_(CONFIGURABLE_KEYS.keys()))
    )
    db_settings = {s.key: s for s in result.scalars().all()}

    settings_list = []
    for key, meta in CONFIGURABLE_KEYS.items():
        if key in db_settings:
            value = db_settings[key].value
            # Mask sensitive values
            if meta.get("sensitive") and value:
                display_value = value[:4] + "..." + value[-4:] if len(value) > 8 else "****"
            else:
                display_value = value
            settings_list.append(
                SettingResponse(
                    key=key,
                    value=display_value,
                    description=meta["description"],
                    source="database",
                )
            )
        else:
            env_val = _get_env_default(key)
            if meta.get("sensitive") and env_val:
                display_value = env_val[:4] + "..." + env_val[-4:] if len(env_val) > 8 else "****"
            else:
                display_value = env_val
            settings_list.append(
                SettingResponse(
                    key=key,
                    value=display_value,
                    description=meta["description"],
                    source="environment",
                )
            )

    return SettingsResponse(settings=settings_list)


# ── Feature Flags (readable by all authenticated users) ──────────────

FEATURE_FLAG_KEYS = {
    "voice_fingerprinting_enabled",
    "speaker_embedding_retention_enabled",
    "api_keys_enabled",
    "transcript_review_enabled",
}


@router.get("/features")
async def get_feature_flags(
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Get feature flags (available to all authenticated users)."""
    result = await db.execute(
        select(AppSetting).where(AppSetting.key.in_(FEATURE_FLAG_KEYS))
    )
    db_settings = {s.key: s.value for s in result.scalars().all()}

    flags = {}
    for key in FEATURE_FLAG_KEYS:
        flags[key] = db_settings.get(key, "false").lower() == "true"
    return flags


@router.get("/llm-features")
async def get_llm_features(
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Thinking levels the configured LLM accepts (available to all authenticated users)."""
    from app.services.llm import LLMService
    return await LLMService.get_features(db)


@router.get("/llm-reasoning-controls")
async def get_llm_reasoning_controls(current_user: User = Depends(require_admin)):
    """Reasoning dialects the admin can choose from, with their levels (admin only)."""
    from app.services.llm import REASONING_CONTROLS
    return [{"value": k, "label": v["label"], "levels": v["levels"]} for k, v in REASONING_CONTROLS.items()]


# ── Registration Settings ──────────────────────────────────────────────
# These must be defined BEFORE the generic /{key} routes below,
# otherwise FastAPI matches PUT /settings/registration to /{key}
# with key="registration", causing a 422.


class RegistrationSettingsUpdate(BaseModel):
    registration_enabled: Optional[bool] = None
    approval_required: Optional[bool] = None
    allowed_domains: Optional[list[str]] = None


@router.get("/registration")
async def get_registration_settings(
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Get registration settings (admin only)."""
    data = await RegistrationSettingsService.get_all(db)
    return data


@router.put("/registration")
async def update_registration_settings(
    body: RegistrationSettingsUpdate,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Update registration settings (admin only)."""
    if body.registration_enabled is not None:
        await RegistrationSettingsService.set_registration_enabled(db, body.registration_enabled)
    if body.approval_required is not None:
        await RegistrationSettingsService.set_approval_required(db, body.approval_required)
    if body.allowed_domains is not None:
        await RegistrationSettingsService.set_allowed_domains(db, body.allowed_domains)
    await db.commit()
    return await RegistrationSettingsService.get_all(db)


# ── Email / SMTP Settings ─────────────────────────────────────────────


@router.get("/email", response_model=EmailSettingsResponse)
async def get_email_settings(
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Get email/SMTP settings (admin only)."""
    data = await EmailSettingsService.get_all(db)
    is_configured = await EmailSettingsService.is_configured(db)
    # Mask password for display
    masked_data = {**data}
    if masked_data.get("smtp_password"):
        pwd = masked_data["smtp_password"]
        masked_data["smtp_password"] = pwd[:2] + "***" + pwd[-2:] if len(pwd) > 4 else "****"
    return EmailSettingsResponse(**masked_data, is_configured=is_configured)


@router.put("/email", response_model=EmailSettingsResponse)
async def update_email_settings(
    body: EmailSettingsUpdate,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Update email/SMTP settings (admin only)."""
    updates = {k: v for k, v in body.model_dump().items() if v is not None}
    await EmailSettingsService.update(db, updates)
    # Return updated settings
    data = await EmailSettingsService.get_all(db)
    is_configured = await EmailSettingsService.is_configured(db)
    masked_data = {**data}
    if masked_data.get("smtp_password"):
        pwd = masked_data["smtp_password"]
        masked_data["smtp_password"] = pwd[:2] + "***" + pwd[-2:] if len(pwd) > 4 else "****"
    return EmailSettingsResponse(**masked_data, is_configured=is_configured)


@router.post("/email/test")
async def test_email(
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Send a test email to the current admin user to verify SMTP settings."""
    is_configured = await EmailSettingsService.is_configured(db)
    if not is_configured:
        raise HTTPException(status_code=400, detail="SMTP is not configured")

    from app.services.email import EmailService
    success = await EmailService.send_email(
        db,
        current_user.email,
        "OpenHiNotes - Test Email",
        "<html><body><h2>SMTP Configuration Test</h2><p>If you're reading this, your email settings are working correctly!</p></body></html>",
        "SMTP Configuration Test\n\nIf you're reading this, your email settings are working correctly!",
    )
    if success:
        return {"message": f"Test email sent to {current_user.email}"}
    raise HTTPException(status_code=500, detail="Failed to send test email. Check your SMTP settings and server logs.")


# ── Audio / Keep-Audio Settings ───────────────────────────────────────

KEEP_AUDIO_SETTING_KEY = "keep_audio_enabled"


class KeepAudioSettingsUpdate(BaseModel):
    keep_audio_enabled: bool


@router.get("/audio")
async def get_audio_settings(
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Get audio-related settings. Available to all authenticated users."""
    result = await db.execute(
        select(AppSetting).where(AppSetting.key == KEEP_AUDIO_SETTING_KEY)
    )
    setting = result.scalars().first()
    keep_audio_enabled = setting.value.lower() == "true" if setting else True  # default: enabled
    return {"keep_audio_enabled": keep_audio_enabled}


@router.put("/audio")
async def update_audio_settings(
    body: KeepAudioSettingsUpdate,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Update audio settings (admin only)."""
    result = await db.execute(
        select(AppSetting).where(AppSetting.key == KEEP_AUDIO_SETTING_KEY)
    )
    setting = result.scalars().first()

    if setting:
        setting.value = str(body.keep_audio_enabled).lower()
    else:
        setting = AppSetting(
            key=KEEP_AUDIO_SETTING_KEY,
            value=str(body.keep_audio_enabled).lower(),
            description="Allow users to keep audio files with their transcriptions",
        )
        db.add(setting)

    await db.commit()
    return {"keep_audio_enabled": body.keep_audio_enabled}


# ── Groups Settings ────────────────────────────────────────────────────

ALLOW_USER_GROUP_CREATION_KEY = "allow_user_group_creation"


class GroupsSettingsUpdate(BaseModel):
    allow_user_group_creation: bool


@router.get("/groups")
async def get_groups_settings(
    current_user: User = Depends(get_current_user),
    db: AsyncSession = Depends(get_db),
):
    """Get group-related settings. Available to all authenticated users."""
    result = await db.execute(
        select(AppSetting).where(AppSetting.key == ALLOW_USER_GROUP_CREATION_KEY)
    )
    setting = result.scalars().first()
    allowed = setting.value.lower() == "true" if setting else False  # default: disabled
    return {"allow_user_group_creation": allowed}


@router.put("/groups")
async def update_groups_settings(
    body: GroupsSettingsUpdate,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Update group creation settings (admin only)."""
    result = await db.execute(
        select(AppSetting).where(AppSetting.key == ALLOW_USER_GROUP_CREATION_KEY)
    )
    setting = result.scalars().first()
    if setting:
        setting.value = str(body.allow_user_group_creation).lower()
    else:
        setting = AppSetting(
            key=ALLOW_USER_GROUP_CREATION_KEY,
            value=str(body.allow_user_group_creation).lower(),
            description="Allow non-admin users to create their own groups",
        )
        db.add(setting)
    await db.commit()
    return {"allow_user_group_creation": body.allow_user_group_creation}


# ── Connectivity checks ────────────────────────────────────────────────


class ConnectionTestRequest(BaseModel):
    """Optional overrides so the admin can test values before saving them.

    Any field left empty falls back to the effective setting (DB, then env).
    The API key is never echoed back.
    """
    api_url: Optional[str] = None
    api_key: Optional[str] = None
    model: Optional[str] = None


@router.post("/test/{service}")
async def test_service_connection(
    service: str,
    body: Optional[ConnectionTestRequest] = None,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Check that the backend can reach VoxHub or the LLM, and list its models (admin only).

    The probe runs from the backend container, so it sees the same DNS,
    network and TLS setup as a real transcription or summary request.
    """
    from app.services.settings_service import get_effective_setting
    from app.services.connectivity import check_llm, check_voxhub

    if service not in ("llm", "voxhub"):
        raise HTTPException(status_code=400, detail=f"Unknown service: {service}")

    body = body or ConnectionTestRequest()
    prefix = f"{service}_"
    api_url = (body.api_url or "").strip() or await get_effective_setting(db, f"{prefix}api_url")
    api_key = (body.api_key or "").strip() or await get_effective_setting(db, f"{prefix}api_key")
    model = (body.model or "").strip() or await get_effective_setting(db, f"{prefix}model")

    if service == "llm":
        return await check_llm(api_url, api_key, model, env_settings.llm_ssl_verify)
    return await check_voxhub(api_url, api_key, model, env_settings.voxhub_ssl_verify)


# ── Generic key/value settings ─────────────────────────────────────────


@router.put("")
async def update_settings_bulk(
    body: SettingsBulkUpdate,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Save several settings in one request (admin only).

    Everything is validated before anything is written, so a bad value rejects
    the whole batch instead of leaving it half applied.
    """
    unknown = [k for k in body.values if k not in CONFIGURABLE_KEYS]
    if unknown:
        raise HTTPException(status_code=400, detail=f"Unknown setting: {', '.join(unknown)}")
    for key, value in body.values.items():
        _validate_setting(key, value)

    result = await db.execute(select(AppSetting).where(AppSetting.key.in_(list(body.values))))
    existing = {s.key: s for s in result.scalars().all()}
    for key, value in body.values.items():
        if key in existing:
            existing[key].value = value
        else:
            db.add(AppSetting(key=key, value=value, description=CONFIGURABLE_KEYS[key]["description"]))
    await db.commit()
    return {"status": "updated", "keys": list(body.values)}


@router.put("/{key}")
async def update_setting(
    key: str,
    body: SettingUpdate,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Update a single setting (admin only)."""
    if key not in CONFIGURABLE_KEYS:
        raise HTTPException(status_code=400, detail=f"Unknown setting: {key}")
    _validate_setting(key, body.value)

    result = await db.execute(select(AppSetting).where(AppSetting.key == key))
    setting = result.scalars().first()

    if setting:
        setting.value = body.value
    else:
        setting = AppSetting(
            key=key,
            value=body.value,
            description=CONFIGURABLE_KEYS[key]["description"],
        )
        db.add(setting)

    await db.commit()
    return {"key": key, "status": "updated"}


@router.delete("/{key}")
async def reset_setting(
    key: str,
    current_user: User = Depends(require_admin),
    db: AsyncSession = Depends(get_db),
):
    """Reset a setting to its environment default (admin only)."""
    if key not in CONFIGURABLE_KEYS:
        raise HTTPException(status_code=400, detail=f"Unknown setting: {key}")

    result = await db.execute(select(AppSetting).where(AppSetting.key == key))
    setting = result.scalars().first()

    if setting:
        await db.delete(setting)
        await db.commit()

    return {"key": key, "status": "reset_to_default"}
