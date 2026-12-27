#!/usr/bin/env bash
# Writes a release's update files next to its downloads, and checks them.
# Usage: tools/release-files.sh <folder of downloads> <tag> <last Tauri tag>
# Needs `nsh` (run it from `native/`, with the release's version in `nsh.json`), `minisign`, `gh`, and:
#   NATIVE_KEY: the file of the native app's signing key
#   TAURI_SIGNING_PRIVATE_KEY, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: the Tauri app's
#   TAURI_PUBLIC_KEY: only for tests, instead of the one in `tools/tauri.pub`
set -euo pipefail
files=$(cd "$1" && pwd) tag=$2 last=$3
cd "$(dirname "$0")/.."
repo=https://github.com/kernoeb/secousse/releases/download
version=$(jq -r .version nsh.json)
mac=Secousse-$version-macos-aarch64.tar.gz
win=Secousse-$version-windows-x86_64.zip
apk=Secousse-$version-android-aarch64.apk
move=Secousse-from-tauri.exe
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT

# For the native app. It looks for `latest.json.sig` whatever the manifest's name.
nsh update-manifest "$files/$mac" "$files/$win" "$files/$apk" --key "$NATIVE_KEY" --base-url "$repo/$tag" -o "$work"
mv "$work/latest.json" "$files/native.json"
mv "$work/latest.json.sig" "$files/latest.json.sig"

# For the Tauri app, which has its own key.
public=${TAURI_PUBLIC_KEY:-$(cat tools/tauri.pub)}
base64 -d <<< "$public" > "$work/tauri.pub"
# `set -e` does not reach into `$(sign …)`, hence each `|| return`.
sign() { # the file; prints its signature
  bunx @tauri-apps/cli@2.12.4 signer sign "$files/$1" > /dev/null || return
  base64 -d < "$files/$1.sig" > "$work/sig" || return
  minisign -Vq -p "$work/tauri.pub" -x "$work/sig" -m "$files/$1" >&2 || return
  cat "$files/$1.sig"
  rm "$files/$1.sig"
}
mac_sig=$(sign "$mac")
move_sig=$(sign "$move")
jq -n --arg v "$version" --arg u "$repo/$tag/$mac" --arg s "$mac_sig" \
  '{version: $v, platforms: {"darwin-aarch64": {url: $u, signature: $s}}}' > "$files/macos-native.json"

# Macs older than the last Tauri version get that one first. Its own links
# follow the newest release, so they are tied to its tag here. Linux and the
# `.msi` have no entry: they stay on the Tauri app.
gh release download "$last" -R kernoeb/secousse -p latest.json -O "$work/tauri.json"
jq --arg v "$version" --arg last "$repo/$last" --arg u "$repo/$tag/$move" --arg s "$move_sig" '
  (.platforms | with_entries(select(.key | startswith("darwin-")) | .value.url |= "\($last)/\(split("/") | last)")) as $macs
  | {version: $v, platforms: ($macs + {"windows-x86_64-nsis": {url: $u, signature: $s}})}' "$work/tauri.json" > "$files/latest.json"
jq --arg last "$last" '{version: ($last | ltrimstr("v")), platforms: (.platforms | with_entries(select(.key | startswith("darwin-"))))}' \
  "$files/latest.json" > "$files/macos-tauri.json"

# Every link leads to a file of this release, or to one already public.
[ "$(jq '[.platforms | keys[] | select(startswith("darwin-"))] | length' "$files/latest.json")" -ge 2 ]
jq -r '.. | strings | select(startswith("https://"))' "$files"/*.json | sort -u | while read -r url; do
  case "$url" in
    "$repo/$tag/"*) [ -s "$files/${url##*/}" ] ;;
    *) curl -sfIL -o /dev/null "$url" ;;
  esac || { echo "::error::nothing at $url"; exit 1; }
  echo "ok: $url"
done
