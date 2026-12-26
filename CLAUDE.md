# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What is this

Secousse is a desktop Twitch client built with Tauri 2 (Rust backend + React 19/TypeScript frontend, Vite + Tailwind v4). It streams live video via HLS, connects to IRC chat with emotes from 4 sources (Twitch, 7TV, BTTV, FFZ), supports OAuth login for followed channels and chat, and offers a multi-stream grid (up to 4 tiles) plus detachable pop-out windows.

App identifier: `com.kernoeb.secousse`. Package manager: `bun`.

The native rewrite without a web view is in `native/` (see `native/README.md`).

Notes on the Tauri app load when you work in its folders. Read them for Twitch behaviour when you work in `native/`:
- `src/CLAUDE.md`: HLS playback and its loader, rewind, grid, emote cache, translations, dev tooling.
- `src-tauri/CLAUDE.md`: IRC chat, replies, OAuth, windows, AppKit threading, logging.

## Credentials

Credentials use Tauri's store plugin (`device_id`, `access_token` in `settings.bin`). That file is **plaintext JSON**, not encrypted — `cat` shows the token. Treat it as a secret on disk, and encrypt it before storing anything more sensitive than the current scoped OAuth token.

## Twitch API limits

**Two Twitch API sources** in `src-tauri/src/twitch.rs`:
- GQL API (internal client ID, always unauthenticated) — stream info, top streams, search, playback tokens, badges, spade analytics, and the follow/unfollow mutations. The endpoint is `https://gql.twitch.tv/gql` with **no trailing slash**: `/gql/` returns a `text/plain` 404, which surfaces from reqwest as the misleading `error decoding response body` because `res.json()` reports serde failures with that same message.
- Helix API (app client ID + OAuth token) — self info, followed channels, follow status, Twitch emotes.

**GQL cannot be authenticated from this app.** Checked against the live API, every combination is rejected: our app client ID gives `400 The "Client-ID" header is invalid`, and our OAuth token gives `401 The "Authorization" token is invalid` with either client ID, on any operation — even a read-only `{currentUser{login}}`. GQL accepts only Twitch's own first-party client IDs together with tokens minted for them, which is why `gql_headers()` sends no `Authorization`. Two consequences worth knowing before you touch either area:

- **`follow_user` and `unfollow_user` cannot work.** Both post a GQL mutation with `Authorization: OAuth <token>`, which is the combination that returns 401. `check_follow_status` goes through Helix and does work, so the UI can read follow state but not change it.
- **Video is capped at 1080p.** An anonymous playback token carries `maximum_resolution: FULL_HD` and says why: `maximum_resolution_reasons: {QUAD_HD: [AUTHZ_NOT_LOGGED_IN], ULTRA_HD: [AUTHZ_NOT_LOGGED_IN]}`. A logged-in twitch.tv session gets `ULTRA_HD`. 1440p needs a second thing too: `supported_codecs` including `h265` on the usher URL, because the 1440p rendition is HEVC (`hev1.1.2.L150.90`) and `get_usher_url` sends no `supported_codecs` at all. Adding that alone changes nothing while the token stays anonymous. The WebView itself is not the limit — `MediaSource.isTypeSupported` returns true for `hev1`/`hvc1` and false for AV1.

## Release workflow

GitHub Actions (`.github/workflows/release.yml`) uses `tauri-action`. The pipeline runs a serial `create-release` job that emits a `releaseId` consumed by the per-OS build matrix — this avoids the parallel-job race that otherwise creates duplicate draft releases. Don't refactor the matrix to create the release inline.
