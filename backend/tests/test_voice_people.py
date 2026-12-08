"""Voices of people without an account.

Scenario: Alice names a speaker of one of her meetings "Arnaud" and asks to
remember the voice. In her next meeting that voice is called Arnaud by
itself. Bob, another user of the instance, gets nothing from it.
"""
import asyncio
import os
import sys
import uuid

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import numpy as np  # noqa: E402
import pytest  # noqa: E402

pytest.importorskip("aiosqlite")

from fastapi import FastAPI, HTTPException  # noqa: E402
from fastapi.testclient import TestClient  # noqa: E402
from sqlalchemy import event, func, select  # noqa: E402
from sqlalchemy.ext.asyncio import create_async_engine, async_sessionmaker  # noqa: E402
from sqlalchemy.pool import NullPool  # noqa: E402

from app.database import Base, get_db  # noqa: E402
import app.models  # noqa: E402,F401
from app.dependencies import get_current_user, require_admin  # noqa: E402
from app.models.app_settings import AppSetting  # noqa: E402
from app.models.resource_share import ResourceShare, ResourceType, GranteeType, PermissionLevel  # noqa: E402
from app.models.transcription import Transcription  # noqa: E402
from app.models.user import User  # noqa: E402
from app.models.voice_profile import VoiceProfile  # noqa: E402
from app.routers import app_settings as settings_router  # noqa: E402
from app.routers import transcriptions as transcriptions_router, voice_profiles as voice_profiles_router  # noqa: E402
from app.routers.app_settings import _validate_setting  # noqa: E402
from app.services import speaker_identification as si  # noqa: E402

DIM = si.EXPECTED_EMBEDDING_DIM


def _voice(seed):
    v = np.random.default_rng(seed).normal(size=DIM)
    return (v / np.linalg.norm(v)).tolist()


def _again(voice, seed, eps=0.02):
    """The same voice on another day: close, not identical."""
    v = np.array(voice) + eps * np.random.default_rng(seed).normal(size=DIM)
    return (v / np.linalg.norm(v)).tolist()


ARNAUD, NOOR, STRANGER, ALICE_VOICE = _voice(1), _voice(2), _voice(3), _voice(4)


@pytest.fixture
def env(tmp_path):
    engine = create_async_engine(f"sqlite+aiosqlite:///{tmp_path}/t.db", poolclass=NullPool)

    @event.listens_for(engine.sync_engine, "connect")
    def _fk_on(dbapi_conn, _):
        dbapi_conn.execute("PRAGMA foreign_keys=ON")

    maker = async_sessionmaker(engine, expire_on_commit=False)

    def run(work):
        async def go():
            async with maker() as db:
                return await work(db)
        return asyncio.run(go())

    async def setup(db):
        users = {n: User(email=f"{n}@example.com", hashed_password="x", display_name=n) for n in ("alice", "bob")}
        db.add_all(users.values())
        db.add(AppSetting(key="voice_fingerprinting_enabled", value="true"))
        await db.commit()
        return users

    async def create(conn_engine):
        async with conn_engine.begin() as conn:
            await conn.run_sync(Base.metadata.create_all)
    asyncio.run(create(engine))
    users = run(setup)

    app = FastAPI()
    app.include_router(transcriptions_router.router, prefix="/api")
    app.include_router(voice_profiles_router.router, prefix="/api")
    app.include_router(settings_router.router, prefix="/api")

    async def db_dep():
        async with maker() as db:
            yield db
    who = {"user": users["alice"]}
    app.dependency_overrides[get_db] = db_dep
    app.dependency_overrides[get_current_user] = lambda: who["user"]
    app.dependency_overrides[require_admin] = lambda: who["user"]
    client = TestClient(app)

    def as_user(name):
        who["user"] = users[name]
        return client

    def meeting(owner, voices):
        """A finished transcription of ``owner`` whose speakers' voices were kept."""
        async def work(db):
            t = Transcription(
                user_id=users[owner].id, filename=f"{uuid.uuid4()}.mp3", original_filename="meeting.mp3",
                segments=[{"start": i * 5.0, "end": i * 5.0 + 4, "text": "Hello.", "speaker": label}
                          for i, label in enumerate(voices)],
                speakers={label: label for label in voices},
            )
            db.add(t)
            await db.commit()
            await si.store_transcription_embeddings(db, t.id, {k: {"embedding": v} for k, v in voices.items()})
            await db.commit()
            return str(t.id)
        return run(work)

    def identify(owner, voices):
        """What a new transcription of ``owner`` with these voices is given."""
        async def work(db):
            return await si.identify_speakers(
                db, {k: {"embedding": v} for k, v in voices.items()}, {k: k for k in voices},
                owner_id=users[owner].id,
            )
        return run(work)

    def row(tid):
        async def work(db):
            return (await db.execute(select(Transcription).where(Transcription.id == uuid.UUID(tid)))).scalars().one()
        return run(work)

    def remember(who_, tid, label, name, **more):
        return as_user(who_).post(f"/api/transcriptions/{tid}/speakers/{label}/enroll", json={"person_name": name, **more})

    def people(who_):
        r = as_user(who_).get("/api/voice-profiles/people")
        assert r.status_code == 200, r.text
        return r.json()

    class Env:
        pass
    e = Env()
    e.users, e.run, e.as_user, e.meeting, e.identify, e.row, e.remember, e.people = (
        users, run, as_user, meeting, identify, row, remember, people)
    yield e
    asyncio.run(engine.dispose())


def test_a_named_voice_is_recognised_in_the_next_meeting_of_the_one_who_named_it(env):
    tid = env.meeting("alice", {"SPEAKER_00": ARNAUD, "SPEAKER_01": STRANGER})
    r = env.remember("alice", tid, "SPEAKER_00", "  Arnaud   Lagger ")
    assert r.status_code == 200, r.text
    saved = r.json()
    assert saved["person_name"] == "Arnaud Lagger" and saved["person_id"] and saved["user_id"] is None
    assert saved["source"] == "stored"

    t = env.row(tid)
    assert t.speakers == {"SPEAKER_00": "Arnaud Lagger", "SPEAKER_01": "SPEAKER_01"}
    match = t.speaker_matches["SPEAKER_00"]
    assert match["person_id"] == saved["person_id"] and match["status"] == "confirmed" and "user_id" not in match

    # Her next meeting: the voice comes back with its name, the stranger stays a stranger
    speakers, matches = env.identify("alice", {"SPEAKER_00": STRANGER, "SPEAKER_01": _again(ARNAUD, 10)})
    assert speakers == {"SPEAKER_00": "SPEAKER_00", "SPEAKER_01": "Arnaud Lagger"}
    assert matches["SPEAKER_01"]["person_id"] == saved["person_id"] and matches["SPEAKER_01"]["status"] == "auto"
    assert "user_id" not in matches["SPEAKER_01"] and matches["SPEAKER_00"]["status"] == "unmatched"

    # Nobody else: not in Bob's meetings, not in his list
    speakers, matches = env.identify("bob", {"SPEAKER_00": _again(ARNAUD, 11)})
    assert speakers == {"SPEAKER_00": "SPEAKER_00"} and matches == {}
    assert env.people("bob") == []
    assert [(p["name"], p["samples"]) for p in env.people("alice")] == [("Arnaud Lagger", 1)]
    # And it is not one of Alice's own voice profiles
    assert env.as_user("alice").get("/api/voice-profiles").json()["total"] == 0


def test_the_same_name_again_adds_a_sample_to_the_same_person(env):
    first = env.remember("alice", env.meeting("alice", {"SPEAKER_00": ARNAUD}), "SPEAKER_00", "Élodie Martin").json()
    again = env.remember("alice", env.meeting("alice", {"SPEAKER_02": _again(ARNAUD, 12)}), "SPEAKER_02", "élodie MARTIN").json()
    assert again["person_id"] == first["person_id"] and again["person_name"] == "Élodie Martin"
    assert [(p["name"], p["samples"]) for p in env.people("alice")] == [("Élodie Martin", 2)]
    # The same name at Bob's is another person
    other = env.remember("bob", env.meeting("bob", {"SPEAKER_00": NOOR}), "SPEAKER_00", "Élodie Martin").json()
    assert other["person_id"] != first["person_id"]


def test_a_user_and_a_named_person_each_get_their_own_speaker(env):
    env.run(lambda db: si.create_voice_profile(db, env.users["alice"].id, ALICE_VOICE, "My voice"))
    person = env.remember("alice", env.meeting("alice", {"SPEAKER_00": ARNAUD}), "SPEAKER_00", "Arnaud").json()
    speakers, matches = env.identify("alice", {
        "SPEAKER_00": _again(ALICE_VOICE, 13), "SPEAKER_01": _again(ARNAUD, 14), "SPEAKER_02": _again(ARNAUD, 15, eps=0.03),
    })
    assert speakers["SPEAKER_00"] == "alice" and matches["SPEAKER_00"]["user_id"] == str(env.users["alice"].id)
    # One person, one speaker: the closer of the two Arnaud-like voices
    named = [k for k, m in matches.items() if m.get("person_id") == person["person_id"]]
    assert named == ["SPEAKER_01"] and speakers["SPEAKER_02"] == "SPEAKER_02"


def test_confirming_a_recognised_voice_can_keep_one_more_sample(env):
    person = env.remember("alice", env.meeting("alice", {"SPEAKER_00": ARNAUD}), "SPEAKER_00", "Arnaud").json()
    voices = {"SPEAKER_00": _again(ARNAUD, 16)}
    tid = env.meeting("alice", voices)
    speakers, matches = env.identify("alice", voices)

    async def store(db):
        t = (await db.execute(select(Transcription).where(Transcription.id == uuid.UUID(tid)))).scalars().one()
        t.speakers, t.speaker_matches = speakers, matches
        await db.commit()
    env.run(store)

    r = env.as_user("alice").post(f"/api/transcriptions/{tid}/speakers/SPEAKER_00/match", json={"action": "confirm", "enroll": True})
    assert r.status_code == 200, r.text
    assert env.row(tid).speaker_matches["SPEAKER_00"]["status"] == "confirmed"
    assert [(p["name"], p["samples"]) for p in env.people("alice")] == [("Arnaud", 2)]

    # Rejected: the generic label is back, and the person keeps their samples
    r = env.as_user("alice").post(f"/api/transcriptions/{tid}/speakers/SPEAKER_00/match", json={"action": "reject"})
    assert r.status_code == 200, r.text
    t = env.row(tid)
    assert t.speakers == {"SPEAKER_00": "SPEAKER_00"} and t.speaker_matches["SPEAKER_00"]["status"] == "rejected"
    assert env.people("alice")[0]["samples"] == 2 and env.people("alice")[0]["id"] == person["person_id"]


def test_a_known_voice_is_renamed_and_forgotten_only_by_the_one_who_named_it(env):
    arnaud = env.remember("alice", env.meeting("alice", {"SPEAKER_00": ARNAUD}), "SPEAKER_00", "Arnaud").json()["person_id"]
    env.remember("alice", env.meeting("alice", {"SPEAKER_00": NOOR}), "SPEAKER_00", "Noor")

    bob, alice = env.as_user("bob"), None
    assert bob.patch(f"/api/voice-profiles/people/{arnaud}", json={"name": "Mine"}).status_code == 404
    assert bob.delete(f"/api/voice-profiles/people/{arnaud}").status_code == 404

    alice = env.as_user("alice")
    r = alice.patch(f"/api/voice-profiles/people/{arnaud}", json={"name": " Arnaud  L. "})
    assert r.status_code == 200 and r.json()["name"] == "Arnaud L." and r.json()["samples"] == 1
    assert alice.patch(f"/api/voice-profiles/people/{arnaud}", json={"name": "noor"}).status_code == 400
    assert alice.patch(f"/api/voice-profiles/people/{arnaud}", json={"name": "   "}).status_code == 400
    # The new name is the one given next time
    assert env.identify("alice", {"SPEAKER_00": _again(ARNAUD, 17)})[0] == {"SPEAKER_00": "Arnaud L."}

    assert alice.delete(f"/api/voice-profiles/people/{arnaud}").status_code == 204
    assert [p["name"] for p in env.people("alice")] == ["Noor"]
    left = env.run(lambda db: db.execute(select(func.count(VoiceProfile.id)).where(VoiceProfile.person_id == uuid.UUID(arnaud))))
    assert left.scalar() == 0
    speakers, matches = env.identify("alice", {"SPEAKER_00": _again(ARNAUD, 18)})
    assert speakers == {"SPEAKER_00": "SPEAKER_00"} and matches["SPEAKER_00"]["status"] == "unmatched"


def test_what_is_refused(env):
    tid = env.meeting("alice", {"SPEAKER_00": ARNAUD})
    assert env.remember("alice", tid, "SPEAKER_00", "   ").status_code == 400
    assert env.remember("alice", tid, "SPEAKER_00", "x" * 121).status_code == 422
    assert env.remember("alice", tid, "SPEAKER_00", "Arnaud", user_id=str(env.users["bob"].id)).status_code == 400
    assert env.remember("alice", tid, "SPEAKER_09", "Arnaud").status_code == 404
    # Bob cannot read Alice's meeting
    assert env.remember("bob", tid, "SPEAKER_00", "Arnaud").status_code == 403
    assert env.people("alice") == [] and env.people("bob") == []
    # A voice belongs to a user or to a person, never to both or neither
    with pytest.raises(ValueError):
        env.run(lambda db: si.create_voice_profile(db, None, ARNAUD, "x"))


def test_someone_who_can_only_read_a_meeting_keeps_the_voice_but_does_not_rename_the_speaker(env):
    tid = env.meeting("alice", {"SPEAKER_00": ARNAUD})

    async def share(db):
        db.add(ResourceShare(resource_type=ResourceType.transcription, resource_id=uuid.UUID(tid),
                             grantee_type=GranteeType.user, grantee_id=env.users["bob"].id,
                             permission=PermissionLevel.read, granted_by=env.users["alice"].id))
        await db.commit()
    env.run(share)

    assert env.remember("bob", tid, "SPEAKER_00", "Arnaud").status_code == 200
    assert [(p["name"], p["samples"]) for p in env.people("bob")] == [("Arnaud", 1)]
    t = env.row(tid)
    assert t.speakers == {"SPEAKER_00": "SPEAKER_00"} and not t.speaker_matches
    assert env.people("alice") == []


def test_the_admin_sets_how_close_a_voice_must_be(env):
    env.remember("alice", env.meeting("alice", {"SPEAKER_00": ARNAUD}), "SPEAKER_00", "Arnaud")
    far = _again(ARNAUD, 19, eps=0.045)                    # the same person on a bad day
    distance = si.cosine_distance(ARNAUD, far)
    assert 0.15 < distance < 0.3
    assert env.identify("alice", {"SPEAKER_00": far})[0] == {"SPEAKER_00": "Arnaud"}

    async def setting(db):
        db.add(AppSetting(key="speaker_match_threshold", value="0.1"))
        await db.commit()
    env.run(setting)
    speakers, matches = env.identify("alice", {"SPEAKER_00": far})
    assert speakers == {"SPEAKER_00": "SPEAKER_00"} and matches["SPEAKER_00"]["status"] == "unmatched"

    # The admin page reads it with every other setting: text, also when it
    # only comes from the environment (a number there)
    async def unset(db):
        await db.execute(AppSetting.__table__.delete().where(AppSetting.key == "speaker_match_threshold"))
        await db.commit()
    env.run(unset)
    r = env.as_user("alice").get("/api/settings")
    assert r.status_code == 200, r.text
    listed = r.json()["settings"] if isinstance(r.json(), dict) else r.json()
    assert next(s["value"] for s in listed if s["key"] == "speaker_match_threshold") == "0.3"
    r = env.as_user("alice").put("/api/settings/speaker_match_threshold", json={"value": "0.35"})
    assert r.status_code == 200, r.text
    assert env.as_user("alice").put("/api/settings/speaker_match_threshold", json={"value": "3"}).status_code == 400
    assert env.run(si.match_threshold) == 0.35

    _validate_setting("speaker_match_threshold", "0.35")
    for bad in ("2", "0", "close"):
        with pytest.raises(HTTPException):
            _validate_setting("speaker_match_threshold", bad)
