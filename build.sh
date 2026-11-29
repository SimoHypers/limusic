#!/usr/bin/env bash
# Build Limusic (release) and run it. Linux and macOS.
#   ./build.sh            build, then run
#   ./build.sh --no-run   build only
set -euo pipefail
cd "$(dirname "$0")"

die() { echo "error: $*" >&2; exit 1; }
for c in cargo node pnpm pkg-config; do
  command -v "$c" >/dev/null || die "'$c' not found. See docs/BUILD-PLATFORMS.md"
done

case "$(uname -s)" in
  Linux)
    for p in mpv webkit2gtk-4.1 gtk+-3.0; do
      pkg-config --exists "$p" || die "missing dev package for $p.
  Debian/Ubuntu: sudo apt install build-essential pkg-config libmpv-dev libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libssl-dev libdbus-1-dev
  Fedora:        sudo dnf install gcc gcc-c++ make pkgconf mpv-libs mpv-libs-devel webkit2gtk4.1-devel openssl-devel librsvg2-devel
  Arch:          sudo pacman -S base-devel mpv webkit2gtk-4.1 gtk3 librsvg openssl"
    done ;;
  Darwin)
    command -v brew >/dev/null || die "Homebrew is required for libmpv"
    [ -d "$(brew --prefix)/opt/mpv" ] || die "run: brew install mpv"
    export LIBRARY_PATH="$(brew --prefix)/lib:${LIBRARY_PATH:-}" ;;
  *) die "on Windows use build.ps1" ;;
esac

cargo tauri --version >/dev/null 2>&1 || cargo install tauri-cli --version "^2" --locked
(cd ui && pnpm install --frozen-lockfile)
# --no-bundle: just the binary, so no installer tooling or updater signing key is needed.
cargo tauri build --no-bundle

bin="$PWD/target/release/limusic-app"
echo "built: $bin"
[ "${1:-}" = "--no-run" ] || exec "$bin"
