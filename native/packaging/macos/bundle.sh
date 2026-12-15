#!/usr/bin/env bash
# Limusic Native.app from a release build, with libmpv and everything it links inside, so it runs
# without Homebrew (native/DECISIONS.md D87). Writes the .dmg testers download and the .app.tar.gz
# the updater swaps in whole. The regular app is bundled the same way in
# .github/workflows/macos-release.yml: its comments give the why of every step and every guard here.
#
#   native/packaging/macos/bundle.sh <folder holding limusic-native and limusic-login> <out folder>
#
# Run lavfilter.sh first. Needs Homebrew's mpv and dylibbundler, and Xcode's command line tools.
# Writes <out>/Limusic-Native.dmg and <out>/Limusic-Native.app.tar.gz.
#
# The libraries inside are Homebrew's, built for the runner's macOS (macos-15), so that is the floor:
# LSMinimumSystemVersion in Info.plist moves with the runner.
#
# Runs under macOS's bash 3.2: no mapfile, no associative arrays.
set -euo pipefail
[ $# = 2 ] || { echo "usage: $0 <bin folder> <out folder>" >&2; exit 2; }
BIN="$(cd "$1" && pwd)"
OUT="$(mkdir -p "$2" && cd "$2" && pwd)"
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
BREW="$(brew --prefix)"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ROOT/native/Cargo.toml" | head -1)"
[ -n "$VERSION" ] || { echo "::error::no version in native/Cargo.toml"; exit 1; }

work="$(mktemp -d)"
APP="$work/Limusic Native.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN/limusic-native" "$BIN/limusic-login" "$APP/Contents/MacOS/"
cp "$ROOT/src-tauri/icons/icon.icns" "$APP/Contents/Resources/icon.icns"
sed "s/@VERSION@/$VERSION/g" "$HERE/Info.plist" > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"

# Every non-system library either binary links, copied into Frameworks with its install name
# rewritten. It asks on stdin when it cannot find one, and spins on EOF: the step's timeout ends it.
dylibbundler -cd -of -b \
  -x "$APP/Contents/MacOS/limusic-native" \
  -x "$APP/Contents/MacOS/limusic-login" \
  -d "$APP/Contents/Frameworks" \
  -p "@executable_path/../Frameworks" \
  -s "$BREW/lib" < /dev/null
echo "bundled $(ls "$APP/Contents/Frameworks" | wc -l | tr -d ' ') libraries"

# #944: the libavfilter that loads must be the rebuilt one, with every filter Reverb uses.
set -- "$APP"/Contents/Frameworks/libavfilter.12*.dylib
[ "$#" = 1 ] || { echo "::error::expected one bundled libavfilter, found $#: $*"; exit 1; }
LAVFILTER="$1"
cat > "$work/lavfi-probe.c" <<'C'
#include <dlfcn.h>
#include <stdio.h>
int main(int argc, char **argv)
{
    void *lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
        fprintf(stderr, "dlopen: %s\n", dlerror());
        return 1;
    }
    void *(*find)(const char *) = dlsym(lib, "avfilter_get_by_name");
    if (!find || !find(argv[2])) {
        fprintf(stderr, "libavfilter has no '%s' filter\n", argv[2]);
        return 1;
    }
    return 0;
}
C
# Inside Contents/MacOS, so the library's @executable_path imports resolve as they will in the app.
PROBE="$APP/Contents/MacOS/lavfi-probe"
clang -o "$PROBE" "$work/lavfi-probe.c"
for filter in rubberband asetrate aresample aeval volume aformat asplit afir lowpass \
             adelay amix alimiter asetpts amovie; do
  "$PROBE" "$LAVFILTER" "$filter" || { echo "::error::the bundled libavfilter has no '$filter' filter"; exit 1; }
done
rm -f "$PROBE"

# dylibbundler rewrites every LC_RPATH to the same prefix, and dyld refuses a Mach-O listing one
# twice ("duplicate LC_RPATH"): keep one of each.
rpaths() {
  otool -l "$1" 2>/dev/null \
    | awk '/LC_RPATH/{g=1} g&&/^[[:space:]]*path /{sub(/^[[:space:]]*path /, ""); sub(/ \(offset [0-9]+\)$/, ""); print; g=0}'
}
find "$APP" -type f -print0 | while IFS= read -r -d '' f; do
  rpaths "$f" | sort | uniq -c | while read -r n rp; do
    [ "$n" -gt 1 ] || continue
    echo "${f#"$APP"/}: dropping $((n - 1)) duplicate rpath(s) $rp"
    i=1
    while [ "$i" -lt "$n" ]; do
      install_name_tool -delete_rpath "$rp" "$f"
      i=$((i + 1))
    done
  done
done

# Ad-hoc signatures, inside out: every rewrite above broke the linker's, and arm64 macOS runs no
# unsigned code ("Killed: 9"). The helper and the libraries first, then the bundle that seals them.
find "$APP/Contents/Frameworks" -type f -print0 | xargs -0 codesign --force --sign -
codesign --force --sign - "$APP/Contents/MacOS/limusic-login"
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

# Guards, on the bundle as it ships. A duplicate rpath, or a library still linked from Homebrew or
# from the rebuild's folder, starts here and dies on every user's Mac.
DUPES="$(find "$APP" -type f -print0 | while IFS= read -r -d '' f; do
  rpaths "$f" | sort | uniq -d | sed "s|^|${f#"$APP"/} <- |" || echo "${f#"$APP"/} <- COULD NOT INSPECT"
done)"
[ -z "$DUPES" ] || { echo "::error::duplicate rpaths:"; echo "$DUPES"; exit 1; }
# Every import is the bundle's own or the system's.
LEAKS="$(find "$APP" -type f -print0 | while IFS= read -r -d '' f; do
  otool -L "$f" 2>/dev/null | tail -n +2 | awk '{print $1}' \
    | grep -v -E '^(@executable_path/|@loader_path/|@rpath/|/System/Library/|/usr/lib/)' \
    | sed "s|^|${f#"$APP"/} <- |" || true
done)"
[ -z "$LEAKS" ] || { echo "::error::the bundle links libraries outside itself:"; echo "$LEAKS"; exit 1; }

# The updater's archive, and the same bundle unpacked from it must still verify.
TAR="$OUT/Limusic-Native.app.tar.gz"
(cd "$work" && COPYFILE_DISABLE=1 tar -czf "$TAR" "Limusic Native.app")
mkdir "$work/roundtrip"
tar -xzf "$TAR" -C "$work/roundtrip"
codesign --verify --deep --strict "$work/roundtrip/Limusic Native.app"
test -x "$work/roundtrip/Limusic Native.app/Contents/MacOS/limusic-native"

# What testers download: the app beside a link to Applications.
mkdir "$work/dmg"
ditto "$APP" "$work/dmg/Limusic Native.app"
ln -s /Applications "$work/dmg/Applications"
hdiutil create -volname "Limusic Native" -srcfolder "$work/dmg" -ov -format UDZO "$OUT/Limusic-Native.dmg"
rm -rf "$work"
ls -l "$OUT"
