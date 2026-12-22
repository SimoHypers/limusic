#!/usr/bin/env bash
# Bakes today's community player-cipher registry into crates/core/cipher_configs.json, which is
# `include_str!`d into the app. Nothing needing a deciphered stream URL plays without a config for
# the current player.js. The tracked file is empty on purpose: the app refreshes the table from these
# registries when it runs, so this only covers a first run on a network that blocks
# raw.githubusercontent.com, which would otherwise skip every restricted track.
#
# Never fatal: the registries are third-party, and an empty table is no worse than none.
#
# CI only (native.yml, native-macos.yml). Run by hand it leaves the tracked file changed.
set -euo pipefail
cd "$(dirname "$0")/.."
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT
for url in \
  https://raw.githubusercontent.com/MetrolistGroup/faraday/master/registry/player_configs.json \
  https://raw.githubusercontent.com/ZemerTeam/zemer-cipher/master/library/src/main/assets/player_configs.json; do
  # Checked before it replaces anything: a 404 body or a half file would read as an empty table.
  if curl -fsSL --max-time 30 "$url" -o "$tmp" \
    && jq -e '(.players | objects | length) > 0' "$tmp" >/dev/null 2>&1; then
    cp "$tmp" crates/core/cipher_configs.json
    echo "baked $(jq '.players | length' "$tmp") player configs from $url"
    exit 0
  fi
  echo "::warning::player-cipher registry unusable: $url"
done
echo "::warning::no player-cipher registry reachable: shipping the empty table"
