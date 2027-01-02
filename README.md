<p align="center">
  <img src="app/assets/icon-macos.png" width="128" height="128" alt="Secousse icon">
</p>

<h1 align="center">Secousse</h1>

<p align="center">A native Twitch client for macOS, Windows, Linux and Android.</p>

<p align="center">
  <a href="https://github.com/kernoeb/secousse/releases/latest"><img src="https://badgen.net/github/release/kernoeb/secousse" alt="Latest release"></a>
  <img src="docs/badges/platform.svg" alt="Platform: macOS, Windows, Linux and Android">
  <a href="https://rust-lang.org"><img src="docs/badges/rust.svg" alt="Built with Rust"></a>
  <a href="https://nsh.dev"><img src="docs/badges/nsh.svg" alt="Built with NSH"></a>
  <a href="LICENSE"><img src="docs/badges/licence.svg" alt="MIT licence"></a>
</p>

<p align="center">
  <img src="docs/screenshot.jpg" alt="Secousse playing a live: the followed channels on the left, the video in the middle and the chat on the right" width="900">
</p>

*Secousse* is French for "twitch", as in a sudden movement. It plays lives with your system's own video player, with no web browser inside.

## Features

- **Close to live**: about 1 second behind, with the quality adapted to your connection or picked by you
- **Rewind**: go back in a live when the channel keeps its past broadcasts
- **Past broadcasts**: watch a channel's VODs with their chat, even while it is offline
- **Grid**: up to 4 streams at once, with the sound of the one you select
- **Pop-out windows**: a stream in its own window, with its chat
- **Chat**: emotes from Twitch, 7TV, BTTV and FFZ, badges and replies
- **Your channels**: log in to see who is live among the channels you follow, and to write in the chat
- **Live notifications**: on macOS, Windows and Linux, know when a channel you follow goes live, even with the window closed: the app then stays in the system tray. Off by default, in the menu under your picture
- **English, French and Spanish**

**On Android**, one stream plays at a time, with its chat. Drag the video down to keep it in a corner while you browse, or leave the app to keep it in a small window over the others (Android 12 or later). There is no grid.

<p align="center">
  <img src="docs/screenshot-android.jpg" alt="Secousse on a phone: a live with its chat, and the list of lives with the video in a corner" width="900">
</p>

<p align="center">
  <img src="docs/screenshot-grid.jpg" alt="Secousse playing four lives in a grid, with the chat of the selected one" width="900">
</p>

## Performance

| What | Result |
|---|---|
| Behind the live, 1 stream | 0.8 to 1.1 s |
| Memory, 1 stream | about 130 MB, stable over 2 hours |
| Processor, 1 stream | about 1 to 2 % |
| Processor, 4 streams | about 8 % |

Memory and processor were measured on a Windows 11 PC with an Intel UHD 630, where the graphics card decodes the video. These are single runs, not a lab benchmark.

## Install

Download the latest version from [Releases](https://github.com/kernoeb/secousse/releases/latest).

| System | File | Needs |
|---|---|---|
| macOS | `.dmg` | Apple silicon, macOS 14 or later |
| Windows | `-setup.exe` | Windows 10 or 11, 64-bit |
| Linux | `.deb` | Ubuntu 24.04 or later, or another system with GTK 4.14 and GStreamer 1.24 |
| Android | `.apk` | Android 8 or later, 64-bit ARM |

**macOS:** the app is not notarised by Apple, so macOS blocks a downloaded copy. Move it to Applications, then run this once:

```sh
/usr/bin/xattr -dr com.apple.quarantine /Applications/Secousse.app
```

**Windows:** the installer is not signed. If SmartScreen appears, click More info, then Run anyway.

**Linux:** install it with `sudo apt install ./<file>.deb`, which also installs what it needs.

**Android:** open the `.apk` on your phone and allow the installation when asked. It is not on the Play Store, so Play Protect may offer to scan it.

The app updates itself on macOS and Windows. On Android, a button appears at the top when a new version is ready. On Linux, install the new `.deb` to update it.

### Coming from version 0.4

Secousse was built with Tauri up to 0.4.5. On Windows (`-setup.exe`) and on Apple silicon Macs with macOS 14 or later, that version updates itself to this one and keeps your login.

On an Intel Mac, an older macOS or another Linux, [version 0.4.5](https://github.com/kernoeb/secousse/releases/tag/v0.4.5) is the last one. Its code is at the tag [`v0.4.5`](https://github.com/kernoeb/secousse/tree/v0.4.5).

## Build from source

You need [Rust](https://rustup.rs/). On Linux, first install the packages listed in [`app/README.md`](app/README.md).

```sh
cd app
cargo run --release
```

[`app/README.md`](app/README.md) also explains the tests, the logs and the releases.

## Thanks

Secousse is inspired by [Xtra](https://github.com/crackededed/Xtra), an excellent open-source Twitch client for Android.

## Licence

Secousse is under the [MIT licence](LICENSE).

It is an unofficial project, not made, endorsed or supported by Twitch. Twitch is a trademark of its owner.
