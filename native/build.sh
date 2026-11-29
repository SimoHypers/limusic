#!/usr/bin/env bash
# Build the native app and run it. Linux and macOS. Needs Rust, a C toolchain and libmpv.
#   ./build.sh [--no-run]
set -euo pipefail
cd "$(dirname "$0")"
command -v cargo >/dev/null || { echo "error: cargo not found" >&2; exit 1; }
case "$(uname -s)" in
  Linux)
    pkg-config --exists mpv || { echo "error: libmpv dev package missing
  Debian/Ubuntu: sudo apt install build-essential pkg-config libmpv-dev libxkbcommon-dev libgl1-mesa-dev
  Fedora:        sudo dnf install gcc pkgconf mpv-libs-devel libxkbcommon-devel mesa-libGL-devel
  Arch:          sudo pacman -S base-devel mpv libxkbcommon mesa" >&2; exit 1; } ;;
  Darwin) export LIBRARY_PATH="$(brew --prefix)/lib:${LIBRARY_PATH:-}" ;;
  *) echo "error: on Windows use build.ps1" >&2; exit 1 ;;
esac
cargo build --release
[ "${1:-}" = "--no-run" ] || exec ./target/release/limusic-native
