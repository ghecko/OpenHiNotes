"""Sharing several transcriptions with a group in one call.

Scenario: Alice owns the group "Team" (Alice, Bob and Carol are members) and
the transcriptions T1 and T2. Bob owns T3; T1 is shared with him (write).
Dave is in no group.
"""
import asyncio
import os
import sys
import uuid

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

import pytest  # noqa: E402

pytest.importorskip("aiosqlite")

from fastapi import FastAPI  # noqa: E402
from fastapi.testclient import TestClient  # noqa: E402
from sqlalchemy import event, select  # noqa: E402
from sqlalchemy.ext.asyncio import create_async_engine, async_sessionmaker  # noqa: E402
from sqlalchemy.pool import NullPool  # noqa: E402

from app.database import Base, get_db  # noqa: E402
import app.models  # noqa: E402,F401
from app.dependencies import get_current_user  # noqa: E402
from app.models.resource_share import ResourceShare, ResourceType, GranteeType, PermissionLevel  # noqa: E402
from app.models.transcription import Transcription  # noqa: E402
from app.models.user import User  # noqa: E402
from app.models.user_group import SharingPolicy, UserGroup, user_group_members  # noqa: E402
from app.routers import transcriptions as transcriptions_router  # noqa: E402
from app.services.permissions import PermissionService  # noqa: E402


@pytest.fixture
def env(tmp_path):
    engine = create_async_engine(f"sqlite+aiosqlite:///{tmp_path}/t.db", poolclass=NullPool)

    @event.listens_for(engine.sync_engine, "connect")
    def _fk_on(dbapi_conn, _):
        dbapi_conn.execute("PRAGMA foreign_keys=ON")

    maker = async_sessionmaker(engine, expire_on_commit=False)

    async def setup():
        async with engine.begin() as conn:
            await conn.run_sync(Base.metadata.create_all)
        async with maker() as db:
            users = {n: User(email=f"{n}@example.com", hashed_password="x", display_name=n)
                     for n in ("alice", "bob", "carol", "dave")}
            db.add_all(users.values())
            await db.flush()
            group = UserGroup(name="Team", created_by=users["alice"].id, owner_id=users["alice"].id,
                              sharing_policy=SharingPolicy.members_allowed)
            db.add(group)
            await db.flush()
            for name in ("alice", "bob", "carol"):
                await db.execute(user_group_members.insert().values(group_id=group.id, user_id=users[name].id))
            ts = {
                "t1": Transcription(user_id=users["alice"].id, filename="t1", original_filename="t1.mp3"),
                "t2": Transcription(user_id=users["alice"].id, filename="t2", original_filename="t2.mp3"),
                "t3": Transcription(user_id=users["bob"].id, filename="t3", original_filename="t3.mp3"),
            }
            db.add_all(ts.values())
            await db.flush()
            db.add(ResourceShare(resource_type=ResourceType.transcription, resource_id=ts["t1"].id,
                                 grantee_type=GranteeType.user, grantee_id=users["bob"].id,
                                 permission=PermissionLevel.write, granted_by=users["alice"].id))
            await db.commit()
            return users, group, ts

    users, group, ts = asyncio.run(setup())

    app = FastAPI()
    app.include_router(transcriptions_router.router, prefix="/api")

    async def db_dep():
        async with maker() as db:
            yield db
    who = {"user": users["alice"]}
    app.dependency_overrides[get_db] = db_dep
    app.dependency_overrides[get_current_user] = lambda: who["user"]
    client = TestClient(app)

    def share(name, keys, permission=None, group_id=None):
        who["user"] = users[name]
        body = {"ids": [str(ts[k].id) for k in keys], "group_id": str(group_id or group.id)}
        if permission:
            body["permission"] = permission
        return client.post("/api/transcriptions/batch/share", json=body)

    def level(name, key):
        async def run():
            async with maker() as db:
                return await PermissionService.get_permission_level(
                    db, users[name], ResourceType.transcription, ts[key].id)
        return asyncio.run(run())

    def group_shares():
        async def run():
            async with maker() as db:
                rows = (await db.execute(select(ResourceShare).where(
                    ResourceShare.grantee_type == GranteeType.group))).scalars().all()
                by_id = {t.id: k for k, t in ts.items()}
                return sorted((by_id[r.resource_id], r.permission.value, r.granted_by) for r in rows)
        return asyncio.run(run())

    def set_policy(policy):
        async def run():
            async with maker() as db:
                g = (await db.execute(select(UserGroup).where(UserGroup.id == group.id))).scalars().one()
                g.sharing_policy = policy
                await db.commit()
        asyncio.run(run())

    yield dict(users=users, share=share, level=level, group_shares=group_shares, set_policy=set_policy)
    asyncio.run(engine.dispose())


def test_owner_shares_several_transcriptions_with_her_group(env):
    alice = env["users"]["alice"].id
    r = env["share"]("alice", ["t1", "t2"])
    assert r.status_code == 200, r.text
    assert r.json() == {"affected": 2, "skipped": 0, "message": None}
    assert env["group_shares"]() == [("t1", "read", alice), ("t2", "read", alice)]
    # A member of the group reads both; someone outside the group gets nothing.
    assert env["level"]("carol", "t1") == "read"
    assert env["level"]("carol", "t2") == "read"
    assert env["level"]("dave", "t1") is None


def test_transcriptions_the_caller_does_not_own_are_skipped(env):
    bob = env["users"]["bob"].id
    # Bob can write T1, but only its owner may share it.
    r = env["share"]("bob", ["t1", "t3"])
    assert r.status_code == 200, r.text
    assert r.json()["affected"] == 1
    assert r.json()["skipped"] == 1
    assert env["group_shares"]() == [("t3", "read", bob)]
    assert env["level"]("carol", "t1") is None
    assert env["level"]("carol", "t3") == "read"


def test_sharing_again_changes_the_permission_and_adds_no_second_share(env):
    alice = env["users"]["alice"].id
    assert env["share"]("alice", ["t2"]).json()["affected"] == 1
    r = env["share"]("alice", ["t2"], permission="write")
    assert r.json() == {"affected": 1, "skipped": 0, "message": None}
    assert env["group_shares"]() == [("t2", "write", alice)]
    assert env["level"]("carol", "t2") == "write"


def test_group_that_only_its_owner_shares_with(env):
    env["set_policy"](SharingPolicy.creator_only)
    r = env["share"]("bob", ["t3"])
    assert r.status_code == 403, r.text
    assert env["group_shares"]() == []
    assert env["share"]("alice", ["t1"]).status_code == 200


def test_someone_outside_the_group_cannot_share_with_it(env):
    r = env["share"]("dave", ["t1"])
    assert r.status_code == 403, r.text
    assert env["group_shares"]() == []


def test_requests_that_are_refused_or_empty(env):
    assert env["share"]("alice", ["t1"], group_id=uuid.uuid4()).status_code == 404
    assert env["share"]("alice", ["t1"], permission="owner").status_code == 400
    r = env["share"]("alice", [])
    assert r.status_code == 200, r.text
    assert r.json()["affected"] == 0
    assert env["group_shares"]() == []
