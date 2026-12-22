"""Speaker identification service.

Handles:
- Encrypting / decrypting voice embeddings (AES-256-GCM)
- Sending audio to VoxHub for embedding extraction
- Comparing speaker embeddings via cosine distance
- Matching unknown speakers against all active voice profiles

Encryption rationale:
  Voice embeddings are biometric data under GDPR. We encrypt them at rest
  using AES-256-GCM with a server-side key (VOICE_EMBEDDING_KEY env var).
  Each embedding gets a unique 12-byte nonce.  The key never leaves the
  server; if the database is compromised, the embeddings are useless
  without the key.
"""

import hashlib
import json
import logging
import os
import struct
import uuid
from typing import Dict, List, Optional, Tuple

import httpx
import numpy as np
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from sqlalchemy import delete as sa_delete, func, select
from sqlalchemy.ext.asyncio import AsyncSession

from app.config import settings
from app.models.user import User
from app.models.voice_person import VoicePerson
from app.models.voice_profile import VoiceProfile
from app.models.transcription_speaker_embedding import TranscriptionSpeakerEmbedding
from app.schemas.voice_profile import SpeakerMatchResult

logger = logging.getLogger(__name__)

# Embedding space VoxHub must be using for stored profiles to be comparable.
# VoxHub reports it as `speaker_embedding_model` next to `speaker_embeddings`
# and as `model` on /v1/audio/embeddings.
#
# Switched on 2026-09-27 from pyannote/embedding (512-d) to the model the
# speaker-diarization-community-1 pipeline clusters with (WeSpeaker ResNet34,
# 256-d). Measured on six meeting recordings (VoxHub bench/embedding_models.py):
# same voice across recordings <= 0.227, different voices >= 0.369, so the
# 0.3 matching threshold sits in the gap. pyannote/embedding had the same
# person on two microphones at 0.36-0.58 and a Teams synthetic voice at 0.22
# from a real speaker. Profiles from the old space are skipped, not compared.
EXPECTED_EMBEDDING_MODEL = "pyannote/speaker-diarization-community-1#embedding"
EXPECTED_EMBEDDING_DIM = 256

# ---------------------------------------------------------------------------
# Encryption helpers
# ---------------------------------------------------------------------------

def _derive_key_from_raw(raw_key: str) -> bytes:
    """Derive a 256-bit AES key from a raw key string.

    - 64-char hex string → decoded directly as 32 bytes
    - Any other string   → SHA-256 hashed to 32 bytes
    """
    if len(raw_key) == 64:
        try:
            return bytes.fromhex(raw_key)
        except ValueError:
            pass
    return hashlib.sha256(raw_key.encode()).digest()


def _get_encryption_key() -> bytes:
    """Derive a 256-bit AES key from the configured secret.

    Uses VOICE_EMBEDDING_KEY if set, otherwise falls back to
    a HKDF derivation from SECRET_KEY (so the feature works out of
    the box in development without an extra env var).
    """
    raw_key = os.getenv("VOICE_EMBEDDING_KEY", "")
    if raw_key:
        return _derive_key_from_raw(raw_key)

    # Fallback: derive from the app's SECRET_KEY
    return hashlib.sha256(f"voice-embedding-{settings.secret_key}".encode()).digest()


def _get_old_encryption_key() -> Optional[bytes]:
    """Get the previous encryption key for key rotation.

    Returns None if VOICE_EMBEDDING_KEY_OLD is not set.
    """
    raw_key = os.getenv("VOICE_EMBEDDING_KEY_OLD", "")
    if not raw_key:
        return None
    return _derive_key_from_raw(raw_key)


def encrypt_embedding(embedding: List[float]) -> Tuple[bytes, bytes, bytes]:
    """Encrypt a float embedding vector using AES-256-GCM.

    Args:
        embedding: List of floats (typically 512 values).

    Returns:
        (ciphertext, nonce, tag) — all bytes objects.
    """
    key = _get_encryption_key()
    aesgcm = AESGCM(key)
    nonce = os.urandom(12)  # 96-bit nonce for GCM

    # Serialize floats as packed binary (much smaller than JSON)
    plaintext = struct.pack(f"<{len(embedding)}f", *embedding)

    # GCM encrypt returns ciphertext + tag concatenated
    ct_with_tag = aesgcm.encrypt(nonce, plaintext, None)

    # Split: last 16 bytes are the GCM tag
    ciphertext = ct_with_tag[:-16]
    tag = ct_with_tag[-16:]

    return ciphertext, nonce, tag


def decrypt_embedding(ciphertext: bytes, nonce: bytes, tag: bytes) -> List[float]:
    """Decrypt an AES-256-GCM encrypted embedding back to a list of floats.

    Raises:
        cryptography.exceptions.InvalidTag: If the data was tampered with.
    """
    return _decrypt_embedding_with_key(_get_encryption_key(), ciphertext, nonce, tag)


def _decrypt_embedding_with_key(
    key: bytes, ciphertext: bytes, nonce: bytes, tag: bytes
) -> List[float]:
    """Decrypt an embedding using a specific key."""
    aesgcm = AESGCM(key)
    plaintext = aesgcm.decrypt(nonce, ciphertext + tag, None)
    num_floats = len(plaintext) // 4
    return list(struct.unpack(f"<{num_floats}f", plaintext))


def _encrypt_embedding_with_key(
    key: bytes, embedding: List[float]
) -> Tuple[bytes, bytes, bytes]:
    """Encrypt an embedding using a specific key."""
    aesgcm = AESGCM(key)
    nonce = os.urandom(12)
    plaintext = struct.pack(f"<{len(embedding)}f", *embedding)
    ct_with_tag = aesgcm.encrypt(nonce, plaintext, None)
    ciphertext = ct_with_tag[:-16]
    tag = ct_with_tag[-16:]
    return ciphertext, nonce, tag


# ---------------------------------------------------------------------------
# Key rotation
# ---------------------------------------------------------------------------

async def rotate_encryption_key(db: AsyncSession) -> Dict[str, int]:
    """Re-encrypt all voice profiles from the old key to the new key.

    Prerequisites:
      1. Set VOICE_EMBEDDING_KEY to the NEW key.
      2. Set VOICE_EMBEDDING_KEY_OLD to the PREVIOUS key.
      3. Call this function (via the admin API or CLI).
      4. After success, remove VOICE_EMBEDDING_KEY_OLD from the environment.

    Returns:
        {"rotated": n, "failed": m, "total": t}
    """
    old_key = _get_old_encryption_key()
    if old_key is None:
        raise ValueError(
            "VOICE_EMBEDDING_KEY_OLD is not set. "
            "Set it to the previous key before rotating."
        )

    new_key = _get_encryption_key()
    if old_key == new_key:
        raise ValueError(
            "Old and new encryption keys are identical. "
            "Set VOICE_EMBEDDING_KEY to the new key and "
            "VOICE_EMBEDDING_KEY_OLD to the previous key."
        )

    # Load all profiles (including inactive)
    result = await db.execute(select(VoiceProfile))
    all_profiles = list(result.scalars().all())

    rotated = 0
    failed = 0

    for vp in all_profiles:
        try:
            # Decrypt with old key
            embedding = _decrypt_embedding_with_key(
                old_key, vp.encrypted_embedding, vp.encryption_nonce, vp.encryption_tag
            )
            # Re-encrypt with new key
            ciphertext, nonce, tag = _encrypt_embedding_with_key(new_key, embedding)
            # Update the row
            vp.encrypted_embedding = ciphertext
            vp.encryption_nonce = nonce
            vp.encryption_tag = tag
            rotated += 1
        except Exception as e:
            logger.error("Key rotation failed for profile %s: %s", vp.id, e)
            failed += 1

    await db.commit()

    logger.info(
        "Key rotation complete: %d rotated, %d failed, %d total",
        rotated, failed, len(all_profiles),
    )
    return {"rotated": rotated, "failed": failed, "total": len(all_profiles)}


# ---------------------------------------------------------------------------
# VoxHub embedding extraction
# ---------------------------------------------------------------------------

async def extract_embedding_via_voxhub(
    file_path: str,
    db: Optional[AsyncSession] = None,
) -> List[float]:
    """Send an audio file to VoxHub and get back a 512-dim speaker embedding.

    Uses the new ``POST /v1/audio/embeddings`` endpoint on VoxHub.
    """
    from app.services.transcription import TranscriptionService

    cfg = await TranscriptionService._resolve_transcription_settings(db)
    headers = TranscriptionService._build_auth_headers(cfg["api_key"])
    url = f"{cfg['api_url']}/v1/audio/embeddings"

    with open(file_path, "rb") as f:
        files = {"file": (os.path.basename(file_path), f, "audio/mpeg")}
        async with httpx.AsyncClient(
            timeout=60.0, verify=settings.voxhub_ssl_verify
        ) as client:
            response = await client.post(url, files=files, headers=headers)

    if response.status_code != 200:
        raise Exception(
            f"VoxHub embedding extraction failed: {response.status_code} - {response.text}"
        )

    data = response.json()
    embedding = data.get("embedding")
    if not embedding or not isinstance(embedding, list):
        raise Exception("VoxHub returned invalid embedding response")
    model_id = data.get("model")
    if (model_id and model_id != EXPECTED_EMBEDDING_MODEL) or len(embedding) != EXPECTED_EMBEDDING_DIM:
        raise Exception(
            f"VoxHub embeds with {model_id!r} ({len(embedding)}-d) but profiles use "
            f"{EXPECTED_EMBEDDING_MODEL!r} ({EXPECTED_EMBEDDING_DIM}-d); "
            "set VOXHUB_EMBEDDING_MODEL on VoxHub to match"
        )

    return embedding


# ---------------------------------------------------------------------------
# Cosine distance
# ---------------------------------------------------------------------------

def cosine_distance(a: List[float], b: List[float]) -> float:
    """Compute cosine distance between two vectors.

    Returns a value in [0, 2]:
      0.0 = identical
      1.0 = orthogonal
      2.0 = opposite

    For speaker verification, a threshold of ~0.5 is common.
    """
    va = np.array(a, dtype=np.float64)
    vb = np.array(b, dtype=np.float64)
    dot = np.dot(va, vb)
    norm = np.linalg.norm(va) * np.linalg.norm(vb)
    if norm == 0:
        return 1.0
    return float(1.0 - dot / norm)


# ---------------------------------------------------------------------------
# Profile CRUD
# ---------------------------------------------------------------------------

async def create_voice_profile(
    db: AsyncSession,
    user_id: Optional[uuid.UUID],
    embedding: List[float],
    label: str = "My voice",
    *,
    person_id: Optional[uuid.UUID] = None,
) -> VoiceProfile:
    """Encrypt and store a voice embedding, for a user or (``user_id`` None)
    for a person someone named."""
    if (user_id is None) == (person_id is None):
        raise ValueError("A voice profile belongs to a user or to a named person, one of the two")
    ciphertext, nonce, tag = encrypt_embedding(embedding)

    if len(embedding) != EXPECTED_EMBEDDING_DIM:
        raise ValueError(
            f"Embedding has {len(embedding)} dimensions, expected {EXPECTED_EMBEDDING_DIM} "
            f"({EXPECTED_EMBEDDING_MODEL}); is VoxHub running the right VOXHUB_EMBEDDING_MODEL?"
        )
    profile = VoiceProfile(
        user_id=user_id,
        person_id=person_id,
        label=label,
        encrypted_embedding=ciphertext,
        encryption_nonce=nonce,
        encryption_tag=tag,
        embedding_dim=len(embedding),
        embedding_model=EXPECTED_EMBEDDING_MODEL,
    )
    db.add(profile)
    await db.commit()
    await db.refresh(profile)
    return profile


async def get_user_profiles(
    db: AsyncSession, user_id: uuid.UUID
) -> List[VoiceProfile]:
    """Get all voice profiles for a user."""
    result = await db.execute(
        select(VoiceProfile)
        .where(VoiceProfile.user_id == user_id, VoiceProfile.is_active == True)  # noqa: E712
        .order_by(VoiceProfile.created_at.desc())
    )
    return list(result.scalars().all())


async def delete_voice_profile(
    db: AsyncSession, profile_id: uuid.UUID, user_id: uuid.UUID
) -> bool:
    """Delete a voice profile. Returns True if found and deleted."""
    result = await db.execute(
        select(VoiceProfile).where(
            VoiceProfile.id == profile_id,
            VoiceProfile.user_id == user_id,
        )
    )
    profile = result.scalars().first()
    if not profile:
        return False
    await db.delete(profile)
    await db.commit()
    return True


async def delete_all_user_profiles(db: AsyncSession, user_id: uuid.UUID) -> int:
    """Delete ALL voice profiles for a user. Returns count deleted.

    Called when a user is deactivated or requests data deletion (GDPR).
    """
    from sqlalchemy import delete as sa_delete

    result = await db.execute(
        sa_delete(VoiceProfile).where(VoiceProfile.user_id == user_id)
    )
    await db.commit()
    return result.rowcount


# ---------------------------------------------------------------------------
# People without an account
# ---------------------------------------------------------------------------
#
# Someone named in a meeting whose voice the user asked to remember. They
# belong to that user: nobody else sees them, and their voice is only looked
# for in the transcriptions that user owns.

PERSON_NAME_MAX = 120


def clean_person_name(name: str) -> str:
    """The name as it is kept: trimmed, inner spaces collapsed. ValueError
    when nothing is left or it is too long."""
    cleaned = " ".join((name or "").split())
    if not cleaned or len(cleaned) > PERSON_NAME_MAX:
        raise ValueError(f"A name has 1 to {PERSON_NAME_MAX} characters")
    return cleaned


async def _people_of(db: AsyncSession, owner_id: uuid.UUID) -> List[VoicePerson]:
    result = await db.execute(
        select(VoicePerson).where(VoicePerson.owner_id == owner_id).order_by(VoicePerson.name)
    )
    return list(result.scalars().all())


async def get_person(db: AsyncSession, owner_id: uuid.UUID, person_id: uuid.UUID) -> Optional[VoicePerson]:
    result = await db.execute(
        select(VoicePerson).where(VoicePerson.id == person_id, VoicePerson.owner_id == owner_id)
    )
    return result.scalars().first()


async def get_or_create_person(db: AsyncSession, owner_id: uuid.UUID, name: str) -> VoicePerson:
    """The person ``owner_id`` calls ``name`` (whatever the case), created if
    new. Not committed: the caller commits it with the voice profile."""
    cleaned = clean_person_name(name)
    for person in await _people_of(db, owner_id):
        if person.name.casefold() == cleaned.casefold():
            return person
    person = VoicePerson(owner_id=owner_id, name=cleaned)
    db.add(person)
    await db.flush()
    return person


async def list_people(db: AsyncSession, owner_id: uuid.UUID) -> List[Tuple[VoicePerson, int]]:
    """The people ``owner_id`` named, each with its number of voice samples."""
    people = await _people_of(db, owner_id)
    if not people:
        return []
    rows = await db.execute(
        select(VoiceProfile.person_id, func.count(VoiceProfile.id))
        .where(VoiceProfile.person_id.in_([p.id for p in people]), VoiceProfile.is_active == True)  # noqa: E712
        .group_by(VoiceProfile.person_id)
    )
    counts = {person_id: n for person_id, n in rows.all()}
    return [(p, counts.get(p.id, 0)) for p in people]


async def rename_person(
    db: AsyncSession, owner_id: uuid.UUID, person_id: uuid.UUID, name: str
) -> Optional[VoicePerson]:
    """None when the person is not one of ``owner_id``'s; ValueError when the
    name is empty, too long or already taken by another of their people."""
    cleaned = clean_person_name(name)
    person = await get_person(db, owner_id, person_id)
    if person is None:
        return None
    for other in await _people_of(db, owner_id):
        if other.id != person.id and other.name.casefold() == cleaned.casefold():
            raise ValueError(f"You already have a known voice named {other.name}")
    person.name = cleaned
    await db.commit()
    await db.refresh(person)
    return person


async def delete_person(db: AsyncSession, owner_id: uuid.UUID, person_id: uuid.UUID) -> bool:
    """Forget a person and every voice sample kept for them."""
    person = await get_person(db, owner_id, person_id)
    if person is None:
        return False
    await db.execute(sa_delete(VoiceProfile).where(VoiceProfile.person_id == person.id))
    await db.delete(person)
    await db.commit()
    return True


async def load_people_embeddings(
    db: AsyncSession, owner_id: uuid.UUID,
) -> List[Tuple[uuid.UUID, uuid.UUID, str, str, List[float]]]:
    """Decrypted voices of the people ``owner_id`` named, in the shape of
    load_all_active_embeddings: (profile_id, person_id, name, label, embedding)."""
    result = await db.execute(
        select(VoiceProfile, VoicePerson.name)
        .join(VoicePerson, VoiceProfile.person_id == VoicePerson.id)
        .where(VoicePerson.owner_id == owner_id, VoiceProfile.is_active == True)  # noqa: E712
    )
    profiles = []
    for vp, name in result.all():
        if vp.embedding_model != EXPECTED_EMBEDDING_MODEL or vp.embedding_dim != EXPECTED_EMBEDDING_DIM:
            continue
        try:
            embedding = decrypt_embedding(vp.encrypted_embedding, vp.encryption_nonce, vp.encryption_tag)
        except Exception as e:
            logger.error("Failed to decrypt voice profile %s: %s", vp.id, e)
            continue
        profiles.append((vp.id, vp.person_id, name, vp.label, embedding))
    return profiles


async def match_threshold(db: AsyncSession) -> float:
    """Cosine distance under which a voice is taken for a known one: the
    admin setting, else the environment value."""
    from app.services.settings_service import get_effective_setting

    try:
        value = float(await get_effective_setting(db, "speaker_match_threshold"))
    except (TypeError, ValueError):
        return settings.speaker_match_threshold
    return value if 0 < value < 1 else settings.speaker_match_threshold


# ---------------------------------------------------------------------------
# Speaker matching
# ---------------------------------------------------------------------------

async def load_all_active_embeddings(
    db: AsyncSession,
) -> List[Tuple[uuid.UUID, uuid.UUID, str, str, List[float]]]:
    """Load and decrypt all active voice profiles.

    Returns list of (profile_id, user_id, user_display_name, label, embedding).
    """
    result = await db.execute(
        select(VoiceProfile, User.display_name)
        .join(User, VoiceProfile.user_id == User.id)
        .where(
            VoiceProfile.is_active == True,  # noqa: E712
            User.is_active == True,  # noqa: E712
        )
    )
    rows = result.all()

    profiles = []
    stale = 0
    for vp, display_name in rows:
        if vp.embedding_model != EXPECTED_EMBEDDING_MODEL or vp.embedding_dim != EXPECTED_EMBEDDING_DIM:
            stale += 1
            continue
        try:
            embedding = decrypt_embedding(
                vp.encrypted_embedding, vp.encryption_nonce, vp.encryption_tag
            )
            profiles.append((vp.id, vp.user_id, display_name or "Unknown", vp.label, embedding))
        except Exception as e:
            logger.error("Failed to decrypt voice profile %s: %s", vp.id, e)
            continue
    if stale:
        logger.warning(
            "%d voice profile(s) enrolled with another embedding model are ignored; "
            "delete them and re-enrol (current space: %s, %d-d)",
            stale, EXPECTED_EMBEDDING_MODEL, EXPECTED_EMBEDDING_DIM,
        )

    return profiles


async def is_feature_enabled(db: AsyncSession) -> bool:
    """Check if voice fingerprinting is enabled by admin."""
    from app.models.app_settings import AppSetting

    result = await db.execute(
        select(AppSetting).where(AppSetting.key == "voice_fingerprinting_enabled")
    )
    setting = result.scalars().first()
    return setting is not None and setting.value.lower() == "true"


async def match_speakers(
    db: AsyncSession,
    speaker_embeddings: Dict[str, Dict],
    threshold: float = 0.3,
    owner_id: Optional[uuid.UUID] = None,
) -> List[SpeakerMatchResult]:
    """Match speaker embeddings from a transcription against all known profiles.

    Args:
        db: Database session.
        speaker_embeddings: Dict from VoxHub response, e.g.
            {"SPEAKER_00": {"embedding": [...], "embedding_dim": 512, ...}, ...}
        threshold: Cosine distance threshold. Below this = match.
        owner_id: Whose transcription this is: the people that user named
            are looked for too, next to the users of the instance.

    Returns:
        List of SpeakerMatchResult for each input speaker.
    """
    if not speaker_embeddings:
        return []

    # Check if feature is enabled by admin
    if not await is_feature_enabled(db):
        logger.info("Voice fingerprinting disabled by admin, skipping speaker matching")
        return []

    # Load all known profiles (decrypted in memory)
    known_profiles = await load_all_active_embeddings(db)
    people = await load_people_embeddings(db, owner_id) if owner_id else []
    if not known_profiles and not people:
        logger.info("No active voice profiles found for speaker matching")
        return []

    # A person is one more identity in the same one-to-one assignment
    results = assign_speakers_to_profiles(speaker_embeddings, known_profiles + people, threshold)
    person_ids = {person_id for _, person_id, _, _, _ in people}
    for result in results:
        if result.matched_user_id in person_ids:
            result.matched_person_id, result.matched_user_id = result.matched_user_id, None
    return results


def assign_speakers_to_profiles(
    speaker_embeddings: Dict[str, Dict],
    known_profiles: List[Tuple[uuid.UUID, uuid.UUID, str, str, List[float]]],
    threshold: float = 0.3,
) -> List[SpeakerMatchResult]:
    """One-to-one assignment of diarized speakers to enrolled users.

    A user can have several profiles (several samples) but is one physical
    person, so the assignment is done at the *user* level: candidate pairs
    (speaker, user) are scored by the best distance over that user's
    profiles, then consumed greedily by ascending distance. Each speaker and
    each user is used at most once, which prevents two diarized speakers
    from both being labelled "Alice" (the previous per-speaker argmin did
    exactly that when Alice's profile happened to be the closest for both).

    Pure function (no DB) so it can be unit-tested.
    """
    # Best distance per (speaker, user)
    pairs = []  # (distance, speaker_label, user_id, profile_id, display_name)
    best_any: Dict[str, float] = {}
    for speaker_label, speaker_data in speaker_embeddings.items():
        unknown = speaker_data.get("embedding", []) if isinstance(speaker_data, dict) else []
        if not unknown:
            continue
        per_user: Dict[uuid.UUID, Tuple[float, uuid.UUID, str]] = {}
        for profile_id, user_id, display_name, _label, known in known_profiles:
            if len(known) != len(unknown):
                continue  # different embedding space, never comparable
            dist = cosine_distance(unknown, known)
            if user_id not in per_user or dist < per_user[user_id][0]:
                per_user[user_id] = (dist, profile_id, display_name)
        for user_id, (dist, profile_id, display_name) in per_user.items():
            pairs.append((dist, speaker_label, user_id, profile_id, display_name))
            if dist < best_any.get(speaker_label, float("inf")):
                best_any[speaker_label] = dist

    pairs.sort(key=lambda p: p[0])
    taken_speakers: set = set()
    taken_users: set = set()
    matched: Dict[str, SpeakerMatchResult] = {}
    for dist, speaker_label, user_id, profile_id, display_name in pairs:
        if dist >= threshold:
            break  # sorted ascending: nothing after this can match
        if speaker_label in taken_speakers or user_id in taken_users:
            continue
        taken_speakers.add(speaker_label)
        taken_users.add(user_id)
        matched[speaker_label] = SpeakerMatchResult(
            speaker_label=speaker_label,
            matched_user_id=user_id,
            matched_display_name=display_name,
            matched_profile_id=profile_id,
            confidence=round(1.0 - dist, 4),
            distance=round(dist, 4),
        )
        logger.info("Speaker %s matched to %s (distance=%.4f)", speaker_label, display_name, dist)

    results: List[SpeakerMatchResult] = []
    for speaker_label in speaker_embeddings:
        if speaker_label in matched:
            results.append(matched[speaker_label])
        else:
            best = best_any.get(speaker_label)
            results.append(
                SpeakerMatchResult(
                    speaker_label=speaker_label,
                    distance=round(best, 4) if best is not None else None,
                )
            )
    return results




async def identify_speakers(
    db: AsyncSession,
    speaker_embeddings: Dict[str, Dict],
    speakers: Dict[str, str],
    embedding_model: Optional[Dict] = None,
    threshold: Optional[float] = None,
    owner_id: Optional[uuid.UUID] = None,
) -> Tuple[Dict[str, str], Dict[str, Dict]]:
    """Run voice-fingerprint identification for a finished transcription.

    Returns ``(speakers, speaker_matches)``:
      * ``speakers`` — the display-name dict with matched labels renamed to
        the user's display name (same behaviour as before);
      * ``speaker_matches`` — per-label metadata the UI shows as
        "auto-identified" badges the user can confirm or reject:
        ``{"SPEAKER_00": {"profile_id", "user_id" or "person_id", "display_name",
        "distance", "confidence", "status": "auto"}, "SPEAKER_01":
        {"status": "unmatched", "distance": 0.71}}``.

    If VoxHub reports an embedding model/dimension different from the one
    the profiles were enrolled with, matching is skipped entirely (the
    vectors live in a different space; comparing them would give confident
    nonsense) and a warning is logged.
    """
    if threshold is None:
        threshold = await match_threshold(db)

    if embedding_model:
        model_id = embedding_model.get("id")
        dim = embedding_model.get("dim")
        if (model_id and model_id != EXPECTED_EMBEDDING_MODEL) or (dim and dim != EXPECTED_EMBEDDING_DIM):
            logger.warning(
                "VoxHub embeddings come from %s (dim=%s) but profiles were enrolled with %s "
                "(dim=%d); skipping speaker identification. Re-enrol profiles to switch model.",
                model_id, dim, EXPECTED_EMBEDDING_MODEL, EXPECTED_EMBEDDING_DIM,
            )
            return dict(speakers), {}

    matches = await match_speakers(db, speaker_embeddings, threshold=threshold, owner_id=owner_id)
    if not matches:
        return dict(speakers), {}

    updated = apply_speaker_matches(speakers, matches)
    info: Dict[str, Dict] = {}
    for m in matches:
        if m.matched_user_id or m.matched_person_id:
            who = {"user_id": str(m.matched_user_id)} if m.matched_user_id else {"person_id": str(m.matched_person_id)}
            info[m.speaker_label] = {
                "profile_id": str(m.matched_profile_id),
                **who,
                "display_name": m.matched_display_name,
                "distance": m.distance,
                "confidence": m.confidence,
                "status": "auto",
            }
        else:
            info[m.speaker_label] = {"status": "unmatched", "distance": m.distance}
    return updated, info


def attribute_local_voice(
    speakers: Dict[str, str],
    matches: Optional[Dict[str, Dict]],
    tracks: Dict[str, str],
    owner_id: uuid.UUID,
    owner_name: Optional[str],
) -> Tuple[Dict[str, str], Dict[str, Dict]]:
    """Name the only voice of the microphone after the person who recorded.

    The desktop app keeps the microphone apart from the other end of the call
    (``tracks``: label -> "mic" | "others"). One voice at the microphone is
    its owner, no enrolment needed. Several are people around the same
    microphone: which one is the owner is for the voice profiles to say, and
    nothing is decided here. Neither is it when the voices already said
    something: the speaker was recognised as someone, or the owner was
    recognised in another speaker.

    Pure function (no DB). The verdict is an ordinary "auto" one, that the
    user confirms (which can enrol the voice) or rejects.
    """
    speakers, matches = dict(speakers), dict(matches or {})
    local = [label for label in speakers if tracks.get(label) == "mic"]
    if len(local) != 1 or not owner_name:
        return speakers, matches
    label = local[0]
    known = {m.get("user_id") for m in matches.values() if m.get("status") == "auto"}
    if matches.get(label, {}).get("status") == "auto" or str(owner_id) in known:
        return speakers, matches
    speakers[label] = owner_name
    matches[label] = {
        "user_id": str(owner_id),
        "display_name": owner_name,
        "status": "auto",
        "source": "microphone",
    }
    return speakers, matches


async def extract_speaker_sample(
    audio_path: str,
    segments: List[Dict],
    speaker_label: str,
    out_path: str,
    max_seconds: float = 60.0,
) -> float:
    """Cut a speaker's own speech out of a recording into a mono 16 kHz WAV.

    Takes the longest segments of ``speaker_label`` up to ``max_seconds`` and
    concatenates them with ffmpeg's ``aselect`` filter. Returns the number of
    seconds kept. Used to enrol a voice profile from a transcription the
    user just confirmed, without asking them to record a separate sample.
    """
    import asyncio

    spans = sorted(
        (
            (float(s["start"]), float(s["end"]))
            for s in segments
            if s.get("speaker") == speaker_label and s.get("end") is not None and s.get("start") is not None
            and float(s["end"]) - float(s["start"]) >= 1.0
        ),
        key=lambda p: p[1] - p[0],
        reverse=True,
    )
    kept: List[Tuple[float, float]] = []
    total = 0.0
    for a, b in spans:
        if total >= max_seconds:
            break
        kept.append((a, b))
        total += b - a
    if not kept:
        raise ValueError(f"No usable speech (>= 1 s) for {speaker_label}")
    kept.sort()
    expr = "+".join(f"between(t,{a:.3f},{b:.3f})" for a, b in kept)
    cmd = [
        "ffmpeg", "-y", "-hide_banner", "-loglevel", "error",
        "-i", audio_path,
        "-af", f"aselect='{expr}',asetpts=N/SR/TB",
        "-ac", "1", "-ar", "16000", "-vn", out_path,
    ]
    proc = await asyncio.create_subprocess_exec(
        *cmd, stdout=asyncio.subprocess.DEVNULL, stderr=asyncio.subprocess.PIPE
    )
    _, err = await proc.communicate()
    if proc.returncode != 0:
        raise RuntimeError(f"ffmpeg failed (rc={proc.returncode}): {err.decode(errors='replace')[:300]}")
    return total


def apply_speaker_matches(
    speakers: Dict[str, str],
    matches: List[SpeakerMatchResult],
) -> Dict[str, str]:
    """Apply speaker match results to the transcription's speakers dict.

    For each matched speaker, replaces the generic label with the user's
    display name. Unmatched speakers keep their original label.

    Args:
        speakers: Current speakers dict, e.g. {"SPEAKER_00": "SPEAKER_00"}
        matches: Results from match_speakers().

    Returns:
        Updated speakers dict.
    """
    updated = dict(speakers)
    for match in matches:
        if match.matched_display_name:
            updated[match.speaker_label] = match.matched_display_name
    return updated


# ---------------------------------------------------------------------------
# Per-transcription embedding retention (admin-gated)
# ---------------------------------------------------------------------------

async def is_retention_enabled(db: AsyncSession) -> bool:
    """Admin flag: keep speaker embeddings with their transcription."""
    from app.models.app_settings import AppSetting

    result = await db.execute(
        select(AppSetting).where(AppSetting.key == "speaker_embedding_retention_enabled")
    )
    setting = result.scalars().first()
    return setting is not None and setting.value.lower() == "true"


async def store_transcription_embeddings(
    db: AsyncSession,
    transcription_id: uuid.UUID,
    speaker_embeddings: Dict[str, Dict],
    embedding_model: Optional[Dict] = None,
) -> int:
    """Encrypt and keep VoxHub's per-speaker embeddings for a transcription.

    Only called when the admin retention flag is on. Idempotent per
    (transcription, label). Returns the number of rows written.
    """
    model_id = (embedding_model or {}).get("id") or EXPECTED_EMBEDDING_MODEL
    written = 0
    for label, data in (speaker_embeddings or {}).items():
        vec = data.get("embedding") if isinstance(data, dict) else None
        if not vec:
            continue
        ciphertext, nonce, tag = encrypt_embedding(vec)
        existing = await db.execute(
            select(TranscriptionSpeakerEmbedding).where(
                TranscriptionSpeakerEmbedding.transcription_id == transcription_id,
                TranscriptionSpeakerEmbedding.speaker_label == label,
            )
        )
        row = existing.scalars().first()
        if row is None:
            row = TranscriptionSpeakerEmbedding(transcription_id=transcription_id, speaker_label=label)
            db.add(row)
        row.encrypted_embedding = ciphertext
        row.encryption_nonce = nonce
        row.encryption_tag = tag
        row.embedding_dim = len(vec)
        row.embedding_model = model_id
        row.speech_duration = data.get("speech_duration") if isinstance(data, dict) else None
        written += 1
    await db.commit()
    return written


async def list_stored_embedding_labels(db: AsyncSession, transcription_id: uuid.UUID) -> List[str]:
    result = await db.execute(
        select(TranscriptionSpeakerEmbedding.speaker_label).where(
            TranscriptionSpeakerEmbedding.transcription_id == transcription_id
        )
    )
    return [r[0] for r in result.all()]


async def load_stored_embedding(
    db: AsyncSession, transcription_id: uuid.UUID, speaker_label: str
) -> Optional[List[float]]:
    result = await db.execute(
        select(TranscriptionSpeakerEmbedding).where(
            TranscriptionSpeakerEmbedding.transcription_id == transcription_id,
            TranscriptionSpeakerEmbedding.speaker_label == speaker_label,
        )
    )
    row = result.scalars().first()
    if row is None:
        return None
    if row.embedding_model != EXPECTED_EMBEDDING_MODEL or row.embedding_dim != EXPECTED_EMBEDDING_DIM:
        logger.warning(
            "Stored embedding for %s/%s is from %s (dim=%d); profiles use %s. Ignoring.",
            transcription_id, speaker_label, row.embedding_model, row.embedding_dim, EXPECTED_EMBEDDING_MODEL,
        )
        return None
    return decrypt_embedding(row.encrypted_embedding, row.encryption_nonce, row.encryption_tag)


async def count_stored_embeddings(db: AsyncSession) -> int:
    from sqlalchemy import func
    result = await db.execute(select(func.count(TranscriptionSpeakerEmbedding.id)))
    return int(result.scalar() or 0)


async def purge_stored_embeddings(db: AsyncSession) -> int:
    """Delete every retained per-transcription embedding (admin, GDPR)."""
    from sqlalchemy import delete as sa_delete
    result = await db.execute(sa_delete(TranscriptionSpeakerEmbedding))
    await db.commit()
    return result.rowcount


async def obtain_speaker_embedding(
    db: AsyncSession,
    transcription,
    speaker_label: str,
    audio_path: str,
) -> Tuple[List[float], str]:
    """Get a voice embedding for one speaker of a transcription.

    Order of preference:
      1. the retained embedding (no audio needed, exact same vector VoxHub
         matched with);
      2. the audio, if still on disk: cut the speaker's own segments and ask
         VoxHub for an embedding.

    Returns ``(embedding, source)`` with source ``"stored"`` or ``"audio"``.
    Raises ``LookupError`` when neither is available.
    """
    import os
    import tempfile

    stored = await load_stored_embedding(db, transcription.id, speaker_label)
    if stored:
        return stored, "stored"

    if not transcription.audio_available or not os.path.exists(audio_path):
        raise LookupError(
            "No retained embedding and the audio is no longer available. "
            "Enable 'speaker embedding retention' in admin settings to allow this later."
        )
    fd, sample_path = tempfile.mkstemp(suffix=".wav", prefix="voice_sample_")
    os.close(fd)
    try:
        await extract_speaker_sample(audio_path, transcription.segments or [], speaker_label, sample_path)
        embedding = await extract_embedding_via_voxhub(sample_path, db=db)
        return embedding, "audio"
    finally:
        try:
            os.remove(sample_path)
        except OSError:
            pass
