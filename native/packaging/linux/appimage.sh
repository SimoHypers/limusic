#!/usr/bin/env bash
# Limusic's AppImage (native/DECISIONS.md D87): the app, its sign-in helper, AppRun, a
# .desktop file and an icon, and nothing else. No library goes in: it runs on the system's libmpv 2,
# WebKitGTK 4.1 and glibc (2.39 or newer, the build host's). A bundled library would come first on
# the search path under everything the system loads beside it, the regular app's KI-8 and KI-9.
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
ARCH="$(uname -m)"
RUNTIME_URL=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$ARCH
case "$ARCH" in
  x86_64) RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
  aarch64) RUNTIME_SHA256=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
  *) echo "no AppImage runtime pinned for $ARCH" >&2; exit 1 ;;
esac

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
runtime="${RUNTIME:-$work/runtime}"
[ -f "$runtime" ] || curl -fsSL --retry 3 -o "$runtime" "$RUNTIME_URL"
echo "$RUNTIME_SHA256  $runtime" | sha256sum -c --quiet -

app="$work/AppDir"
mkdir -p "$app/usr/bin"
install -m 755 "$BIN/limusic-native" "$BIN/limusic-login" "$app/usr/bin/"
# The runtime starts AppRun, which starts the app and, when the system cannot load it, says what
# is missing (D121). The newest glibc symbol version the binary asks for is what the system needs.
glibc="$(grep -aoE 'GLIBC_2\.[0-9]+(\.[0-9]+)?' "$BIN/limusic-native" | cut -d_ -f2 | sort -Vu | tail -n 1)"
[ -n "$glibc" ] || { echo "no glibc version found in limusic-native" >&2; exit 1; }
sed "s/@GLIBC@/$glibc/" "$HERE/AppRun" > "$app/AppRun"
chmod 755 "$app/AppRun"
# For AppRun's second try, on a system whose mpv is Homebrew's: a link, dangling anywhere else.
mkdir -p "$app/usr/lib/homebrew"
ln -s /home/linuxbrew/.linuxbrew/lib/libmpv.so.2 "$app/usr/lib/homebrew/"
cp "$HERE/limusic-native.desktop" "$app/"
cp "$HERE/../../../assets/icons/128x128@2x.png" "$app/limusic-native.png"
ln -s limusic-native.png "$app/.DirIcon"

mksquashfs "$app" "$work/fs" -root-owned -noappend -comp zstd -no-progress >/dev/null
cat "$runtime" "$work/fs" > "$OUT"
chmod 755 "$OUT"

# What the updater and a user run: the image must hold the app where AppRun points.
unsquashfs -o "$(stat -c %s "$runtime")" -l "$OUT" | grep -x 'squashfs-root/usr/bin/limusic-native' >/dev/null \
  || { echo "the AppImage holds no usr/bin/limusic-native" >&2; exit 1; }
echo "$OUT: $(du -h "$OUT" | cut -f1)"
