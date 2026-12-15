#!/usr/bin/env bash
# Limusic Native's AppImage (native/DECISIONS.md D87): the app, its sign-in helper, a .desktop file
# and an icon, and nothing else. No library goes in: it runs on the system's libmpv 2, WebKitGTK 4.1
# and glibc (2.39 or newer, the build host's). A bundled library would come first on the search
# path under everything the system loads beside it, the regular app's KI-8 and KI-9.
#
#   native/packaging/linux/appimage.sh <folder holding limusic-native and limusic-login> <out.AppImage>
#
# Needs mksquashfs (squashfs-tools). The runtime, the small program at the head of every AppImage
# that mounts the rest, is AppImage's type2-runtime, pinned by checksum. RUNTIME=<file> uses one
# already downloaded.
set -euo pipefail
[ $# = 2 ] || { echo "usage: $0 <bin folder> <out.AppImage>" >&2; exit 2; }
BIN="$1"
OUT="$2"
HERE="$(cd "$(dirname "$0")" && pwd)"
RUNTIME_URL=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
runtime="${RUNTIME:-$work/runtime}"
[ -f "$runtime" ] || curl -fsSL --retry 3 -o "$runtime" "$RUNTIME_URL"
echo "$RUNTIME_SHA256  $runtime" | sha256sum -c --quiet -

app="$work/AppDir"
mkdir -p "$app/usr/bin"
install -m 755 "$BIN/limusic-native" "$BIN/limusic-login" "$app/usr/bin/"
# The runtime starts AppRun. Through the link the app is still usr/bin/limusic-native to itself, so
# it finds limusic-login beside it.
ln -s usr/bin/limusic-native "$app/AppRun"
cp "$HERE/limusic-native.desktop" "$app/"
cp "$HERE/../../../src-tauri/icons/128x128@2x.png" "$app/limusic-native.png"
ln -s limusic-native.png "$app/.DirIcon"

mksquashfs "$app" "$work/fs" -root-owned -noappend -comp zstd -no-progress >/dev/null
cat "$runtime" "$work/fs" > "$OUT"
chmod 755 "$OUT"

# What the updater and a user run: the image must hold the app where AppRun points.
unsquashfs -o "$(stat -c %s "$runtime")" -l "$OUT" | grep -x 'squashfs-root/usr/bin/limusic-native' >/dev/null \
  || { echo "the AppImage holds no usr/bin/limusic-native" >&2; exit 1; }
echo "$OUT: $(du -h "$OUT" | cut -f1)"
