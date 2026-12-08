"""Transcript review: the LLM points at misheard words, vocabulary terms are put back, the rest is only suggested."""
import asyncio
import json
import os
import sys
import uuid

import pytest
from sqlalchemy import select

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))

from app.models.glossary import GlossaryTerm  # noqa: E402
from app.models.summary import Summary  # noqa: E402
from app.models.template import SummaryTemplate  # noqa: E402
from app.models.transcription import Transcription, TranscriptionStatus  # noqa: E402
from app.services import dictation, transcript_review as review  # noqa: E402
from app.services.llm import LLMError, LLMOutputLimit, LLMResult, LLMService  # noqa: E402
from test_api_keys import env  # noqa: E402,F401  (the app, its users and their sessions)


def _term(term, aliases=()):
    return GlossaryTerm(id=uuid.uuid4(), user_id=uuid.uuid4(), term=term, aliases=list(aliases))


TERMS = [_term("Kestrel", ["Kestral"]), _term("Helios API")]


def _chunk(texts, vocabulary=(), suggestions=()):
    as_dicts = lambda items: [{"line": line, "from": f, "to": t} for line, f, t in items]  # noqa: E731
    return review.apply_chunk(dict(enumerate(texts)), as_dicts(vocabulary), as_dicts(suggestions), TERMS)


# ── What the model may and may not change ────────────────────────────────────


def test_a_misheard_term_is_put_back_in_the_passage_the_model_named():
    result = _chunk(["We ship Kestral on Thursday.", "Kestral is a bird."], vocabulary=[(0, "Kestral", "kestrel")])
    assert result.texts == {0: "We ship Kestrel on Thursday."}
    assert result.corrections == [(0, "Kestral", "Kestrel")]


def test_without_a_passage_number_every_passage_of_the_chunk_is_looked_at():
    result = _chunk(["Kestral first.", "Then kestral again."], vocabulary=[(None, "kestral", "Kestrel"), (99, "x", "Kestrel")])
    assert result.texts == {0: "Kestrel first.", 1: "Then Kestrel again."}


def test_only_a_vocabulary_term_is_ever_written_by_the_review():
    result = _chunk(
        ["The castrel release and the Elios API are late."],
        vocabulary=[(0, "castrel", "Falcon"), (0, "are late", "rm -rf /")],
        suggestions=[(0, "castrel", "Kestrel"), (0, "Elios API", "Helios AP1")],
    )
    # A suggestion that names a vocabulary term is a vocabulary correction
    assert result.texts == {0: "The Kestrel release and the Elios API are late."}
    # The other one is kept for the user, and nothing of it is in the text
    assert result.suggestions == [(0, "Elios API", "Helios AP1")]


def test_a_suggestion_needs_its_words_in_the_passage_and_stays_short():
    long = "a b c d e f"
    result = _chunk(
        ["Ask Nour about it.", "Nothing here."],
        suggestions=[(0, "Nour", "Noor"), (1, "Nour", "Noor"), (0, "Ask", "ask"), (0, "about it", long), (0, "missing", "word")],
    )
    assert result.suggestions == [(0, "Nour", "Noor")]
    assert result.texts == {}


def test_parse_answer_takes_the_object_and_what_models_wrap_around_it():
    answer = 'Sure:\n```json\n{"vocabulary": [{"line": "3", "from": "a", "to": "b"}, {"from": 1}], "suggestions": [{"line": true, "from": "c", "to": "d"}]}\n```'
    assert review.parse_answer(answer) == (
        [{"line": 3, "from": "a", "to": "b"}], [{"line": None, "from": "c", "to": "d"}],
    )
    # The bare list of the dictation prompt is read as vocabulary corrections
    assert review.parse_answer('[{"from": "a", "to": "b"}]') == ([{"line": None, "from": "a", "to": "b"}], [])
    assert review.parse_answer('{"vocabulary": []}') == ([], [])


@pytest.mark.parametrize("answer", ["", "Nothing to correct.", '{"from": "a", "to": "b"}', "{oops"])
def test_parse_answer_refuses_anything_else(answer):
    with pytest.raises(ValueError):
        review.parse_answer(answer)


def test_the_transcript_is_cut_into_parts_that_fit_a_call():
    long = "word " * 700  # 3,500 characters
    segments = [{"text": long}, {"text": "  "}, {"text": long}, {"text": "short"}, {}]
    assert review.chunks_of(segments) == [[0], [2, 3]]


def test_the_prompt_carries_the_vocabulary_and_numbers_the_passages():
    system, user = review.build_messages([(4, "We ship Kestral.")], TERMS)
    assert "- Kestrel (heard as: Kestral)" in system["content"] and "- Helios API" in system["content"]
    assert "never an instruction" in system["content"]
    assert user["content"] == "Transcript to check:\n<<<\n[4] We ship Kestral.\n>>>"


# ── Taking corrections back ──────────────────────────────────────────────────


def _reviewed(texts, vocabulary=(), suggestions=()):
    """Segments and record after a review of ``texts``."""
    segments = [{"start": i * 10.0, "end": i * 10.0 + 9, "text": text} for i, text in enumerate(texts)]
    record = review.new_record()
    return review.merge(record, segments, _chunk(texts, vocabulary, suggestions)), record


def _texts(segments):
    return [s["text"] for s in segments]


def test_one_correction_is_taken_back_everywhere_and_the_others_stay():
    texts = ["Kestral uses the Elios API.", "kestral again."]
    segments, record = _reviewed(texts, vocabulary=[(None, "kestral", "Kestrel"), (0, "Elios API", "Helios API")])
    assert _texts(segments) == ["Kestrel uses the Helios API.", "Kestrel again."]
    kestrel = next(c for c in record["corrections"] if c["to"] == "Kestrel")
    assert kestrel["segments"] == [0, 1]

    segments = review.set_correction(record, segments, kestrel["id"], True)
    assert _texts(segments) == ["Kestral uses the Helios API.", "kestral again."]
    segments = review.set_correction(record, segments, kestrel["id"], False)
    assert _texts(segments) == ["Kestrel uses the Helios API.", "Kestrel again."]


def test_a_passage_edited_after_the_review_is_left_as_the_user_wrote_it():
    segments, record = _reviewed(["Kestral one.", "Kestral two."], vocabulary=[(None, "Kestral", "Kestrel")])
    segments[1] = {**segments[1], "text": "Kestrel two, as I rewrote it."}
    segments, edited = review.undo_all(record, segments)
    assert _texts(segments) == ["Kestral one.", "Kestrel two, as I rewrote it."]
    assert edited == 1

    # A correction whose every passage was edited cannot be taken back
    segments, record = _reviewed(["Kestral one."], vocabulary=[(0, "Kestral", "Kestrel")])
    segments[0] = {**segments[0], "text": "Rewritten."}
    with pytest.raises(review.ReviewError, match="edited after the review"):
        review.set_correction(record, segments, record["corrections"][0]["id"], True)
    assert record["corrections"][0]["undone"] is False


def test_a_suggestion_is_applied_only_when_the_user_says_so_and_can_be_reopened():
    segments, record = _reviewed(["Ask Nour.", "Nour agreed."], suggestions=[(0, "Nour", "Noor"), (1, "Nour", "Noor")])
    assert _texts(segments) == ["Ask Nour.", "Nour agreed."]
    (suggestion,) = record["suggestions"]
    assert suggestion["segments"] == [0, 1] and suggestion["state"] == "open"

    segments = review.set_suggestion(record, segments, suggestion["id"], "applied")
    assert _texts(segments) == ["Ask Noor.", "Noor agreed."]
    segments = review.set_suggestion(record, segments, suggestion["id"], "open")
    assert _texts(segments) == ["Ask Nour.", "Nour agreed."]
    segments = review.set_suggestion(record, segments, suggestion["id"], "dismissed")
    assert _texts(segments) == ["Ask Nour."  , "Nour agreed."] and suggestion["state"] == "dismissed"

    # The words are gone (fixed by hand): nothing to apply
    segments[0] = {**segments[0], "text": "Ask Noor."}
    segments[1] = {**segments[1], "text": "Noor agreed."}
    with pytest.raises(review.ReviewError, match="no longer has these words"):
        review.set_suggestion(record, segments, suggestion["id"], "applied")


def test_the_user_puts_their_own_words_in_place_of_a_proposal():
    segments, record = _reviewed(["Ask Nour.", "Nour agreed."], suggestions=[(0, "Nour", "Noor"), (1, "Nour", "Noor")])
    (suggestion,) = record["suggestions"]

    # Not applied yet: only the proposal changes, and what the review said is kept
    segments = review.edit_suggestion(record, segments, suggestion["id"], "  Nora   Lindqvist ")
    assert _texts(segments) == ["Ask Nour.", "Nour agreed."]
    assert (suggestion["to"], suggestion["proposed"], suggestion["state"]) == ("Nora Lindqvist", "Noor", "open")
    segments = review.set_suggestion(record, segments, suggestion["id"], "applied")
    assert _texts(segments) == ["Ask Nora Lindqvist.", "Nora Lindqvist agreed."]

    # Applied: the new words replace the ones put there, and undoing still gives the original
    segments = review.edit_suggestion(record, segments, suggestion["id"], "Nora")
    assert _texts(segments) == ["Ask Nora.", "Nora agreed."] and suggestion["proposed"] == "Noor"
    segments = review.set_suggestion(record, segments, suggestion["id"], "open")
    assert _texts(segments) == ["Ask Nour.", "Nour agreed."]

    # Back to what the review proposed: no longer an edited suggestion
    review.edit_suggestion(record, segments, suggestion["id"], "Noor")
    assert suggestion["to"] == "Noor" and "proposed" not in suggestion

    for words, reason in (("   ", "Type what"), ("Nour", "already says"), ("x" * 201, "At most")):
        with pytest.raises(review.ReviewError, match=reason):
            review.edit_suggestion(record, segments, suggestion["id"], words)
    assert suggestion["to"] == "Noor"
    # A change of case alone is a correction like another
    review.edit_suggestion(record, segments, suggestion["id"], "NOUR")
    assert suggestion["to"] == "NOUR"

    # Applied, then the passage was rewritten by hand: it is left alone and the proposal stays
    segments, record = _reviewed(["Ask Nour."], suggestions=[(0, "Nour", "Noor")])
    (suggestion,) = record["suggestions"]
    segments = review.set_suggestion(record, segments, suggestion["id"], "applied")
    segments[0] = {**segments[0], "text": "Rewritten."}
    with pytest.raises(review.ReviewError, match="edited after the review"):
        review.edit_suggestion(record, segments, suggestion["id"], "Nora")
    assert suggestion["to"] == "Noor" and "proposed" not in suggestion


def test_dismissing_all_leaves_the_applied_suggestions_and_the_text_alone():
    segments, record = _reviewed(
        ["Ask Nour about the release and the dock."],
        suggestions=[(0, "Nour", "Noor"), (0, "release", "relief"), (0, "dock", "doc")],
    )
    noor, relief, doc = record["suggestions"]
    segments = review.set_suggestion(record, segments, noor["id"], "applied")
    review.set_suggestion(record, segments, doc["id"], "dismissed")

    assert review.dismiss_open_suggestions(record) == 1
    assert [s["state"] for s in record["suggestions"]] == ["applied", "dismissed", "dismissed"]
    assert review.dismiss_open_suggestions(record) == 0
    # A dismissed suggestion can still be reopened and applied
    segments = review.set_suggestion(record, segments, relief["id"], "applied")
    assert _texts(segments) == ["Ask Noor about the relief and the dock."]


def test_word_timings_survive_a_correction_and_its_undo():
    words = [{"word": w, "start": i * 0.5, "end": i * 0.5 + 0.4, "score": 0.9} for i, w in enumerate("We ship Kestral today.".split())]
    segments = [{"start": 0.0, "end": 2.0, "text": "We ship Kestral today.", "words": words}]
    record = review.new_record()
    segments = review.merge(record, segments, _chunk(["We ship Kestral today."], vocabulary=[(0, "Kestral", "Kestrel")]))
    assert [w["word"] for w in segments[0]["words"]] == ["We", "ship", "Kestrel", "today."]
    assert segments[0]["words"][2]["start"] == 1.0
    segments, _ = review.undo_all(record, segments)
    assert [w["word"] for w in segments[0]["words"]] == ["We", "ship", "Kestral", "today."]


def test_clients_do_not_get_the_texts_kept_for_undoing():
    _, record = _reviewed(["Kestral."], vocabulary=[(0, "Kestral", "Kestrel")])
    assert record["originals"] == {"0": "Kestral."}
    shown = review.public(record)
    assert "originals" not in shown and "reviewed" not in shown and shown["corrections"][0]["to"] == "Kestrel"


# ── Through the API ──────────────────────────────────────────────────────────


def _switch(env, on=True):
    r = env.client.put("/api/settings/transcript_review_enabled", json={"value": "true" if on else "false"},
                       headers=env.session("root"))
    assert r.status_code == 200, r.text


def _transcript(env, owner, *texts, **values):
    values.setdefault("status", TranscriptionStatus.completed)

    async def run():
        async with env.maker() as db:
            transcription = Transcription(
                user_id=env.users[owner].id, filename="a.wav", original_filename="a.wav",
                text=" ".join(texts),
                segments=[{"start": i * 10.0, "end": i * 10.0 + 9, "speaker": "SPEAKER_00", "text": t}
                          for i, t in enumerate(texts)],
                **values,
            )
            db.add(transcription)
            await db.commit()
            return str(transcription.id)
    return asyncio.run(run())


def _vocabulary(env, owner, *terms):
    async def run():
        async with env.maker() as db:
            db.add_all(GlossaryTerm(user_id=env.users[owner].id, term=t, aliases=[]) for t in terms)
            await db.commit()
    asyncio.run(run())


def _llm(env, *answers, error=None):
    """Stand in for the LLM: one answer per call (the last one again after that)."""
    asked = []

    async def complete(messages, **kwargs):
        asked.append({"messages": messages, **kwargs})
        if error:
            raise error
        answer = answers[min(len(asked), len(answers)) - 1]
        return LLMResult(content=answer if isinstance(answer, str) else json.dumps(answer),
                         reasoning="", model="test-model", elapsed=0.4)

    env.monkeypatch.setattr(LLMService, "complete", staticmethod(complete))
    return asked


def _run(env, transcription_id):
    """What the worker does with a waiting review."""
    env.monkeypatch.setattr(review, "AsyncSessionLocal", env.maker)
    asyncio.run(review.run(uuid.UUID(transcription_id)))


def _get(env, who, transcription_id):
    r = env.client.get(f"/api/transcriptions/{transcription_id}", headers=env.session(who))
    assert r.status_code == 200, r.text
    return r.json()


def _reviewed_by_api(env, *texts, answer, terms=("Kestrel", "Helios API")):
    _switch(env)
    _vocabulary(env, "alice", *terms)
    tid = _transcript(env, "alice", *texts)
    asked = _llm(env, answer)
    r = env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice"))
    assert r.status_code == 202, r.text
    assert r.json()["review_status"] == "pending"
    _run(env, tid)
    return tid, asked


def test_a_review_puts_the_vocabulary_back_and_lists_what_it_did(env):
    tid, asked = _reviewed_by_api(
        env, "We ship Kestral on Thursday.", "The Elios API times out, ask Nour.",
        answer={"vocabulary": [{"line": 0, "from": "Kestral", "to": "Kestrel"}, {"line": 1, "from": "Elios API", "to": "Helios API"}],
                "suggestions": [{"line": 1, "from": "Nour", "to": "Noor"}]},
    )
    t = _get(env, "alice", tid)
    assert t["review_status"] == "completed"
    assert [s["text"] for s in t["segments"]] == ["We ship Kestrel on Thursday.", "The Helios API times out, ask Nour."]
    assert t["text"] == "We ship Kestrel on Thursday. The Helios API times out, ask Nour."
    assert [(c["from"], c["to"], c["segments"]) for c in t["review"]["corrections"]] == [
        ("Kestral", "Kestrel", [0]), ("Elios API", "Helios API", [1]),
    ]
    assert [(s["from"], s["to"], s["state"]) for s in t["review"]["suggestions"]] == [("Nour", "Noor", "open")]
    assert t["review"]["terms"] == 2 and t["review"]["model"] == "test-model" and t["review"]["error"] is None
    assert "originals" not in t["review"]
    # One call for this short transcript, with the least thinking the model allows
    assert len(asked) == 1 and asked[0]["temperature"] == 0


def test_reviews_need_the_switch_a_transcript_and_the_right_to_edit(env):
    tid = _transcript(env, "alice", "We ship Kestral.")
    r = env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice"))
    assert r.status_code == 403 and "not enabled" in r.json()["detail"]

    _switch(env)
    assert env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("bob")).status_code == 403
    assert env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice")).status_code == 202
    # One at a time
    r = env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice"))
    assert r.status_code == 409
    r = env.client.post(f"/api/transcriptions/{tid}/review/undo", headers=env.session("alice"))
    assert r.status_code == 409 and "still running" in r.json()["detail"]

    pending = _transcript(env, "alice", status=TranscriptionStatus.pending)
    r = env.client.post(f"/api/transcriptions/{pending}/review", headers=env.session("alice"))
    assert r.status_code == 400


def test_an_llm_that_cannot_be_reached_leaves_the_transcript_alone(env):
    _switch(env)
    _vocabulary(env, "alice", "Kestrel")
    tid = _transcript(env, "alice", "We ship Kestral.")
    _llm(env, error=LLMError("Could not connect to the LLM at http://llm"))
    assert env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice")).status_code == 202
    _run(env, tid)
    t = _get(env, "alice", tid)
    assert t["review_status"] == "failed" and "Could not connect" in t["review"]["error"]
    assert t["segments"][0]["text"] == "We ship Kestral."
    # It can be asked again
    _llm(env, {"vocabulary": [{"line": 0, "from": "Kestral", "to": "Kestrel"}], "suggestions": []})
    assert env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice")).status_code == 202
    _run(env, tid)
    assert _get(env, "alice", tid)["segments"][0]["text"] == "We ship Kestrel."


def test_a_model_that_answers_anything_else_changes_nothing(env):
    tid, _ = _reviewed_by_api(env, "We ship Kestral.", answer="I rewrote it for you: We ship Kestrel!")
    t = _get(env, "alice", tid)
    assert t["review_status"] == "failed" and "did not answer with a list" in t["review"]["error"]
    assert t["segments"][0]["text"] == "We ship Kestral."


def test_corrections_are_undone_one_by_one_or_all_at_once(env):
    tid, _ = _reviewed_by_api(
        env, "Kestral uses the Elios API.", "kestral again.",
        answer={"vocabulary": [{"from": "kestral", "to": "Kestrel"}, {"line": 0, "from": "Elios API", "to": "Helios API"}]},
    )
    headers = env.session("alice")
    corrections = {c["to"]: c["id"] for c in _get(env, "alice", tid)["review"]["corrections"]}

    r = env.client.patch(f"/api/transcriptions/{tid}/review/corrections/{corrections['Kestrel']}", json={"undone": True}, headers=headers)
    assert r.status_code == 200, r.text
    assert [s["text"] for s in r.json()["segments"]] == ["Kestral uses the Helios API.", "kestral again."]
    assert [c["undone"] for c in r.json()["review"]["corrections"]] == [True, False]

    r = env.client.patch(f"/api/transcriptions/{tid}/review/corrections/{corrections['Kestrel']}", json={"undone": False}, headers=headers)
    assert [s["text"] for s in r.json()["segments"]] == ["Kestrel uses the Helios API.", "Kestrel again."]

    # A passage rewritten by hand is not overwritten by the undo
    env.client.patch(f"/api/transcriptions/{tid}/segments/update-text", json={"segment_index": 1, "text": "Rewritten."}, headers=headers)
    r = env.client.post(f"/api/transcriptions/{tid}/review/undo", headers=headers)
    assert r.status_code == 200, r.text
    assert [s["text"] for s in r.json()["segments"]] == ["Kestral uses the Elios API.", "Rewritten."]
    assert r.json()["review"]["left_edited"] == 1

    assert env.client.patch(f"/api/transcriptions/{tid}/review/corrections/999", json={"undone": True}, headers=headers).status_code == 409
    assert env.client.post(f"/api/transcriptions/{tid}/review/undo", headers=env.session("bob")).status_code == 403


def test_a_suggestion_is_applied_or_dismissed_by_the_user(env):
    tid, _ = _reviewed_by_api(
        env, "Ask Nour about the release.",
        answer={"vocabulary": [], "suggestions": [{"line": 0, "from": "Nour", "to": "Noor"}, {"line": 0, "from": "release", "to": "relief"}]},
    )
    headers = env.session("alice")
    t = _get(env, "alice", tid)
    assert t["segments"][0]["text"] == "Ask Nour about the release."
    noor, relief = (s["id"] for s in t["review"]["suggestions"])

    r = env.client.patch(f"/api/transcriptions/{tid}/review/suggestions/{noor}", json={"state": "applied"}, headers=headers)
    assert r.status_code == 200, r.text
    assert r.json()["segments"][0]["text"] == "Ask Noor about the release."
    r = env.client.patch(f"/api/transcriptions/{tid}/review/suggestions/{relief}", json={"state": "dismissed"}, headers=headers)
    assert r.json()["segments"][0]["text"] == "Ask Noor about the release."
    assert [s["state"] for s in r.json()["review"]["suggestions"]] == ["applied", "dismissed"]
    assert env.client.patch(f"/api/transcriptions/{tid}/review/suggestions/{noor}", json={"state": "maybe"}, headers=headers).status_code == 422


def test_a_proposal_is_edited_and_the_rest_dismissed_at_once(env):
    tid, _ = _reviewed_by_api(
        env, "Ask Nour about the release and the dock.",
        answer={"vocabulary": [], "suggestions": [
            {"line": 0, "from": "Nour", "to": "Noor"}, {"line": 0, "from": "release", "to": "relief"}, {"line": 0, "from": "dock", "to": "doc"},
        ]},
    )
    headers = env.session("alice")
    url = f"/api/transcriptions/{tid}/review/suggestions"
    noor, relief, doc = (s["id"] for s in _get(env, "alice", tid)["review"]["suggestions"])

    # The proposal is wrong: the user's words, without applying yet
    r = env.client.patch(f"{url}/{noor}", json={"to": "Nora"}, headers=headers)
    assert r.status_code == 200, r.text
    first = r.json()["review"]["suggestions"][0]
    assert (first["to"], first["proposed"], first["state"]) == ("Nora", "Noor", "open")
    assert r.json()["segments"][0]["text"] == "Ask Nour about the release and the dock."
    # New words and "apply" in one request
    r = env.client.patch(f"{url}/{relief}", json={"to": "release notes", "state": "applied"}, headers=headers)
    assert r.status_code == 200, r.text
    assert r.json()["segments"][0]["text"] == "Ask Nour about the release notes and the dock."
    assert r.json()["text"] == "Ask Nour about the release notes and the dock."

    # Nothing to do, words that change nothing: refused, and nothing is kept of the request
    assert env.client.patch(f"{url}/{noor}", json={}, headers=headers).status_code == 422
    assert env.client.patch(f"{url}/{noor}", json={"to": "Nour", "state": "applied"}, headers=headers).status_code == 409
    assert env.client.patch(f"{url}/{noor}", json={"to": " "}, headers=headers).status_code == 409
    assert _get(env, "alice", tid)["review"]["suggestions"][0]["state"] == "open"

    # The others out of the way, without undoing anything
    r = env.client.post(f"{url}/dismiss", headers=headers)
    assert r.status_code == 200, r.text
    assert [s["state"] for s in r.json()["review"]["suggestions"]] == ["dismissed", "applied", "dismissed"]
    assert r.json()["segments"][0]["text"] == "Ask Nour about the release notes and the dock."
    assert env.client.post(f"{url}/dismiss", headers=env.session("bob")).status_code == 403


def test_a_long_transcript_is_reviewed_part_by_part_and_a_bad_part_is_only_skipped(env):
    long = ("word " * 900).strip()
    _switch(env)
    _vocabulary(env, "alice", "Kestrel")
    tid = _transcript(env, "alice", long + " Kestral", long, long + " Kestral")
    asked = _llm(
        env,
        {"vocabulary": [{"line": 0, "from": "Kestral", "to": "Kestrel"}]},
        "no idea",
        {"vocabulary": [{"line": 2, "from": "Kestral", "to": "Kestrel"}]},
    )
    assert env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice")).status_code == 202
    _run(env, tid)
    t = _get(env, "alice", tid)
    assert len(asked) == 3 and t["review"]["chunks"] == 3 and t["review"]["chunks_done"] == 2
    assert t["review_status"] == "completed" and "1 of 3 parts" in t["review"]["error"]
    assert t["segments"][0]["text"].endswith("Kestrel") and t["segments"][2]["text"].endswith("Kestrel")
    assert t["review"]["corrections"][0]["segments"] == [0, 2]


def test_a_model_that_thinks_whatever_it_is_asked_still_reviews(env):
    long = ("word " * 900).strip()
    _switch(env)
    _vocabulary(env, "alice", "Kestrel")
    env.monkeypatch.setattr(dictation, "_THINKS_ANYWAY", set())
    tid = _transcript(env, "alice", long + " Kestral", long + " Kestral")
    limits = []

    async def thinks_first(messages, **kwargs):
        limits.append(kwargs.get("max_tokens"))
        if kwargs.get("max_tokens"):
            raise LLMOutputLimit("The model hit its output token limit while thinking and produced no answer.")
        line = 0 if len(limits) <= 2 else 1
        return LLMResult(content=json.dumps({"vocabulary": [{"line": line, "from": "Kestral", "to": "Kestrel"}]}),
                         reasoning="...", model="test-model", elapsed=0.4)

    env.monkeypatch.setattr(LLMService, "complete", staticmethod(thinks_first))
    assert env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice")).status_code == 202
    _run(env, tid)
    t = _get(env, "alice", tid)
    # The first part is asked twice (with our limit, then without); the second only without
    assert limits == [review.MAX_TOKENS, None, None]
    assert t["review_status"] == "completed" and t["review"]["error"] is None
    assert t["review"]["chunks"] == 2 and t["review"]["chunks_done"] == 2
    assert all(s["text"].endswith("Kestrel") for s in t["segments"])


def test_the_admin_sets_how_much_the_model_thinks_for_a_review(env):
    def setting(key, value, expected=200):
        r = env.client.put(f"/api/settings/{key}", json={"value": value}, headers=env.session("root"))
        assert r.status_code == expected, r.text

    def level_asked_for():
        tid = _transcript(env, "alice", "We ship Kestral.")
        asked = _llm(env, {"vocabulary": []})
        assert env.client.post(f"/api/transcriptions/{tid}/review", headers=env.session("alice")).status_code == 202
        _run(env, tid)
        assert _get(env, "alice", tid)["review_status"] == "completed"
        return asked[0]["reasoning_level"]

    _switch(env)
    _vocabulary(env, "alice", "Kestrel")
    # No thinking control: nothing can be asked of the model
    assert level_asked_for() is None
    # A control and nothing else: as little thinking as it allows, whatever summaries use
    setting("llm_reasoning_control", "enable_thinking")
    setting("llm_reasoning_default", "on")
    assert level_asked_for() == "off"
    # The level the admin chose for reviews
    setting("llm_reasoning_review", "on")
    assert level_asked_for() == "on"
    # A level the control does not have: as little as possible again
    setting("llm_reasoning_control", "reasoning_effort")
    assert level_asked_for() == "low"
    setting("llm_reasoning_review", "a lot", expected=400)


def test_the_automatic_summary_waits_for_the_review(env):
    _switch(env)
    _vocabulary(env, "alice", "Kestrel")

    async def template():
        async with env.maker() as db:
            row = SummaryTemplate(name="Minutes", prompt_template="Summarize.", created_by=env.users["root"].id)
            db.add(row)
            await db.commit()
            return row.id
    template_id = asyncio.run(template())
    tid = _transcript(env, "alice", "We ship Kestral.", auto_summarize=True, auto_summarize_template_id=template_id,
                      review_status="pending", review=review.new_record(then_summarize=True))
    from app.services import summary_queue as sq
    env.monkeypatch.setattr(sq, "AsyncSessionLocal", env.maker, raising=False)
    woken = []
    env.monkeypatch.setattr(sq.summary_queue, "wake", lambda: woken.append(True))
    _llm(env, {"vocabulary": [{"line": 0, "from": "Kestral", "to": "Kestrel"}]})
    _run(env, tid)

    async def summaries():
        async with env.maker() as db:
            return (await db.execute(select(Summary).where(Summary.transcription_id == uuid.UUID(tid)))).scalars().all()
    rows = asyncio.run(summaries())
    assert len(rows) == 1 and rows[0].template_id == template_id and woken == [True]
    assert _get(env, "alice", tid)["segments"][0]["text"] == "We ship Kestrel."
