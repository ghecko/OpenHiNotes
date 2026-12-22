"""Recordings of the desktop app (microphone and other end on two channels)
and transcripts with holes. No DB needed."""
import os
import sys
import uuid

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from app.services.speaker_identification import attribute_local_voice  # noqa: E402
from app.services.transcription import TranscriptionService  # noqa: E402

ME, BOB = uuid.uuid4(), uuid.uuid4()
CFG = {"api_url": "http://voxhub", "model": "cohere:transcribe-2.0-vllm"}


def _labels(*labels):
    return {label: label for label in labels}


def _auto(user, name):
    return {"user_id": str(user), "display_name": name, "status": "auto", "distance": 0.2}


def _name(speakers, matches, tracks):
    return attribute_local_voice(speakers, matches, tracks, ME, "Me")


def test_the_only_voice_at_the_microphone_is_the_owner():
    speakers, matches = _name(_labels("S0", "S1"), None, {"S0": "others", "S1": "mic"})
    assert speakers == {"S0": "S0", "S1": "Me"}
    # What the confirm / reject route needs, without a voice profile behind it
    assert matches["S1"] == {
        "user_id": str(ME), "display_name": "Me", "status": "auto", "source": "microphone"}


def test_an_unknown_voice_is_named_too():
    _, matches = _name(_labels("S0"), {"S0": {"status": "unmatched", "distance": 0.5}}, {"S0": "mic"})
    assert matches["S0"]["status"] == "auto"


def test_two_people_at_the_microphone_are_left_to_their_voices():
    tracks = {"S0": "mic", "S1": "mic", "S2": "others"}
    speakers = _labels("S0", "S1", "S2")
    assert _name(speakers, None, tracks) == (speakers, {})
    known = {"S1": _auto(ME, "Me")}
    assert _name({**speakers, "S1": "Me"}, known, tracks) == ({**speakers, "S1": "Me"}, known)


def test_a_voice_that_was_recognised_wins():
    # A colleague at my computer
    matches = {"S0": _auto(BOB, "Bob")}
    assert _name({"S0": "Bob"}, matches, {"S0": "mic"}) == ({"S0": "Bob"}, matches)
    # I dialled in from my phone, someone else is at my computer
    matches = {"S1": _auto(ME, "Me")}
    out = _name({"S0": "S0", "S1": "Me"}, matches, {"S0": "mic", "S1": "others"})
    assert out == ({"S0": "S0", "S1": "Me"}, matches)


def test_a_speaker_without_a_word_does_not_count():
    # VoxHub knows two local voices, one of them ended up with no segment
    speakers, _ = _name(_labels("S0"), None, {"S0": "mic", "S1": "mic"})
    assert speakers == {"S0": "Me"}


def test_the_tracks_are_announced_only_with_diarization():
    build = TranscriptionService._build_request_data
    assert build(CFG, "fr", True, None, tracks="mic_others")["tracks"] == "mic_others"
    assert "tracks" not in build(CFG, "fr", False, None, tracks="mic_others")
    assert "tracks" not in build(CFG, "fr", True, None)


def test_holes_and_tracks_are_read_from_the_answer():
    hole = {"start": 60.2, "end": 118.2, "reason": "error"}
    parsed = TranscriptionService.parse_voxhub_response(
        {"text": "a", "segments": [], "untranscribed": [hole], "speaker_tracks": {"S0": "mic"}})
    assert parsed["untranscribed"] == [hole] and parsed["speaker_tracks"] == {"S0": "mic"}
    # An older VoxHub, or a complete transcript
    parsed = TranscriptionService.parse_voxhub_response({"text": "a", "segments": []})
    assert parsed["untranscribed"] is None and parsed["speaker_tracks"] == {}


# ── the whole way through the queue ──

def _through_the_queue(tmp_path, monkeypatch, source_kind, answer):
    """Queue one recording, let the worker process it, return (row, form fields)."""
    import asyncio

    import pytest

    pytest.importorskip("aiosqlite")
    from sqlalchemy.ext.asyncio import async_sessionmaker, create_async_engine
    from sqlalchemy.pool import NullPool

    import app.models  # noqa: F401
    from app.database import Base
    from app.models.transcription import Transcription, TranscriptionStatus
    from app.models.user import User
    from app.services import queue as queue_module

    engine = create_async_engine(f"sqlite+aiosqlite:///{tmp_path}/t.db", poolclass=NullPool)
    maker = async_sessionmaker(engine, expire_on_commit=False)
    monkeypatch.setattr(queue_module, "AsyncSessionLocal", maker)
    sent = {}

    async def voxhub(file_path, **kwargs):
        sent.update(kwargs)
        return answer

    monkeypatch.setattr(TranscriptionService, "transcribe_with_voxhub", staticmethod(voxhub))

    async def go():
        async with engine.begin() as conn:
            await conn.run_sync(Base.metadata.create_all)
        async with maker() as db:
            user = User(email="me@example.com", hashed_password="x", display_name="Me")
            db.add(user)
            await db.commit()
            row = Transcription(
                user_id=user.id, filename="m.flac", original_filename="m.flac", source_kind=source_kind,
                status=TranscriptionStatus.queued, queue_position=1, keep_audio=True,
            )
            db.add(row)
            await db.commit()
        await queue_module.TranscriptionQueue()._process_next()
        async with maker() as db:
            return await db.get(Transcription, row.id)

    return asyncio.run(go()), sent


ANSWER = {
    "text": "bonjour salut", "duration": 120.0, "language": "fr",
    "segments": [
        {"start": 0, "end": 1, "text": "bonjour", "speaker": "SPEAKER_00"},
        {"start": 1, "end": 2, "text": "salut", "speaker": "SPEAKER_01"},
    ],
    "speaker_tracks": {"SPEAKER_00": "mic", "SPEAKER_01": "others"},
    "untranscribed": [{"start": 60.2, "end": 118.2, "reason": "no_text"}],
}


def test_a_meeting_of_the_desktop_app(tmp_path, monkeypatch):
    row, sent = _through_the_queue(tmp_path, monkeypatch, "desktop", ANSWER)
    assert row.status.value == "completed", row.error_message
    assert sent["tracks"] == "mic_others"
    assert row.speakers == {"SPEAKER_00": "Me", "SPEAKER_01": "SPEAKER_01"}
    assert row.speaker_matches["SPEAKER_00"]["source"] == "microphone"
    assert row.untranscribed == ANSWER["untranscribed"]


def test_a_recording_from_elsewhere_is_unchanged(tmp_path, monkeypatch):
    plain = {k: v for k, v in ANSWER.items() if k not in ("speaker_tracks", "untranscribed")}
    row, sent = _through_the_queue(tmp_path, monkeypatch, "device", plain)
    assert row.status.value == "completed", row.error_message
    assert sent["tracks"] is None
    assert row.speakers == {"SPEAKER_00": "SPEAKER_00", "SPEAKER_01": "SPEAKER_01"}
    assert row.speaker_matches is None and row.untranscribed is None
