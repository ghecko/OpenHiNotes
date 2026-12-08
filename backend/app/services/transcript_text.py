"""Change the text of transcript segments without losing what hangs on it."""

from app.services.word_realign import realign_words, segment_confidence


def segment_with_text(seg: dict, text: str) -> dict:
    """Copy of ``seg`` with a new text, per-word timestamps carried over.

    Unchanged words keep their timing, replaced words inherit it, so an edit
    (or its undo) does not drop the word alignment.
    """
    updated = {**seg, "text": text}
    if text.strip() != (seg.get("text") or "").strip() and seg.get("words"):
        words = realign_words(seg["words"], text, seg.get("start"), seg.get("end"))
        if words:
            updated["words"] = words
            updated["confidence"] = segment_confidence(words, seg.get("confidence"))
        else:
            updated.pop("words", None)
    return updated


def full_text(segments: list) -> str:
    """The text of the whole transcript, as kept next to its segments."""
    return " ".join(
        seg.get("text", "").strip() for seg in segments if seg.get("text", "").strip()
    )
