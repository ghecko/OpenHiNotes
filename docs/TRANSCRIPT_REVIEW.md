# Review with AI

Speech recognition writes the terms it does not know as ordinary words that
sound alike: "Kestral" for Kestrel, "vox up" for VoxHub. Some transcription
models can be given your vocabulary beforehand (VoxHub `context_bias`); most
cannot. The review is the other way round: once the transcript exists, the
language model reads it and says where a term of your
[vocabulary](../README.md) was meant.

## What it does, and what it cannot do

- **Vocabulary terms are put back.** The model points at words and names a
  term; the server makes the replacement itself, and only when the words are
  in the passage and the term is in the vocabulary (with the vocabulary's own
  spelling). The model never rewrites the transcript: whatever it answers, the
  result is the transcript with some words replaced by vocabulary terms.
- **Other words are only suggested.** When a word is clearly a recognition
  error but no vocabulary term fits, the review lists it. Nothing changes
  until you apply it; "Apply and remember" also adds it to the vocabulary, so
  that the next review knows the term. When the proposal is not the right
  word, **Edit** lets you type what should stand there before applying (the
  list keeps what the review proposed). **Dismiss all** puts aside the
  suggestions still waiting; what you applied stays applied, and a dismissed
  suggestion can be shown and reopened.
- **Everything can be undone**, one correction at a time (everywhere it was
  made) or all at once. A passage you edited after the review is left as you
  wrote it.
- **Hide details** puts the lists out of sight for that transcription (in
  this browser) and undoes nothing; the summary line stays.
- Word timings are kept, as for any edit of a transcript.

The first reviews find little: they can only put back what the vocabulary
holds. Each correction you remember makes the next ones better.

## Using it

An admin turns it on in **Administration → Features → Review with AI**. It is
off by default: each review is language model time (one call for about four
minutes of speech, with the model configured in **API Settings**).

With a model that reasons before it answers, set **Thinking control** in
**API Settings** (LLM generation): the review then asks for as little
thinking as that control allows, none if it can, whatever level summaries
and the chat use. **Thinking level for Review with AI**, next to it, asks for
another level. Without a thinking control the model thinks for every call.
The review still works, it asks again without its own token limit when the
model spends it on reasoning, but it takes much longer.

Then, for anyone who can edit a transcription:

- when asking for a transcription, tick **Review with AI after
  transcription** (unticked by default). An automatic summary then waits for
  the reviewed text;
- or, on a transcript, press **Review with AI**.

The same page shows whether the speech model used the vocabulary it was sent
("Send the vocabulary to VoxHub" in API Settings): a model that can take it
needs no review for these terms.

Correcting by hand feeds the vocabulary too: select words in a transcript
(drag, or double click) to replace them, there or everywhere, with **Remember
for next time**.

## API

| | |
|---|---|
| `POST /api/transcriptions/queue` with `review=true` | Review once the transcript is there |
| `POST /api/transcriptions/{id}/review` | Start a review (202); poll the transcription for `review_status` and `review` |
| `PATCH /api/transcriptions/{id}/review/corrections/{n}` `{"undone": true}` | Take one correction back, or make it again |
| `PATCH /api/transcriptions/{id}/review/suggestions/{n}` `{"state": "applied"}` | Apply, dismiss (`dismissed`) or reopen (`open`) a suggestion |
| `PATCH /api/transcriptions/{id}/review/suggestions/{n}` `{"to": "the right words"}` | Put your own words in place of the proposal (with `state` in the same request to apply at once). The review's proposal is kept as `proposed` |
| `POST /api/transcriptions/{id}/review/suggestions/dismiss` | Dismiss every suggestion still open; nothing is undone |
| `POST /api/transcriptions/{id}/review/undo` | Take back everything the review changed |

`review_status` is `pending`, `running`, `completed` or `failed`; `review`
holds the corrections (`from`, `to`, the segments, `undone`), the suggestions
and, when something went wrong, `error`.
