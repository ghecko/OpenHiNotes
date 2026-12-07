<p align="center">
  <img src="frontend/public/logo-mark.png" alt="OpenHiNotes logo" width="96">
</p>

<h1 align="center">OpenHiNotes</h1>

<p align="center">
  <b>Meeting notes that stay on your own servers.</b><br>
  Transcribe what your HiDock recorded (or any audio file), see who said what,<br>
  get the minutes and ask questions, with speech and language models you host yourself.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue"></a>
  <img alt="Self-hosted with Docker Compose" src="https://img.shields.io/badge/self--hosted-Docker%20Compose-2496ED?logo=docker&logoColor=white">
  <img alt="Works with any OpenAI-compatible LLM" src="https://img.shields.io/badge/LLM-OpenAI--compatible-10b981">
  <img alt="HiDock H1, H1E, P1 and P1 Mini" src="https://img.shields.io/badge/HiDock-H1%20%C2%B7%20H1E%20%C2%B7%20P1%20%C2%B7%20P1%20Mini-6366f1">
</p>

<p align="center">
  <a href="#quick-start">Quick start</a> ·
  <a href="#features">Features</a> ·
  <a href="#dictation-app">Dictation app</a> ·
  <a href="#how-it-fits-together">Architecture</a> ·
  <a href="#documentation">Documentation</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/transcript-dark.png">
    <img src="docs/screenshots/transcript-light.png" width="900" alt="A meeting transcript in OpenHiNotes: speakers by name and colour, the audio player and the speaker timeline">
  </picture>
</p>

## Why OpenHiNotes

- 🔒 **Private by design.** Recordings, transcripts and summaries live in your own database. Speech-to-text runs on your [VoxHub](https://github.com/ghecko/VoxHub) server, and summaries come from any OpenAI-compatible endpoint, including a model on your own machine.
- 🗣️ **Who said what.** Speakers are told apart, coloured and renamed in one click. Record a voice sample once and people are named automatically in the next transcriptions.
- 📝 **From recording to minutes.** Plug in the HiDock, pick the recordings, and get a transcript and a summary built from one of 36 templates, or from your own prompt.
- 💬 **Ask instead of rereading.** Chat with one transcript or with a whole collection of them.
- 📖 **It learns your words.** Give it the names and the jargon the recognizer gets wrong, once.
- ⌨️ **Dictate anywhere.** A small desktop app types what you say into any window, through the same server.

## A quick tour

### Minutes in one click

Pick a template, or write the prompt yourself. Summaries are generated in the background and can be copied or exported.

<p align="center">
  <img src="docs/screenshots/summary.png" width="820" alt="A summary with decisions and a table of action items">
</p>

### Ask the transcript

Answers come from what was said, and you choose how much of the transcript the model sees.

<p align="center">
  <img src="docs/screenshots/chat.png" width="820" alt="A question about the meeting, answered from the transcript">
</p>

### A library, not a folder of files

Collections, search, pins and filters, with the recorder or the upload each recording came from.

<p align="center">
  <img src="docs/screenshots/library.png" width="820" alt="The list of transcriptions with their collection, source and status">
</p>

### Your vocabulary

Product names, people, acronyms: general terms or terms of one collection, with the ways they were misheard.

<p align="center">
  <img src="docs/screenshots/vocabulary.png" width="820" alt="The vocabulary of a collection: terms and how they were misheard">
</p>

<p align="center"><sub>The screenshots show invented demo data.</sub></p>

## Features

**Capture**

- **HiDock over WebUSB**: browse, download and manage the recordings of a HiDock H1, H1E, P1 or P1 Mini straight from the browser
- **Any audio**: upload a file, or record in the browser
- **Several recordings, one transcript**: combine the parts of a long meeting before transcribing
- **One-shot transcription**: transcribe a clip without saving anything

**Transcribe**

- **Your own speech-to-text**: the backend sends the audio to a [VoxHub](https://github.com/ghecko/VoxHub) server (OpenAI-compatible API), queued in the background with live progress
- **Speakers**: diarization with colour-coded speakers; rename, merge, reassign or split a segment
- **Voice fingerprinting**: a voice sample per user, and speakers are identified by name during transcription (fingerprints are encrypted at rest with AES-256-GCM, see [the guide](docs/VOICE_FINGERPRINTING.md))
- **Meetings and memos**: multi-speaker recordings get the full speaker view, single-voice memos a clean note
- **Player**: speaker timeline, playback speed, keyboard shortcuts, and the word being spoken highlighted in the transcript

**Correct**

- **Edit in place**: fix a segment, or find and replace across the transcript; word timings survive the edit
- **Vocabulary**: the right spelling of names and jargon, for all your transcriptions or for one collection; summaries and chat use it, and a correction can be saved to it from the transcript

**Understand**

- **Summary templates**: 36 built in (meetings, standups, sales calls, interviews, pentest debriefs, voice memos and more), admin templates, personal templates, or a one-off custom prompt
- **Automatic summaries**: ask for the summary when you queue the transcription
- **Chat**: ask about one transcript or a whole collection, with streamed answers and saved conversations
- **Any OpenAI-compatible LLM**, with a thinking level per request for reasoning models

**Organise and share**

- **Collections, pins, search and batch actions**
- **Sharing**: with users or groups, read or write
- **Export**: TXT, SRT, VTT, Markdown and DOCX
- **Notifications**: in the app, on the desktop, or by email when a transcription completes

**Run it your way**

- **Docker Compose** with PostgreSQL, a FastAPI backend and a React frontend, designed to sit behind the reverse proxy you already run (Caddy, Nginx, Traefik) on a shared Docker network
- **Accounts**: admin and user roles, registration controls (domain allowlist, admin approval), password reset by email, groups
- **SSO / OIDC**: any OpenID Connect provider (Google, Microsoft Entra ID, Keycloak, Okta, Auth0 and others), several at once
- **API keys** for apps outside the browser: per user, with an expiry, and limited to what their scope allows (see [docs/API_KEYS.md](docs/API_KEYS.md))
- **Light and dark themes**

## Dictation app

<p align="center">
  <img src="docs/screenshots/dictation.png" width="760" alt="The dictation window: ready, recording, transcribing, and the text typed">
</p>

Press a shortcut, speak, press again: the text is typed where your cursor is, in a terminal, a chat box or an editor. The audio is transcribed by your own OpenHiNotes server and nothing is stored there.

- Any microphone works, including a HiDock plugged in over USB
- A second shortcut with its own language, which can press Enter for you
- Puts the terms of your vocabulary back in the text, and erases the last dictation on request
- The API key is kept in the Windows Credential Manager

Installers for Windows (x64 and ARM64) are on the [Releases](https://github.com/ghecko/OpenHiNotes/releases) page; the Linux build is experimental. See [desktop/README.md](desktop/README.md).

## How it fits together

```mermaid
flowchart LR
    subgraph devices["Your devices"]
        hidock["HiDock recorder"]
        browser["Browser"]
        dictation["Dictation app"]
    end
    subgraph server["Your server (Docker Compose)"]
        proxy["Your reverse proxy<br/>Caddy / Nginx / Traefik"]
        frontend["Frontend<br/>React"]
        backend["Backend<br/>FastAPI"]
        db[("PostgreSQL")]
    end
    voxhub["VoxHub<br/>speech-to-text"]
    llm["LLM<br/>OpenAI-compatible"]

    hidock <-- WebUSB --> browser
    browser -- HTTPS --> proxy
    dictation -- "HTTPS + API key" --> proxy
    proxy --> frontend
    proxy -- "/api" --> backend
    backend --> db
    backend --> voxhub
    backend --> llm
```

OpenHiNotes does **not** bundle a reverse proxy. The `frontend` container joins an external Docker network (`proxy-net`) so your existing proxy can reach it by container name (`hinotes-frontend`). The `db` and `backend` containers are isolated on an internal network and are never exposed to the host.

## Quick start

> **Just want to try it out?** See [docs/STANDALONE_QUICKSTART.md](docs/STANDALONE_QUICKSTART.md) for a one-command setup with a bundled self-signed Caddy, no external reverse proxy needed.

The instructions below assume you already run a reverse proxy on your server (Caddy, Nginx, Traefik, etc.) and want to integrate OpenHiNotes into it.

### Prerequisites

- Docker and Docker Compose
- A [VoxHub](https://github.com/ghecko/VoxHub) server for transcription
- A reverse proxy (Caddy, Nginx, Traefik, etc.) serving HTTPS, **required for WebUSB**
- An external Docker network named `proxy-net` that your reverse proxy already uses

> **Why a separate reverse proxy?** WebUSB requires a secure context (HTTPS). OpenHiNotes is designed to sit behind whatever proxy you already run on your server, keeping the compose file simple and avoiding bundled certificate management.

### 1. Create the shared network (once per host)

```bash
docker network create proxy-net
```

### 2. Configure and start

```bash
git clone https://github.com/ghecko/OpenHiNotes.git
cd OpenHiNotes

cp .env.example .env
# Edit .env: at minimum set VOXHUB_API_URL, LLM_API_URL, and SITE_HOST

docker compose up -d --build
```

### 3. Point your reverse proxy at the frontend

The frontend container is named `hinotes-frontend` and listens on port 80. Example Caddy block:

```caddyfile
hinotes.yourdomain.com {
    handle /api/* {
        reverse_proxy backend:8000
    }
    handle {
        reverse_proxy hinotes-frontend:80
    }
}
```

> For Nginx or Traefik, route `/api/*` to the backend container on port 8000 and everything else to `hinotes-frontend:80`.

Open your configured domain in a browser. HTTPS is required for WebUSB to function.

Default admin credentials (override in `.env` before first startup):

| Field    | Default                    |
|----------|----------------------------|
| Email    | `admin@openhinotes.local`  |
| Password | `admin`                    |

## Production deployment

<details>
<summary><b>Step by step: server, environment, proxy, first login, SSO</b></summary>

### 1. Prepare the server

Any Linux host with Docker and Docker Compose installed. The server must be reachable on ports 80 and 443 via your reverse proxy.

### 2. Configure environment

```bash
cp .env.example .env
```

Fill in every variable, and pay special attention to the ones marked **required**:

| Variable | Required | Description |
|---|---|---|
| `SITE_HOST` | ✅ | Your domain name or IP (e.g. `hinotes.company.com`) |
| `SECRET_KEY` | ✅ | Random string for JWT signing. Generate with `python -c "import secrets; print(secrets.token_hex(32))"` |
| `POSTGRES_PASSWORD` | ✅ | Strong database password |
| `ADMIN_EMAIL` | ✅ | Initial admin account email |
| `ADMIN_PASSWORD` | ✅ | Initial admin password. Change it after first login |
| `VOXHUB_API_URL` | ✅ | URL of your VoxHub instance |
| `LLM_API_URL` | ✅ | OpenAI-compatible LLM endpoint |
| `LLM_API_KEY` | | API key if required by your LLM |
| `LLM_MODEL` | | Model name (default: `gpt-3.5-turbo`) |
| `VOICE_EMBEDDING_KEY` | | AES-256 key for voice fingerprinting encryption. Generate: `python -c "import os; print(os.urandom(32).hex())"` |
| `OIDC_ENCRYPTION_KEY` | | AES-256 key for OIDC client secret encryption. Generate: same command. Required if you use SSO. |
| `CORS_ORIGINS` | | Allowed CORS origins (default: `*`) |

> **Security note**: `VOICE_EMBEDDING_KEY` and `OIDC_ENCRYPTION_KEY` default to a derivation of `SECRET_KEY` if left empty. Set them explicitly in production so that rotating `SECRET_KEY` doesn't break encrypted data.

### 3. Configure your reverse proxy

Point your existing proxy at the `hinotes-frontend` container (port 80) for the UI and `backend` container (port 8000) for `/api/*`. Both are reachable via the shared `proxy-net` Docker network.

Example Caddy block for production:

```caddyfile
hinotes.company.com {
    handle /api/* {
        reverse_proxy backend:8000
    }
    handle {
        reverse_proxy hinotes-frontend:80
    }
}
```

If your proxy runs outside Docker, expose the frontend port in `docker-compose.yml` and proxy to `localhost:<port>` instead.

### 4. Launch

```bash
docker compose up -d --build
```

### 5. First login

1. Open `https://your-domain` in a browser.
2. Log in with `ADMIN_EMAIL` / `ADMIN_PASSWORD`.
3. **Change the admin password immediately** via your profile settings.
4. Configure any remaining settings (VoxHub model, LLM, registration policy) from **Administration → API Settings**.

### 6. Optional: SSO / OIDC

If you want users to sign in with Google, Microsoft, Keycloak, or another provider:

1. Set `OIDC_ENCRYPTION_KEY` in `.env` and restart.
2. Register an OIDC client with your provider (redirect URI: `https://your-domain/api/auth/oidc/{slug}/callback`).
3. Go to **Administration → SSO / OIDC → Add Provider**.

Full setup guide: [`docs/SSO_OIDC_SETUP.md`](docs/SSO_OIDC_SETUP.md)

</details>

## Configuration reference

All configuration is through environment variables. See [`.env.example`](.env.example) for defaults and comments.

<details>
<summary><b>Environment variables</b></summary>

| Variable | Description | Default |
|---|---|---|
| `SITE_HOST` | Domain/IP for Caddy TLS and Vite allowedHosts | `localhost` |
| `SECRET_KEY` | JWT signing key | `change-me-...` |
| `POSTGRES_PASSWORD` | PostgreSQL password | `postgres` |
| `ADMIN_EMAIL` | Initial admin email | `admin@openhinotes.local` |
| `ADMIN_PASSWORD` | Initial admin password | `admin` |
| `VOXHUB_API_URL` | VoxHub transcription API URL | `http://voxhub:8000` |
| `VOXHUB_MODEL` | Whisper model name | `large-v3` |
| `VOXHUB_JOB_MODE` | Enable async Job Mode (`true`/`false`) | `false` |
| `VOXHUB_FREE_AFTER_QUEUE` | Once the queue is empty, ask VoxHub to free its GPU memory (`POST /models/free`). Also an admin toggle | `false` |
| `VOXHUB_VAD_MODE` | VAD strategy: `silero`, `pyannote`, `hybrid`, `none` | `silero` |
| `VOXHUB_VERIFY_SSL` | SSL verification for VoxHub (`true`/`false`/path) | `true` |
| `LLM_API_URL` | OpenAI-compatible LLM endpoint | `http://host.docker.internal:11434/v1` |
| `LLM_API_KEY` | LLM API key | *(empty)* |
| `LLM_MODEL` | LLM model name | `gpt-3.5-turbo` |
| `LLM_VERIFY_SSL` | SSL verification for LLM (`true`/`false`/path) | `true` |
| `VOICE_EMBEDDING_KEY` | AES-256 key for voice embedding encryption | *(derived from SECRET_KEY)* |
| `VOICE_EMBEDDING_KEY_OLD` | Previous key during rotation only | *(empty)* |
| `SPEAKER_MATCH_THRESHOLD` | Cosine distance threshold for speaker matching (same voice ≈ 0.1-0.3, different people ≥ 0.35) | `0.3` |
| `OIDC_ENCRYPTION_KEY` | AES-256 key for OIDC client secret encryption | *(derived from SECRET_KEY)* |
| `CORS_ORIGINS` | Allowed CORS origins | `*` |

### SSL verification

The `*_VERIFY_SSL` settings accept:
- `"true"`: use the system CA store (default)
- `"false"`: disable verification (dev only, self-signed certs)
- A file path: use a custom CA bundle (e.g. `/etc/ssl/certs/ca-bundle.crt`)

</details>

## Supported devices

| Device         | Product IDs          |
|----------------|----------------------|
| HiDock H1      | `0xAF0C`             |
| HiDock H1E     | `0xAF0D`, `0xB00D`   |
| HiDock P1      | `0xAF0E`, `0xB00E`   |
| HiDock P1 Mini | `0xAF0F`             |

No HiDock? Uploads and browser recordings work without one.

## Documentation

| Guide | What it covers |
|---|---|
| [Standalone quick start](docs/STANDALONE_QUICKSTART.md) | Try it on one machine, with a bundled Caddy and a self-signed certificate |
| [SSO / OIDC setup](docs/SSO_OIDC_SETUP.md) | Sign-in with Google, Microsoft Entra ID, Keycloak and other providers |
| [Voice fingerprinting](docs/VOICE_FINGERPRINTING.md) | How speakers are identified by name, and how the fingerprints are protected |
| [API keys](docs/API_KEYS.md) | Keys for apps outside the browser, such as the dictation app |
| [Dictation app](desktop/README.md) | Install, settings and troubleshooting of the desktop app |
| [Roadmap](ROADMAP.md) | What is planned |

## Development

Run services locally without Docker:

```bash
# Backend
cd backend
python -m venv .venv && source .venv/bin/activate
pip install -r requirements.txt
# Set DATABASE_URL to a local PostgreSQL instance
uvicorn app.main:app --reload --port 8000

# Frontend
cd frontend
npm install
npm run dev
```

The Vite dev server proxies `/api` requests to `http://localhost:8000` automatically.

<details>
<summary><b>Project structure</b></summary>

```
OpenHiNotes/
├── backend/                  # Python FastAPI application
│   ├── app/
│   │   ├── models/           # SQLAlchemy ORM models
│   │   ├── schemas/          # Pydantic request/response schemas
│   │   ├── routers/          # API route handlers
│   │   ├── services/         # Business logic (auth, OIDC, transcription, LLM)
│   │   ├── main.py           # FastAPI app entry point
│   │   ├── config.py         # Settings from environment variables
│   │   ├── database.py       # Async SQLAlchemy setup
│   │   └── dependencies.py   # Auth dependencies
│   ├── alembic/              # Database migrations (auto-applied on startup)
│   ├── requirements.txt
│   └── Dockerfile
├── frontend/                 # React + Vite + TypeScript application
│   ├── src/
│   │   ├── api/              # Backend API client modules
│   │   ├── components/       # Reusable UI components
│   │   ├── pages/            # Route pages (including admin panel)
│   │   ├── store/            # Zustand state management
│   │   └── types/            # TypeScript type definitions
│   ├── package.json
│   └── Dockerfile
├── desktop/                  # Windows tray app: dictate anywhere (Rust + Tauri)
│   ├── src-tauri/            # Rust: microphone, API client, typing, tray icon
│   └── ui/                   # The small window and the settings form
├── docs/                     # Feature documentation
│   ├── API_KEYS.md           # API keys for desktop apps and scripts
│   ├── SSO_OIDC_SETUP.md     # SSO/OIDC provider setup guide
│   ├── STANDALONE_QUICKSTART.md
│   ├── VOICE_FINGERPRINTING.md
│   └── screenshots/          # The images of this README
├── docker-compose.yml        # Development orchestration
├── docker-compose.prod.yml   # Production orchestration
├── docker-compose.standalone.yml  # Standalone quick start (bundled Caddy)
├── Caddyfile                 # Dev reverse proxy (self-signed TLS)
├── Caddyfile.prod            # Production reverse proxy
└── .env.example              # Environment variable template
```

</details>

## Tech stack

| Layer | Technology |
|---|---|
| Frontend | React 18, Vite 5, TypeScript, Tailwind CSS 3, Zustand, React Router 6 |
| Backend | Python 3.11, FastAPI, SQLAlchemy 2 (async), Alembic, Pydantic v2 |
| Database | PostgreSQL 16 |
| Auth | JWT (python-jose), bcrypt (passlib), OIDC (authlib) |
| Encryption | AES-256-GCM (cryptography) |
| Device | WebUSB API (browser-native) |
| Transcription | [VoxHub](https://github.com/ghecko/VoxHub) (OpenAI-compatible) |
| Desktop app | Rust, Tauri 2 |
| Deployment | Docker Compose, Caddy 2 |

## Acknowledgments

This project is a full rewrite of [HiDock Next](https://github.com/HiDock/hidock-next), the original open-source web client for HiDock recording devices. The WebUSB protocol implementation and device communication layer are derived from that project. OpenHiNotes replaces the client-only architecture with a FastAPI backend, adds server-side transcription via [VoxHub](https://github.com/ghecko/VoxHub), authentication, SSO/OIDC, summary templates, voice fingerprinting, and LLM chat capabilities.

## License

[MIT](LICENSE)
