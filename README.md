# Secousse

An open-source alternative Twitch desktop client for macOS, Windows and Linux. It is a native app written in Rust with [NSH](https://nsh.dev), with no web view.

*Secousse* is French for "twitch" (as in a sudden movement).

![Secousse Screenshot](screenshot.png)

## Download

Get the latest version from the [releases page](https://github.com/kernoeb/secousse/releases/latest).

| System | File | Needs |
|---|---|---|
| macOS | `.dmg` | macOS 14 or later, Apple Silicon |
| Windows | `-setup.exe` | Windows 10 or 11, 64-bit |
| Linux | `.deb` | Ubuntu 24.04 or later, or another system with GTK 4.14 and GStreamer 1.24 |

- **macOS:** the app is not notarized. If macOS blocks it, open System Settings > Privacy & Security and click Open Anyway.
- **Windows:** the installer is not signed. If SmartScreen appears, click More info, then Run anyway.
- **Linux:** install it with `sudo apt install ./<file>.deb`. This version is new and does not update itself yet.

### The earlier version

Up to 0.4.5, Secousse was built with Tauri. On macOS 14 or later with Apple Silicon, and on Windows with the `-setup.exe` version, it updates itself to the native app and keeps your login.

On an Intel Mac, an older macOS, or a Linux without the `.deb`, keep using [version 0.4.5](https://github.com/kernoeb/secousse/releases/tag/v0.4.5).

## Features

- **Live streams:** about 1 second behind live, with a choice of quality
- **Rewind:** go back in a live when the channel keeps its past broadcasts
- **Grid:** up to 4 streams at once, with the sound of the one you select
- **Pop-out windows:** move a stream to its own window, with its chat
- **Chat:** emotes from Twitch, 7TV, BTTV and FFZ, badges and replies
- **Login:** see the channels you follow and write in the chat
- **Browse and search:** find top live streams and channels
- **Languages:** English, French and Spanish

## How it works

- **Video:** our own MPEG-TS and fMP4 demuxer feeds the system's player: AVFoundation on macOS, `MediaPlayer` on Windows, GStreamer on Linux
- **Chat:** Twitch's IRC over a WebSocket
- **Data:** Twitch GQL for public data, the Helix API once you are logged in

## Development

You need [Rust](https://rustup.rs/). On Linux, install the packages listed in [`native/README.md`](native/README.md) first.

```bash
cd native
cargo run --release
```

| Folder | What it holds |
|---|---|
| `native/src` | the interface and the video player |
| `native/core` | Twitch, chat, emotes and login, without any interface |
| `src`, `src-tauri` | the earlier Tauri version |

Tests, logs and releases are explained in [`native/README.md`](native/README.md).

## Acknowledgments

This project is inspired by [Xtra](https://github.com/crackededed/Xtra), an excellent open-source Twitch client for Android. Thank you to the Xtra team for their work!

## License

MIT
