# Secousse

A native version of Secousse for macOS, Windows and Linux, built with [NSH](https://nsh.dev), with no web view. Our own MPEG-TS and fMP4 demuxer feeds the system's player: AVFoundation, Windows' `MediaPlayer`, or GStreamer.

## Run

```sh
cargo run --release
```

### Linux

Needs GTK 4.14 and GStreamer 1.24 or later (Ubuntu 24.04). To build on Ubuntu:

```sh
sudo apt install build-essential clang libgtk-4-dev libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-gl gstreamer1.0-libav
```

The graphics card decodes the video where it can, else the processor. The log says which: `playing with vah264dec, Direct`. If the picture is wrong, `SECOUSSE_DECODER=avdec_h264` makes the processor decode.

The login is kept by the desktop's Secret Service (GNOME Keyring, KWallet). Without one, you log in again at each start.

## Picture in picture

A button of the player (macOS and Windows) sends the stream to a small window that stays above the other apps (`src/pip.rs`). It is our own window: macOS's picture-in-picture refuses an `AVSampleBufferDisplayLayer` (tested on macOS 15.8: `isPictureInPicturePossible` stays false). Linux has no button, as NSH cannot keep a window on top there.

## Downloads

A push whose commit message holds `[package]` builds the macOS `.dmg`, the Windows installer and the Linux `.deb` on GitHub (`[macos]`: the `.dmg` alone, `[linux]`: the `.deb` alone). They stay on the run's page for 90 days and are not released. The workflow only runs when the push changes `app/` or the workflow itself.

The update from the Tauri app has its own workflow, `migrate.yml`. It runs when a file of that update changes. Run it by hand after any other change that could break it, such as the packaging.

## Releases

A `v1.2.3` tag builds version 1.2.3 and puts it in a **draft** release (`.github/workflows/release.yml`). First set `version` in `app/nsh.json`, the only place that holds it, and commit: the workflow refuses a tag that differs from it. It must also be above the last Tauri one. Publishing the draft by hand is what updates people:

| File | Read by | Gives |
|---|---|---|
| `native.json`, `latest.json.sig` | the native app | the new version |
| `latest.json` | the Tauri app on Windows, and on Macs before 0.4.5 | the native app on Windows (`.exe` installs), 0.4.5 on a Mac |
| `macos-native.json` | the Tauri app 0.4.5 on Apple Silicon with macOS 14 | the native app |
| `macos-tauri.json` | the Tauri app 0.4.5 on other Macs | nothing newer than 0.4.5 |

- The Tauri app 0.4.5 must be published first: the workflow refuses to run without it.
- Linux and the Windows `.msi` have no entry, so they stay on the Tauri app.
- Every app reads the newest release: after the first native one, a release without these files stops the updates.
- Secrets: `NATIVE_UPDATE_KEY` (the key of `updater.publicKey`), and the Tauri app's two.

## The Tauri app's taskbar pin (Windows)

The two apps live in different folders, so a taskbar pin of the Tauri app would keep opening the old one. At each start, the app points such a pin at itself. `Secousse.exe --fix-pin` does only that, without a window: an installer must run it before it removes the Tauri app, whose uninstaller deletes the pins that open it.

## Logs

The app logs at info level (`RUST_LOG` overrides it) to stderr and to `~/Library/Logs/com.kernoeb.secousse/secousse.log` (Linux: `~/.local/share/com.kernoeb.secousse/logs/secousse.log`). At 5 MB the file becomes `secousse.old.log` and a new one starts. With `SECOUSSE_DATA_DIR`, the log goes to its `logs` folder.

## Tests

```sh
cargo test --release --lib
```

The UI tests (`*.test.tsx`) open the real app, which reads and saves its preferences. Point it at a scratch folder so your own stay as they are:

```sh
SECOUSSE_DATA_DIR=/tmp/secousse-test nsh test --target macos --release chat.test.tsx
```

`SECOUSSE_DATA_DIR` replaces the data folder (`prefs.json`, `watched.json`, `device_id`) and also keeps the app away from the keychain: it starts logged out and a login is not saved. `nsh test` passes the variable on to the app, headless or with `--target`.

A `demo.json` in that folder starts the app in demo mode, as in the README's pictures: a made-up account, with the channels, videos and chat of the file. `src/demo.rs` describes its fields.

`SECOUSSE_REPLAY=<playlist URL>` plays that media playlist instead of the channel's, for example a recorded ad served from this computer.

## Android

A first version: one stream at a time, with its chat. The interface is `src/phone.rs`, the player `src/player/android.rs` (`MediaCodec` on a `SurfaceView`, `AudioTrack` for the sound and the clock), and `src/android.rs` holds what the system must be asked for.

```sh
export ANDROID_NDK_HOME=~/Library/Android/sdk/ndk/<version>
./package-android.sh                          # .nsh/out/Secousse.apk
./package-android.sh run --device <serial>    # builds again on each change
```

- `package-android.sh` only adds picture-in-picture to the manifest, which NSH has no setting for. A plain `nsh package` works too, without it.
- Leaving the app while a stream plays keeps it in Android's small window (Android 12 and later). Dragged down, or with Back, the stream goes to a corner of the app over the lists.
- The login opens in a browser and nothing else, as other apps take Twitch's links. Android gives the app no network behind the browser: the login is checked once the app is back.
- The chat's emotes are drawn by `src/emote_view.rs`, on one clock of 30 beats a second: Android's own moving pictures redraw the whole screen at its full speed.
- Updates (`src/apk_update.rs`) come from the same `native.json` as on the desktops, and download at startup. A button in the top bar then opens Android's installer. NSH's own prompt is in English only.
- A release is signed with the keystore of the secrets `ANDROID_KEYSTORE` (base64) and `ANDROID_KEYSTORE_PASSWORD`. Android refuses an update signed with another key: losing it means that everyone must uninstall the app. A local build has Android's debug key, unless you add `--keystore <file> --key-alias secousse`.
- Missing: several streams on a tablet. The sound stops with the screen on purpose.
- Android can open the app twice in one process: nothing may live in a `static` that belongs to one screen.
