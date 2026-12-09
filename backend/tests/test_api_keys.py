"""API keys: what a key can reach, and what it cannot.

Alice creates a key for her desktop dictation app. The key transcribes
(one-shot) as Alice and is refused by every other route, including the ones
that manage keys, so a leaked key cannot read her transcriptions, mint more
keys or touch admin settings.
"""
import asyncio
import hashlib
import os
import sys
import uuid

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import pytest  # noqa: E402

pytest.importorskip("aiosqlite")

from datetime import datetime, timedelta  # noqa: E402

from fastapi import FastAPI  # noqa: E402
from fastapi.routing import APIRoute  # noqa: E402
from fastapi.testclient import TestClient  # noqa: E402
from sqlalchemy import select, update  # noqa: E402
from sqlalchemy.ext.asyncio import create_async_engine, async_sessionmaker  # noqa: E402
from sqlalchemy.pool import NullPool  # noqa: E402

from app.database import Base, get_db  # noqa: E402
import app.models  # noqa: E402,F401
from app import dependencies  # noqa: E402
from app.models.api_key import ApiKey  # noqa: E402
from app.models.user import User, UserRole  # noqa: E402
from app.routers import (  # noqa: E402
    api_keys as api_keys_router,
    app_settings as settings_router,
    devices as devices_router,
    transcriptions as transcriptions_router,
)
from app.services import api_keys as api_keys_service  # noqa: E402
from app.services.auth import AuthService  # noqa: E402
from app.services.transcription import TranscriptionService  # noqa: E402

REFUSED = "API keys are not accepted on this endpoint"


@pytest.fixture
def env(tmp_path, monkeypatch):
    engine = create_async_engine(f"sqlite+aiosqlite:///{tmp_path}/t.db", poolclass=NullPool)
    maker = async_sessionmaker(engine, expire_on_commit=False)

    async def setup():
        async with engine.begin() as conn:
            await conn.run_sync(Base.metadata.create_all)
        async with maker() as db:
            users = {n: User(email=f"{n}@example.com", hashed_password="x", display_name=n.title())
                     for n in ("alice", "bob", "root")}
            users["root"].role = UserRole.admin
            db.add_all(users.values())
            await db.commit()
            return users

    users = asyncio.run(setup())

    app = FastAPI()
    for r in (api_keys_router, settings_router, devices_router, transcriptions_router):
        app.include_router(r.router, prefix="/api")

    async def db_dep():
        async with maker() as db:
            yield db
    app.dependency_overrides[get_db] = db_dep
    client = TestClient(app)

    def session(name):
        """Headers of a browser session (JWT), as after a login."""
        u = users[name]
        return {"Authorization": f"Bearer {AuthService.create_access_token(u.id, u.email, u.role.value)}"}

    def bearer(key):
        return {"Authorization": f"Bearer {key}"}

    def switch(on):
        r = client.put("/api/settings/api_keys_enabled", json={"value": "true" if on else "false"},
                       headers=session("root"))
        assert r.status_code == 200, r.text

    def new_key(owner="alice", **body):
        r = client.post("/api/api-keys", json={"name": "Home PC", **body}, headers=session(owner))
        assert r.status_code == 201, r.text
        return r.json()

    def row(key_id):
        async def run():
            async with maker() as db:
                return (await db.execute(
                    select(ApiKey).where(ApiKey.id == uuid.UUID(key_id)))).scalars().first()
        return asyncio.run(run())

    def patch_row(key_id, **values):
        async def run():
            async with maker() as db:
                await db.execute(update(ApiKey).where(ApiKey.id == uuid.UUID(key_id)).values(**values))
                await db.commit()
        asyncio.run(run())

    def set_user(name, **values):
        async def run():
            async with maker() as db:
                await db.execute(update(User).where(User.id == users[name].id).values(**values))
                await db.commit()
        asyncio.run(run())

    # One-shot transcription without VoxHub: remember who the audio was saved for
    seen = {}

    async def fake_save(file, user_id):
        seen["user_id"] = user_id
        return "stored.wav", file.filename

    async def fake_transcribe(file_path, **kwargs):
        seen["transcribe"] = kwargs
        return {"timings": {"transcribe": 0.5, "total": 0.6}}

    monkeypatch.setattr(TranscriptionService, "save_uploaded_file", staticmethod(fake_save))
    monkeypatch.setattr(TranscriptionService, "transcribe_with_voxhub", staticmethod(fake_transcribe))
    monkeypatch.setattr(TranscriptionService, "parse_voxhub_response", staticmethod(
        lambda _r: {"text": "hello world", "segments": [], "speakers": {}, "language": "en", "duration": 1.0}))

    def dictate(headers, **form):
        return client.post("/api/transcriptions/oneshot", headers=headers,
                           files={"file": ("dictation.wav", b"x", "audio/wav")},
                           data={"diarize": "false", **form})

    yield type("Env", (), {
        "client": client, "users": users, "seen": seen, "monkeypatch": monkeypatch, "maker": maker,
        "session": staticmethod(session), "bearer": staticmethod(bearer), "switch": staticmethod(switch),
        "new_key": staticmethod(new_key), "row": staticmethod(row), "patch_row": staticmethod(patch_row),
        "set_user": staticmethod(set_user), "dictate": staticmethod(dictate),
    })
    asyncio.run(engine.dispose())


def test_off_until_an_admin_turns_it_on(env):
    alice = env.session("alice")
    assert env.client.get("/api/settings/features", headers=alice).json()["api_keys_enabled"] is False
    r = env.client.post("/api/api-keys", json={"name": "Home PC"}, headers=alice)
    assert r.status_code == 403 and "disabled" in r.json()["detail"]

    # Only an admin can flip the switch
    assert env.client.put("/api/settings/api_keys_enabled", json={"value": "true"}, headers=alice).status_code == 403
    env.switch(True)
    assert env.client.get("/api/settings/features", headers=alice).json()["api_keys_enabled"] is True
    assert env.client.post("/api/api-keys", json={"name": "Home PC"}, headers=alice).status_code == 201


def test_the_key_is_shown_once_and_only_its_hash_is_stored(env):
    env.switch(True)
    created = env.new_key(name="  Home PC  ")
    key = created["key"]
    assert key.startswith("ohn_") and len(key) >= 40
    assert created["name"] == "Home PC" and created["scopes"] == ["transcribe"]
    assert created["prefix"] == key[:10] and created["expires_at"] is None

    listed = env.client.get("/api/api-keys", headers=env.session("alice")).json()
    assert [k["id"] for k in listed] == [created["id"]]
    assert "key" not in listed[0] and "key_hash" not in listed[0]

    stored = env.row(created["id"])
    assert stored.key_hash == hashlib.sha256(key.encode()).hexdigest()
    assert key not in repr(vars(stored))
    # Two keys never collide
    assert env.new_key()["key"] != key


def test_a_key_transcribes_as_its_owner(env):
    env.switch(True)
    created = env.new_key()
    assert env.row(created["id"]).last_used_at is None

    r = env.dictate(env.bearer(created["key"]))
    assert r.status_code == 200, r.text
    assert r.json()["text"] == "hello world"
    assert env.seen["user_id"] == env.users["alice"].id
    assert env.row(created["id"]).last_used_at is not None

    # The app can check its key and show who it is connected as
    me = env.client.get("/api/api-keys/current", headers=env.bearer(created["key"]))
    assert me.status_code == 200, me.text
    assert me.json() == {"name": "Home PC", "prefix": created["prefix"], "scopes": ["transcribe"],
                         "expires_at": None, "user_email": "alice@example.com", "user_display_name": "Alice"}
    assert env.client.get("/api/api-keys/current", headers=env.session("alice")).status_code == 400

    # The browser keeps working on the same route
    assert env.dictate(env.session("alice")).status_code == 200
    assert env.dictate({}).status_code in (401, 403)


def test_dictation_can_skip_alignment_and_gets_timings(env):
    env.switch(True)
    key = env.new_key()["key"]

    r = env.dictate(env.bearer(key), align="false")
    assert r.status_code == 200, r.text
    assert env.seen["transcribe"]["align"] is False
    assert env.seen["transcribe"]["diarize"] is False
    timings = r.json()["timings"]
    assert timings["total"] >= 0
    assert timings["voxhub"] == {"transcribe": 0.5, "total": 0.6}

    # Nothing changes for a caller that does not ask (the browser's quick transcription)
    assert env.dictate(env.session("alice")).status_code == 200
    assert env.seen["transcribe"]["align"] is True


def test_a_key_is_refused_everywhere_else(env):
    env.switch(True)
    created = env.new_key()
    key = env.bearer(created["key"])
    admin_key = env.bearer(env.new_key("root")["key"])

    for method, path in [
        ("GET", "/api/transcriptions"),
        ("GET", "/api/transcriptions/queue/my"),
        ("GET", "/api/devices"),
        # A leaked key cannot list, mint or revoke keys
        ("GET", "/api/api-keys"),
        ("POST", "/api/api-keys"),
        ("DELETE", f"/api/api-keys/{created['id']}"),
    ]:
        r = env.client.request(method, path, headers=key)
        assert (r.status_code, r.json()["detail"]) == (403, REFUSED), (method, path, r.text)

    # An admin's key is not an admin session
    for method, path in [
        ("GET", "/api/settings"),
        ("PUT", "/api/settings/api_keys_enabled"),
        ("GET", "/api/api-keys/admin/all"),
        ("DELETE", f"/api/api-keys/admin/{created['id']}"),
    ]:
        r = env.client.request(method, path, headers=admin_key)
        assert (r.status_code, r.json()["detail"]) == (403, REFUSED), (method, path, r.text)

    assert env.row(created["id"]) is not None
    assert env.client.get("/api/api-keys", headers=env.session("alice")).status_code == 200


def test_only_the_listed_routes_accept_an_api_key():
    """Every route of the real app that reads the bearer token goes through
    get_current_user (which refuses keys), except the ones listed here. A new
    route that accepts keys has to be added to this list on purpose."""
    from app.main import app

    def calls(dependant):
        for d in dependant.dependencies:
            yield d.call
            yield from calls(d)

    accepting = set()
    checked = 0
    for route in app.routes:
        if not isinstance(route, APIRoute):
            continue
        found = list(calls(route.dependant))
        if dependencies.security not in found:
            continue  # public route: no bearer token read at all
        checked += 1
        if dependencies.get_current_user not in found:
            accepting.update((m, route.path) for m in route.methods)

    assert checked > 100
    assert accepting == {
        ("POST", "/api/transcriptions/oneshot"),
        ("POST", "/api/transcriptions/oneshot/correct"),
        ("POST", "/api/transcriptions/queue"),
        ("GET", "/api/api-keys/current"),
    }


def test_a_key_adds_a_recording_only_when_it_was_created_for_that(env):
    """The meeting recorder of the desktop app: the recording joins the
    owner's transcriptions. A key made for dictation cannot do it, and the
    key that can still cannot read anything back."""
    env.switch(True)
    queued = []

    async def fake_enqueue(transcription_id):
        queued.append(transcription_id)
        return 1

    from app.services.queue import transcription_queue
    env.monkeypatch.setattr(transcription_queue, "enqueue", fake_enqueue)

    def record(headers, **form):
        return env.client.post("/api/transcriptions/queue", headers=headers,
                               files={"file": ("Meeting-2026-12-09-140502.flac", b"fLaC", "audio/flac")},
                               data={"source_kind": "desktop", **form})

    # The default key: dictation only
    dictation = env.new_key()
    assert dictation["scopes"] == ["transcribe"]
    r = record(env.bearer(dictation["key"]))
    assert (r.status_code, r.json()["detail"]) == (403, "This API key does not have the 'record' scope")
    assert queued == []

    recorder = env.new_key(scopes=["transcribe", "record"])
    assert recorder["scopes"] == ["transcribe", "record"]
    key = env.bearer(recorder["key"])
    r = record(key, language="fr", keep_audio="true")
    assert r.status_code == 202, r.text
    body = r.json()
    assert (body["original_filename"], body["source_kind"], body["status"]) == (
        "Meeting-2026-12-09-140502.flac", "desktop", "pending")
    assert body["language"] == "fr"
    assert env.seen["user_id"] == env.users["alice"].id
    assert [str(i) for i in queued] == [body["id"]]

    # It is Alice's transcription: she sees it, Bob does not
    assert env.client.get(f"/api/transcriptions/{body['id']}", headers=env.session("alice")).status_code == 200
    assert env.client.get(f"/api/transcriptions/{body['id']}", headers=env.session("bob")).status_code in (403, 404)
    # The key that added it cannot read it, list anything or delete it
    for method, path in [
        ("GET", f"/api/transcriptions/{body['id']}"),
        ("GET", "/api/transcriptions"),
        ("DELETE", f"/api/transcriptions/{body['id']}"),
        ("GET", "/api/transcriptions/queue/my"),
    ]:
        r = env.client.request(method, path, headers=key)
        assert (r.status_code, r.json()["detail"]) == (403, REFUSED), (method, path, r.text)

    # A key that only records cannot dictate
    only = env.new_key(scopes=["record"])
    r = env.dictate(env.bearer(only["key"]))
    assert (r.status_code, r.json()["detail"]) == (403, "This API key does not have the 'transcribe' scope")
    assert record(env.bearer(only["key"])).status_code == 202
    # And an origin it makes up is not taken as it is
    r = record(key, source_kind="satellite")
    assert r.status_code == 202 and r.json()["source_kind"] is None


def test_revoked_expired_unknown_and_out_of_scope_keys(env):
    env.switch(True)
    alice = env.session("alice")

    # Revoked: gone at once
    created = env.new_key()
    assert env.dictate(env.bearer(created["key"])).status_code == 200
    assert env.client.delete(f"/api/api-keys/{created['id']}", headers=alice).status_code == 204
    r = env.dictate(env.bearer(created["key"]))
    assert (r.status_code, r.json()["detail"]) == (401, "Invalid API key")
    assert env.client.get("/api/api-keys", headers=alice).json() == []
    assert env.client.delete(f"/api/api-keys/{created['id']}", headers=alice).status_code == 404

    # Never issued
    assert env.dictate(env.bearer("ohn_" + "A" * 43)).status_code == 401

    # Expiry
    created = env.new_key(expires_in_days=30)
    expires = datetime.fromisoformat(created["expires_at"])
    assert timedelta(days=29, hours=23) < expires - datetime.utcnow() < timedelta(days=30, minutes=1)
    assert env.dictate(env.bearer(created["key"])).status_code == 200
    env.patch_row(created["id"], expires_at=datetime.utcnow() - timedelta(seconds=1))
    r = env.dictate(env.bearer(created["key"]))
    assert (r.status_code, r.json()["detail"]) == (401, "API key expired")

    # A key without the scope the route asks for
    created = env.new_key()
    env.patch_row(created["id"], scopes=[])
    r = env.dictate(env.bearer(created["key"]))
    assert r.status_code == 403 and "'transcribe'" in r.json()["detail"]
    assert env.client.get("/api/api-keys/current", headers=env.bearer(created["key"])).status_code == 200

    # Creation rejects what it does not know
    post = lambda body: env.client.post("/api/api-keys", json=body, headers=alice)  # noqa: E731
    assert post({"name": "x", "scopes": ["admin"]}).status_code == 400
    assert post({"name": "x", "scopes": []}).status_code == 400
    assert post({"name": "   "}).status_code == 422
    assert post({"name": "x" * 61}).status_code == 422
    assert post({"name": "x", "expires_in_days": 0}).status_code == 422


def test_switch_off_and_inactive_user_stop_existing_keys(env):
    env.switch(True)
    created = env.new_key()
    key = env.bearer(created["key"])
    assert env.dictate(key).status_code == 200

    env.switch(False)
    r = env.dictate(key)
    assert r.status_code == 403 and "disabled" in r.json()["detail"]
    assert env.client.get("/api/api-keys/current", headers=key).status_code == 403
    # The owner can still see and revoke the key, and the browser is unaffected
    assert len(env.client.get("/api/api-keys", headers=env.session("alice")).json()) == 1
    assert env.dictate(env.session("alice")).status_code == 200

    env.switch(True)
    assert env.dictate(key).status_code == 200

    env.set_user("alice", is_active=False)
    r = env.dictate(key)
    assert (r.status_code, r.json()["detail"]) == (403, "User is inactive")


def test_keys_are_per_user_and_admins_see_them_all(env):
    env.switch(True)
    a = env.new_key("alice", name="Alice laptop")
    b = env.new_key("bob", name="Bob desktop")
    bob = env.session("bob")

    assert [k["id"] for k in env.client.get("/api/api-keys", headers=bob).json()] == [b["id"]]
    assert env.client.delete(f"/api/api-keys/{a['id']}", headers=bob).status_code == 404
    assert env.client.get("/api/api-keys/admin/all", headers=bob).status_code == 403
    assert env.client.delete(f"/api/api-keys/admin/{a['id']}", headers=bob).status_code == 403

    root = env.session("root")
    everything = env.client.get("/api/api-keys/admin/all", headers=root).json()
    assert [(k["user_email"], k["name"]) for k in everything] == [
        ("alice@example.com", "Alice laptop"), ("bob@example.com", "Bob desktop")]
    assert all("key" not in k and "key_hash" not in k for k in everything)

    assert env.client.delete(f"/api/api-keys/admin/{a['id']}", headers=root).status_code == 204
    assert env.dictate(env.bearer(a["key"])).status_code == 401
    assert env.dictate(env.bearer(b["key"])).status_code == 200
    assert env.seen["user_id"] == env.users["bob"].id


def test_a_user_cannot_hoard_keys(env):
    env.switch(True)
    env.monkeypatch.setattr(api_keys_service, "MAX_KEYS_PER_USER", 2)
    first = env.new_key()
    env.new_key()
    r = env.client.post("/api/api-keys", json={"name": "Third"}, headers=env.session("alice"))
    assert r.status_code == 400 and "Revoke one first" in r.json()["detail"]
    # Another user has their own quota, and revoking frees a slot
    env.new_key("bob")
    env.client.delete(f"/api/api-keys/{first['id']}", headers=env.session("alice"))
    env.new_key()
