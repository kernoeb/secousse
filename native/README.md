# Secousse native (prototype)

A native macOS version of Secousse built with [NSH](https://nsh.dev), with no web view. The player uses AVFoundation's sample buffer renderer, fed by its own MPEG-TS and fMP4 demuxer.

## Run

```sh
SECOUSSE_VO=sbuf cargo run --release
```

`SECOUSSE_CHANNELS=a,b,c,d` opens a grid of up to 4 channels (only the first has sound).

The other players (`SECOUSSE_VO=avplayer`, and mpv by default) are earlier experiments and will be removed. mpv needs libmpv from Homebrew, or a build in `vendor/mpv`.

## Tests

```sh
cargo test --release --lib
```
