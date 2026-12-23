#!/usr/bin/env bash
# FFmpeg's libavfilter rebuilt with librubberband, and this runner's Homebrew libmpv pointed at it,
# so Reverb runs alongside Speed or Pitch on macOS (#944: Homebrew's ffmpeg has no `rubberband`
# filter, and mpv's own is no substitute). The regular app does the same in
# .github/workflows/macos-release.yml, whose comments give the why of every step; keep the two in
# step.
#
#   native/packaging/macos/lavfilter.sh <prefix>
#
# Builds into <prefix> unless an earlier build is there (native-macos.yml caches it by the formula's
# checksum), then edits Homebrew's libmpv and libavdevice to import it: the throwaway runner's keg,
# never a user's machine. bundle.sh then copies the rebuilt library into the app.
set -euo pipefail
[ $# = 1 ] || { echo "usage: $0 <prefix>" >&2; exit 2; }
PREFIX="$1"
BREW="$(brew --prefix)"
NEW="$PREFIX/lib/libavfilter.12.dylib"
BOTTLED="$BREW/opt/ffmpeg/lib/libavfilter.12.dylib"

if [ -f "$NEW" ]; then
  echo "libavfilter with rubberband: cached at $NEW"
else
  export PKG_CONFIG_PATH="$BREW/lib/pkgconfig"
  INFO="$(brew info --json=v2 ffmpeg)"
  URL="$(printf '%s' "$INFO" | jq -r '.formulae[0].urls.stable.url')"
  SHA="$(printf '%s' "$INFO" | jq -r '.formulae[0].urls.stable.checksum')"
  SHA="${SHA#sha256:}"
  [ -n "$URL" ] && [ "${#SHA}" -eq 64 ] \
    || { echo "::error::Homebrew's ffmpeg formula gave no stable url/checksum: url=$URL checksum=$SHA"; exit 1; }
  VERSION="$(basename "$URL")"
  VERSION="${VERSION#ffmpeg-}"
  VERSION="${VERSION%.tar.xz}"
  [[ "$VERSION" =~ ^[0-9]+(\.[0-9]+)+$ ]] || { echo "::error::cannot read an FFmpeg version from $URL"; exit 1; }
  # Rebuild only the version this runner links: the formula may be newer than the installed keg.
  INSTALLED="$(brew list --versions ffmpeg | awk '{print $2}')"
  INSTALLED="${INSTALLED%%_*}"
  [ "$INSTALLED" = "$VERSION" ] || {
    echo "::error::Homebrew has ffmpeg ${INSTALLED:-<none>} installed but the formula points at $VERSION"
    exit 1
  }
  echo "rebuilding libavfilter for FFmpeg $VERSION"
  src="$(mktemp -d)"
  curl -fsSL --retry 3 --max-time 300 -o "$src/ffmpeg.tar.xz" "$URL"
  printf '%s  %s\n' "$SHA" "$src/ffmpeg.tar.xz" | shasum -a 256 -c -
  tar -xf "$src/ffmpeg.tar.xz" -C "$src"
  (
    cd "$src/ffmpeg-$VERSION"
    ./configure --prefix="$PREFIX" \
      --disable-programs --disable-doc --disable-network --disable-autodetect \
      --disable-avdevice --enable-gpl --enable-pthreads --enable-librubberband \
      --enable-shared
    grep -q '^#define CONFIG_RUBBERBAND_FILTER 1' config_components.h \
      || { echo "::error::this FFmpeg configure has no rubberband filter"; exit 1; }
    make -j"$(sysctl -n hw.ncpu)"
    make install
  )
  rm -rf "$src"
fi

# The rebuilt library's own FFmpeg imports go to the bottle's copies, which carry the codecs.
[ -f "$NEW" ] || { echo "::error::no rebuilt libavfilter at $NEW"; exit 1; }
chmod u+w "$NEW"
for lib in libavutil libavcodec libavformat libswresample libswscale; do
  built="$(otool -L "$NEW" | awk 'NR > 1 {print $1}' | grep -E "/$lib\.[0-9]+\.dylib$" | head -1 || true)"
  [ -n "$built" ] || continue
  bottled="$(otool -L "$BOTTLED" | awk 'NR > 1 {print $1}' | grep -E "/$lib\.[0-9]+\.dylib$" | head -1 || true)"
  [ "$(basename "$built")" = "$(basename "$bottled")" ] || {
    echo "::error::the rebuilt libavfilter wants ${built##*/} and the bottle ships ${bottled##*/}: Homebrew moved to a new FFmpeg ABI"
    exit 1
  }
  install_name_tool -change "$built" "$BREW/opt/ffmpeg/lib/$(basename "$built")" "$NEW"
done
for ref in "$BREW/opt/mpv/lib/libmpv.2.dylib" "$BREW/opt/ffmpeg/lib/libavdevice.63.dylib"; do
  [ -f "$ref" ] || { echo "::error::no such library to repoint: $ref"; exit 1; }
  chmod u+w "$ref"
  otool -L "$ref" | awk 'NR > 1 {print $1}' | grep -E 'libavfilter\.12\.dylib$' | while read -r dep; do
    echo "${ref##*/}: $dep -> $NEW"
    install_name_tool -change "$dep" "$NEW" "$ref"
  done
done
otool -L "$BREW/opt/mpv/lib/libmpv.2.dylib" | grep -F "$NEW" >/dev/null \
  || { echo "::error::libmpv does not import the rebuilt libavfilter"; exit 1; }
