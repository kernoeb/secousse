# Secousse native (prototype)

A native macOS version of Secousse built with [NSH](https://nsh.dev), with no web view. The player uses AVFoundation's sample buffer renderer, fed by its own MPEG-TS and fMP4 demuxer.

## Run

```sh
SECOUSSE_CHANNEL=<login> cargo run --release
```

`SECOUSSE_CHANNELS=a,b,c,d` opens a grid of up to 4 channels (only the first has sound).

## Tests

```sh
cargo test --release --lib
```
