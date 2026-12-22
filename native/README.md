# Secousse native (prototype)

A native macOS version of Secousse built with [NSH](https://nsh.dev), with no web view. The player uses AVFoundation's sample buffer renderer, fed by its own MPEG-TS and fMP4 demuxer.

## Run

```sh
cargo run --release
```

## Downloads

A push whose commit message holds `[package]` builds the macOS `.dmg` and the Windows installer on GitHub (`[macos]`: the `.dmg` alone). They stay on the run's page for 90 days and are not released. The workflow only runs when the push changes `native/` or the workflow itself.

## Logs

The app logs at info level (`RUST_LOG` overrides it) to stderr and to `~/Library/Logs/com.kernoeb.secousse/secousse.log`. At 5 MB the file becomes `secousse.old.log` and a new one starts. With `SECOUSSE_DATA_DIR`, the log goes to its `logs` folder.

## Tests

```sh
cargo test --release --lib
```

The UI tests (`*.test.tsx`) open the real app, which reads and saves its preferences. Point it at a scratch folder so your own stay as they are:

```sh
SECOUSSE_DATA_DIR=/tmp/secousse-test nsh test --target macos --release chat.test.tsx
```

`SECOUSSE_DATA_DIR` replaces the data folder (`prefs.json`, `device_id`) and also keeps the app away from the keychain: it starts logged out and a login is not saved. `nsh test` passes the variable on to the app, headless or with `--target`.

`SECOUSSE_REPLAY=<playlist URL>` plays that media playlist instead of the channel's, for example a recorded ad served from this computer.
