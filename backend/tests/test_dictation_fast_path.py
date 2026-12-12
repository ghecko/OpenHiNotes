"""Dictation latency: the align=false form field and the VoxHub job polling pace (no DB needed)."""
import asyncio
import os
import sys

import pytest

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from app.services import transcription as tr  # noqa: E402
from app.services.transcription import TranscriptionService  # noqa: E402

CFG = {"api_url": "http://voxhub", "model": "voxtral:mini-3b-vllm"}


def test_align_false_is_sent_only_without_diarization():
    build = TranscriptionService._build_request_data
    assert build(CFG, "fr", False, None, None, False)["align"] == "false"
    # Speaker attribution needs real word times: never ask to skip them there
    assert "align" not in build(CFG, "fr", True, None, None, False)
    # Unset or True: VoxHub's default applies, nothing is sent
    assert "align" not in build(CFG, "fr", False, None, None, None)
    assert "align" not in build(CFG, "fr", False, None, None, True)
    assert "align" not in build(CFG, "fr", False, None)


def test_transcript_mode_is_sent_only_when_configured():
    build = TranscriptionService._build_request_data
    cohere = {**CFG, "model": "cohere:transcribe-2.0-vllm", "transcript_mode": "clean"}
    assert build(cohere, "fr", False, None)["transcript_mode"] == "clean"
    cohere["transcript_mode"] = "verbatim"
    assert build(cohere, "fr", False, None)["transcript_mode"] == "verbatim"
    # Empty keeps the historical multipart body, including for older models.
    assert "transcript_mode" not in build(CFG, "fr", False, None)
    assert "transcript_mode" not in build({**CFG, "transcript_mode": ""}, "fr", False, None)


def test_polling_is_quick_at_first_then_back_to_three_seconds():
    assert [tr._poll_delay(t) for t in (0, 2.9, 3, 14.9, 15, 59.9, 60, 3600)] == [
        0.25, 0.25, 0.5, 0.5, 1.0, 1.0, 3.0, 3.0,
    ]


class _Resp:
    def __init__(self, body, status=200):
        self.status_code, self._body, self.text = status, body, ""

    def json(self):
        return self._body


def _fake_voxhub(monkeypatch, statuses):
    """A VoxHub whose job goes through ``statuses`` (one per poll), and a clock
    that only advances when the code under test sleeps."""
    calls = {"submitted": None, "polls": 0, "slept": []}
    remaining = list(statuses)

    class _Client:
        def __init__(self, *args, **kwargs):
            pass

        async def __aenter__(self):
            return self

        async def __aexit__(self, *args):
            return False

        async def post(self, url, files=None, data=None, headers=None):
            calls["submitted"] = dict(data)
            return _Resp({"job_id": "job-1"})

        async def get(self, url, headers=None, params=None):
            if url.endswith("/result"):
                return _Resp({"text": "bonjour", "timings": {"total": 1.2}})
            calls["polls"] += 1
            return _Resp(remaining.pop(0) if len(remaining) > 1 else remaining[0])

    async def fake_sleep(seconds):
        calls["slept"].append(seconds)

    monkeypatch.setattr(tr.httpx, "AsyncClient", _Client)
    monkeypatch.setattr(tr.asyncio, "sleep", fake_sleep)
    return calls


def _run_job(tmp_path, **kwargs):
    audio = tmp_path / "dictation.wav"
    audio.write_bytes(b"x")
    return asyncio.run(TranscriptionService._transcribe_job_mode(str(audio), "fr", CFG, {}, **kwargs))


def test_a_short_job_no_longer_waits_for_a_three_second_tick(tmp_path, monkeypatch):
    working = {"status": "processing", "progress": 10, "stage": "transcribing"}
    done = {"status": "completed", "progress": 100, "stage": None}
    # Ready at the fifth poll: 1.25 s in, where the first poll used to come at 3 s
    calls = _fake_voxhub(monkeypatch, [working] * 4 + [done])
    reported = []

    result = _run_job(tmp_path, diarize=False, align=False,
                      on_progress=lambda status, progress, stage: reported.append((status, progress, stage)))

    assert result["text"] == "bonjour"
    assert calls["submitted"]["align"] == "false"
    assert calls["slept"] == [0.25] * 5
    assert sum(calls["slept"]) < 3
    # Polling faster does not multiply the progress callbacks (a DB write and
    # an SSE event each): the two sent before polling, then one per change.
    assert reported == [
        ("uploading", 0, "uploading"),
        ("processing", 0, "waiting"),
        ("processing", 10, "transcribing"),
        ("completed", 100, None),
    ]


def test_a_long_job_reports_at_the_old_pace_and_still_times_out(tmp_path, monkeypatch):
    stuck = {"status": "processing", "progress": 10, "stage": "transcribing", "updated_at": 1}
    calls = _fake_voxhub(monkeypatch, [stuck])
    reported = []

    with pytest.raises(Exception, match="timed out"):
        _run_job(tmp_path, on_progress=lambda *args: reported.append(args))

    slept = calls["slept"]
    assert 300 <= sum(slept) < 304
    assert slept[:12] == [0.25] * 12 and slept[-1] == 3.0
    # One report per 3 s of waiting at most, as before the faster polling
    # (plus the two sent before polling starts)
    in_loop = len(reported) - 2
    assert 95 <= in_loop <= sum(slept) / 3 + 1
