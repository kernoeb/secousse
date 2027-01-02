# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What is this

Secousse is a native desktop Twitch client for macOS, Windows and Linux, written in Rust with [NSH](https://nsh.dev). No web view.

- `app/core`: Twitch, chat, emotes and login, without any interface.
- `app/src`: the interface and the player. Only `player/av.rs` (macOS), `player/wmf.rs` (Windows) and `player/gst.rs` (Linux) differ by system.
- `app/README.md`: how to build, test, log and release. Read it first.

App identifier: `com.kernoeb.secousse`, shared with the earlier Tauri app: changing it breaks the update from that app and the kept login.

**The Tauri app was removed after 0.4.5.** Comments that name its files (`VideoPlayer.tsx`, `styles.css`) refer to the tag `v0.4.5`. Never delete that tag or its release: older Macs are sent there first.

## Credentials

The OAuth token lives in the Keychain (through `/usr/bin/security`: an entry of our own would ask for the password after each update, whatever the certificate), Windows' credential manager or the desktop's Secret Service. `settings.bin` is the Tauri app's plaintext file: the token is taken out of it at the first start. Never log the token or `device_id`.

## Twitch API limits

**Two Twitch APIs** in `app/core/src/twitch.rs`:
- GQL (internal client ID, never authenticated): stream info, top streams, search, playback tokens, badges, watch reports. The endpoint is `https://gql.twitch.tv/gql` with **no trailing slash**: `/gql/` returns a `text/plain` 404, which reqwest reports as `error decoding response body`.
- Helix (our client ID and the OAuth token): self info, followed channels, follow status, Twitch emotes.

**GQL cannot be authenticated from this app.** Our client ID gives `400 The "Client-ID" header is invalid`, our token gives `401 The "Authorization" token is invalid`, on any operation. GQL only takes Twitch's own client IDs with tokens made for them. So:
- **Following and unfollowing cannot work.** The app shows the state, read through Helix.
- **Video is capped at 1080p.** An anonymous playback token carries `maximum_resolution: FULL_HD`, reason `AUTHZ_NOT_LOGGED_IN`. 1440p is also HEVC and needs `supported_codecs` on the usher URL, which changes nothing while the token is anonymous.

## Twitch behaviour

- **Prefetch segments:** `#EXT-X-TWITCH-PREFETCH:URL` announces segments still being encoded, sent as they are made. This is not standard LL-HLS. The same segment comes back later as a real `#EXTINF` with another URL and the same sequence number.
- **Formats:** segments are MPEG-TS or fMP4, depending on the channel.
- **Pre-roll ads:** requests without a known `device_id` get one, so it is kept on disk.
- **Rewind:** `stream.archiveVideo { id }` is the VOD recorded during the live. Subscriber-only VODs are refused.
- **Past broadcasts:** `user.videos(type: ARCHIVE)` lists them without a login. Nothing in the list says that a VOD is for subscribers: usher answers 403 when it is played. They play through the rewind code (`Ctx::recorded`, `player/vod.rs`).
- **Chat of a rewound stream:** `video.comments(contentOffsetSeconds:)` gives the VOD's chat, seconds after it was written, without a login. Page by offset: the cursor can be refused (`failed integrity check`). A position past the VOD's end is a `service error`. It has no reply links and no `/me`.
- **Your own messages never come back on IRC.** Twitch answers with a `USERSTATE`, or a `NOTICE` when it refuses the message. The app pairs it with what was sent (`pending_echo`).
- **An anonymous connection (`justinfan`) reads but cannot send:** Twitch drops its messages without a word, so the chat reconnects after a login.
- **Replies** start with `@parentlogin `, which is removed; the emote positions shift by as many code points.
- **Dispatch on the IRC command word,** never on `line.contains`: a message can quote `CLEARCHAT`.

## Releases

A `v1.2.3` tag builds a **draft** release. Publishing it updates everyone, so never publish without being asked. Each release must carry the update files listed in `app/README.md`: without them, updates stop.
