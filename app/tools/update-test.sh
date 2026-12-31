#!/usr/bin/env bash
# An installed app updates itself, from a server on this machine. Opens the
# app's window: meant for CI. On macOS and on Windows (Git Bash).
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d)
port=8765
cp nsh.json "$work/nsh.json"
server=
trap 'cp "$work/nsh.json" nsh.json; [ -z "$server" ] || kill "$server"' EXIT

python=$(command -v python3 || command -v python)
nsh keygen "$work/key" >/dev/null
case "$(uname)" in
  Darwin) os=macos; sign=(--sign -); ext=tar.gz ;;
  *) os=windows; sign=(); ext=zip ;;
esac

build() { # version
  jq --arg v "$1" --arg k "$(cat "$work/key.pub")" --arg u "http://127.0.0.1:$port/native.json" \
    '.version = $v | .id += ".updatetest" | .updater = {url: $u, publicKey: $k}' "$work/nsh.json" > nsh.json
  nsh package --target "$os" ${sign[@]+"${sign[@]}"} -o "$work/$1"
  ls -l "$work/$1"
}
build 0.0.1
build 0.0.2

mkdir "$work/feed" "$work/new"
cp "$work"/0.0.2/*-0.0.2-*."$ext" "$work/feed/"
nsh update-manifest "$work"/feed/*."$ext" --key "$work/key.secret" --base-url "http://127.0.0.1:$port" -o "$work/feed"
mv "$work/feed/latest.json" "$work/feed/native.json"
ls -l "$work/feed"

if [ "$os" = macos ]; then
  app="$work/installed/Secousse.app"; exe="$app/Contents/MacOS/Secousse"
  mkdir "$work/installed"; ditto "$work/0.0.1/Secousse.app" "$app"
  tar -xzf "$work"/feed/*.tar.gz -C "$work/new"; new="$work/new/Secousse.app"
  export SECOUSSE_DATA_DIR="$work/data"
else
  setup=$(ls "$work"/0.0.1/*-setup.exe)
  "$setup" //VERYSILENT //SUPPRESSMSGBOXES //NORESTART
  app="$(cygpath -u "$LOCALAPPDATA")/Programs/Secousse"; exe="$app/Secousse.exe"
  "$python" -m zipfile -e "$work"/feed/*.zip "$work/new"; new=$(dirname "$(find "$work/new" -name Secousse.exe | head -1)")
  export SECOUSSE_DATA_DIR="$(cygpath -w "$work/data")"
fi
mkdir "$work/data"
log="$work/data/logs/secousse.log"
export SECOUSSE_MUTE=1

run() { # the line to wait for
  rm -f "$log"
  "$exe" >/dev/null 2>&1 &
  pid=$!
  for _ in $(seq 1 60); do grep -q "$1" "$log" 2>/dev/null && return; sleep 1; done
  echo "::error::never logged: $1"; grep -v device_id "$log" || true; exit 1
}
quit() {
  if [ "$os" = macos ]; then
    osascript -l JavaScript -e "ObjC.import('AppKit'); \$.NSRunningApplication.runningApplicationWithProcessIdentifier($pid).terminate" >/dev/null
  else
    taskkill //IM Secousse.exe >/dev/null
  fi
  for _ in $(seq 1 30); do kill -0 "$pid" 2>/dev/null || return 0; sleep 1; done
  echo "::error::did not quit"; exit 1
}
# Not in the archive: the installer's own files, and on Windows the program
# that was running, renamed until the next start's check deletes it.
is_new() { diff -rq -x 'unins*' -x '.nsh-updater-old-*' "$new" "$app"; }
updates() { grep -i 'updat' "$log" || true; }

"$python" -m http.server "$port" --bind 127.0.0.1 --directory "$work/feed" >/dev/null 2>&1 &
server=$!
sleep 2

echo '== a changed manifest is refused'
cp "$work/feed/native.json" "$work/good.json"
sed 's/0\.0\.2/0.0.3/' "$work/good.json" > "$work/feed/native.json"
run 'updater: check'
updates; quit
if is_new >/dev/null; then echo '::error::installed a changed manifest'; exit 1; fi

echo '== a good one installs as the app quits'
cp "$work/good.json" "$work/feed/native.json"
run 'installs when the app quits'
updates
if is_new >/dev/null; then echo '::error::replaced while it runs'; exit 1; fi
quit; sleep 3
is_new
[ "$os" = windows ] || codesign --verify --deep --strict "$app"

echo '== the new one starts, and finds nothing newer'
run 'Secousse started'
sleep 10; updates
kill -0 "$pid"
if grep -q 'downloading' "$log"; then echo '::error::updates to itself'; exit 1; fi
quit
is_new
if ls -A "$app" | grep '^\.nsh-updater-old-'; then echo '::error::the old program was never deleted'; exit 1; fi
echo '== passed'
