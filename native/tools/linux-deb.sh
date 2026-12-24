#!/usr/bin/env bash
# Corrects what the .deb of `nsh package` asks for: NSH lists a web engine we
# do not use, and does not know the player's GStreamer parts.
# Usage: tools/linux-deb.sh .nsh/out/secousse_*.deb
set -euo pipefail

deb=$1
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
needs=(
  "libgtk-4-1 (>= 4.14)"
  "libgstreamer1.0-0 (>= 1.24)" libgstreamer-plugins-base1.0-0 libgstreamer-gl1.0-0
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-gl gstreamer1.0-libav
  "gstreamer1.0-pipewire | gstreamer1.0-pulseaudio"
)
list=$(printf ', %s' "${needs[@]}")
dpkg-deb -R "$deb" "$work/deb"
# The "bad" plug-ins decode on the graphics card; without them the processor does.
sed -i "s/^Depends: .*/Depends: ${list:2}\nRecommends: gstreamer1.0-plugins-bad/" "$work/deb/DEBIAN/control"
dpkg-deb --root-owner-group -b "$work/deb" "$deb" >/dev/null
dpkg-deb -f "$deb" Depends Recommends
