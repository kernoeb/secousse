#!/bin/bash
# Packages the Android app, or runs it: `./package-android.sh run --device <serial>`.
#
# NSH has no setting for picture-in-picture, which Android wants declared on
# the app's screen. This gives NSH an SDK made of links to yours, whose aapt2
# adds that one attribute to the manifest.
set -euo pipefail
cd "$(dirname "$0")"

sdk="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
links="$PWD/target/android-sdk"
mkdir -p "$links/build-tools"
for item in "$sdk"/*; do
  [ "$(basename "$item")" = build-tools ] || ln -sfn "$item" "$links/$(basename "$item")"
done
for tools in "$sdk"/build-tools/*; do
  own="$links/build-tools/$(basename "$tools")"
  mkdir -p "$own"
  for item in "$tools"/*; do
    [ "$(basename "$item")" = aapt2 ] || ln -sfn "$item" "$own/$(basename "$item")"
  done
  cat > "$own/aapt2" <<WRAPPER
#!/bin/bash
set -euo pipefail
previous=
for argument in "\$@"; do
  if [ "\$previous" = --manifest ]; then
    perl -pi -e 's/(<activity android:name="com\.longbridge\.nsh\.AppActivity")(?! android:supportsPicture)/\$1 android:supportsPictureInPicture="true"/' "\$argument"
    grep -q supportsPictureInPicture "\$argument" || { echo "no NSH activity in the manifest" >&2; exit 1; }
  fi
  previous="\$argument"
done
exec "$tools/aapt2" "\$@"
WRAPPER
  chmod +x "$own/aapt2"
done

export ANDROID_HOME="$links" ANDROID_SDK_ROOT="$links"
if [ "${1:-}" = run ]; then
  exec "${NSH:-nsh}" run --target android "${@:2}"
fi
exec "${NSH:-nsh}" package --target android --abi arm64-v8a "$@"
