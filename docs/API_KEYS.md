# API Keys

## Overview

An API key lets an app that is not the browser act as one user: the desktop
dictation app, a script, a shortcut. The browser session token lasts 24 hours
and gives full access to the account; a key lasts until it is revoked (or
until the expiry chosen at creation) and can only do what its scopes allow.

Today there is one scope, `transcribe`: send audio, get the text back.
Nothing is stored on the server.

The app this was built for is in [`desktop/`](../desktop/README.md): a Windows
tray app that types what you dictate where your cursor is.

## Turning the feature on

API keys are off by default. An admin enables them in
**Administration > Features > API Keys**. The same switch is the kill switch:
turning it off refuses every existing key at once without deleting it.

## Creating a key

**Settings > API keys**: give the key a name ("Home PC"), choose an expiry,
create. The key is shown once. Copy it into the app that needs it; the server
only keeps its SHA-256 and cannot show it again.

A user can have up to 20 keys. Use one key per device: a lost laptop is then
one click to revoke, and "last used" tells which device is still active.

## Using a key

Send it like a session token:

```bash
# Check the key and see who it belongs to
curl -H "Authorization: Bearer ohn_..." https://your-host/api/api-keys/current

# Transcribe a recording (nothing is stored)
curl -H "Authorization: Bearer ohn_..." \
     -F "file=@dictation.wav" -F "diarize=false" \
     https://your-host/api/transcriptions/oneshot
```

`oneshot` also takes an optional `language` field (omit it or send `auto` to
detect the language) and answers with `text`, `segments`, `speakers`,
`language`, `duration` and `timings`.

For dictation, add `-F "align=false"`: with `diarize=false`, VoxHub then skips
word alignment, which only serves the timestamps, and the text comes back
sooner. `timings` gives the seconds spent on the request in total and, when
VoxHub reports them, in each of its stages (`queue` is the wait behind
another transcription).

A dictated text can then be checked against your vocabulary (Settings >
Vocabulary) by the LLM the server is configured with:

```bash
curl -H "Authorization: Bearer ohn_..." -H "Content-Type: application/json" \
     -d '{"text": "Je relance vox up."}' \
     https://your-host/api/transcriptions/oneshot/correct
```

It answers with `text` (the same text, with the misheard words replaced by
your terms), `changed`, `replacements` (each `from` and `to`), and `reason`,
which is `no_vocabulary` when you have no general vocabulary term (the LLM is
then not called). The LLM only says which words were misheard and for which
term: the server makes the replacement, and only with terms of your
vocabulary, so the answer never holds text written by the model. Nothing is
stored and the text is not logged. `502` means the LLM could not be reached,
took more than 30 seconds or did not answer in the expected form: keep your
text as it is.

## What a key can and cannot do

| Route | With a key |
|---|---|
| `POST /api/transcriptions/oneshot` | Accepted (scope `transcribe`) |
| `POST /api/transcriptions/oneshot/correct` | Accepted (scope `transcribe`) |
| `GET /api/api-keys/current` | Accepted (any valid key) |
| Everything else | `403 API keys are not accepted on this endpoint` |

A key cannot read or change transcriptions, collections, voice profiles or the
account, cannot list, create or revoke keys, and an admin's key is not an
admin session.

Errors an app should expect:

| Status | Detail | Meaning |
|---|---|---|
| 401 | `Invalid API key` | Unknown or revoked key |
| 401 | `API key expired` | Past its expiry |
| 403 | `API keys are disabled on this server` | The admin switch is off |
| 403 | `This API key does not have the '...' scope` | The key may not call this route |
| 403 | `User is inactive` | The owner's account was deactivated |

## For developers

Routes are closed to keys by default. `get_current_user` refuses any token
that starts with `ohn_`; a route accepts keys only when it depends on
`get_current_user_or_api_key("<scope>")` instead (`backend/app/dependencies.py`).

To open a route to keys:

1. Add the scope to `SCOPES` in `backend/app/services/api_keys.py` if it is new.
2. Switch the route's dependency to `get_current_user_or_api_key(scope)`.
3. Add the route to the list in
   `tests/test_api_keys.py::test_only_the_listed_routes_accept_an_api_key`.
   That test walks every route of the app and fails if one accepts keys
   without being listed.
