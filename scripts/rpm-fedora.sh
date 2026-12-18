#!/usr/bin/env bash
# Build the release rpm for VERSION in a Fedora 44 container (scripts/rpm-fedora.Containerfile),
# from this tree. Called by release.sh; runnable on its own to rebuild one by hand.
#
#   scripts/rpm-fedora.sh 1.5.0
#
# Why a container: releases are cut on CachyOS since 2026-11-26, and an rpm built there links its
# glibc 2.44 (cosh, sinh) and starts on no Fedora. Fedora 44 keeps the floor at 2.43.
#
# Leaves target/fedora/release/bundle/rpm/limusic-VERSION-*.rpm and, since the host has no `rpm`,
# target/fedora/rpm-requires.txt for release.sh's OpenSSL check. The first run builds the image
# and compiles everything (~20 min); the registry and target dir persist after that.
set -euo pipefail
VERSION="${1:?usage: scripts/rpm-fedora.sh VERSION}"
cd "$(git rev-parse --show-toplevel)"

# The keys are compiled in by build.rs. In a worktree the file is a link into the main checkout,
# so mount where it points.
keys="$(readlink -f src-tauri/lastfm.keys)"
[ -f "$keys" ] || { echo "ERROR: no src-tauri/lastfm.keys, the rpm would ship without Last.fm" >&2; exit 1; }

(cd ui && pnpm build)
podman build -q -t limusic-rpm-fedora -f scripts/rpm-fedora.Containerfile scripts >/dev/null
podman run --rm -v "$PWD:$PWD" -v "$keys:$keys:ro" -v limusic-rpm-cargo:/root/.cargo/registry \
  -w "$PWD" -e CARGO_TARGET_DIR="$PWD/target/fedora" \
  -e TAURI_SIGNING_PRIVATE_KEY -e TAURI_SIGNING_PRIVATE_KEY_PASSWORD \
  limusic-rpm-fedora bash -euo pipefail -c "
    cargo tauri build --bundles rpm --config '{\"build\":{\"beforeBuildCommand\":\"\"}}'
    rpm -qpR target/fedora/release/bundle/rpm/limusic-$VERSION-*.rpm > target/fedora/rpm-requires.txt"
