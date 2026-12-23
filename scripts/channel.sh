#!/usr/bin/env bash
# The app's update channel: the permanent `native` prerelease, whose latest.json every installed copy
# reads, and which the classic app (1.6) reads to be offered this app (native/DECISIONS.md D142).
#
#   scripts/channel.sh                         what the channel offers now, and the rollout
#   scripts/channel.sh publish 2.0.0           publish the draft of that version, then offer it
#   scripts/channel.sh rollout 25              offer it to 25% of the classic installs, every system
#   scripts/channel.sh rollout 0 windows       that system only: linux, windows or macos
#
# The rollout reaches classic installs only; this app's own copies get every version at once. It only
# moves people forward: turned down, it stops those who have not moved yet, and nobody goes back. It
# is kept when a new version is published, and a beta is never offered to a classic install outside
# its beta channel, whatever it says.
#
# Every change is public at once. LIMUSIC_DRY_RUN=1 prints what would be uploaded instead.
set -euo pipefail

REPO="SimoHypers/limusic"
declare -A KEYS=([linux]=linux-x86_64-appimage [windows]=windows-x86_64-nsis [macos]=darwin-aarch64-app)

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
die() { echo "$*" >&2; exit 1; }

show() { jq -r '"\(.version)", (.platforms | keys[] as $k | "  \($k)"), "rollout: \(.rollout // {} | tojson)"' "$1"; }

current() { gh release download native --repo "$REPO" -p latest.json -O "$work/now.json" --clobber; }

upload() {
  echo "--- the channel, after:"
  show "$work/latest.json"
  if [ -n "${LIMUSIC_DRY_RUN:-}" ]; then
    echo "(dry run: nothing uploaded)"
    return
  fi
  # --clobber deletes the old file before it sends the new one, and with none there nobody is offered
  # anything and this script cannot read the channel again.
  for _ in 1 2 3; do
    gh release upload native "$work/latest.json" --repo "$REPO" --clobber && return
    sleep 5
  done
  local kept="$PWD/channel-kept/latest.json"
  mkdir -p "${kept%/*}" && cp "$work/latest.json" "$kept"
  die "THE CHANNEL MAY BE EMPTY. Run until it works: gh release upload native $kept --repo $REPO --clobber"
}

publish() {
  local version="$1" tag=native-v"$1" kind=(--prerelease --latest=false) stable=
  if [[ "$version" != *-* ]]; then
    tag=v"$version" kind=(--prerelease=false --latest) stable=1
  fi
  [ "$(gh release view "$tag" --repo "$REPO" --json isDraft --jq .isDraft)" = true ] \
    || echo "note: $tag is already published; only the channel moves"
  gh release view "$tag" --repo "$REPO" --json body --jq .body | grep -q '^Replace this with the release notes' \
    && die "$tag still has the placeholder for its notes"
  gh release download "$tag" --repo "$REPO" -p native.json -O "$work/new.json"
  [ "$(jq -r .version "$work/new.json")" = "$version" ] || die "native.json is not $version's"
  if [ -n "$stable" ]; then
    # Latest's latest.json is what every classic install asks (native-release.yml).
    gh release download "$tag" --repo "$REPO" -p latest.json -O "$work/classic.json"
    [[ "$(jq -r .version "$work/classic.json")" == 1.* ]] || die "$tag's latest.json is not the classic app's"
  fi
  jq --slurpfile now "$work/now.json" '.rollout = ($now[0].rollout // {})' "$work/new.json" > "$work/latest.json"
  if [ -z "${LIMUSIC_DRY_RUN:-}" ]; then
    gh release edit "$tag" --repo "$REPO" --draft=false "${kind[@]}"
    # Published first: until then the manifest's links lead nowhere.
    jq -r '.platforms[].url' "$work/latest.json" | while read -r url; do
      curl -fsIL -o /dev/null "$url" || die "$url does not download; the channel was not moved"
    done
  fi
  upload
  [ -z "$stable" ] || [ -n "${LIMUSIC_DRY_RUN:-}" ] || classic_check
}

# GitHub's edge can keep the old redirect for a while, hence the query and the retries.
classic_check() {
  local v=
  for _ in 1 2 3 4 5 6; do
    v="$(curl -fsSL "https://github.com/$REPO/releases/latest/download/latest.json?t=$(date +%s)" | jq -r .version)" || v=
    [[ "$v" == 1.* ]] && { echo "classic installs are offered $v"; return; }
    sleep 10
  done
  die "releases/latest/download/latest.json says '$v', not the last classic version. Check the release is Latest and carries latest.json."
}

rollout() {
  local percent="$1" systems=(linux windows macos) s
  [[ "$percent" =~ ^[0-9]+$ ]] && [ "$percent" -le 100 ] || die "a percent, 0 to 100"
  [ $# = 1 ] || systems=("${@:2}")
  cp "$work/now.json" "$work/latest.json"
  for s in "${systems[@]}"; do
    [ -n "${KEYS[$s]:-}" ] || die "no system called $s: linux, windows or macos"
    jq --arg k "${KEYS[$s]}" --argjson p "$percent" '.rollout[$k] = $p' "$work/latest.json" > "$work/next.json"
    mv "$work/next.json" "$work/latest.json"
  done
  upload
}

case "${1:-}" in
  "" | show) current; show "$work/now.json" ;;
  publish) [ $# = 2 ] || die "usage: $0 publish <version>"; current; echo "--- the channel, before:"; show "$work/now.json"; publish "$2" ;;
  rollout) [ $# -ge 2 ] || die "usage: $0 rollout <percent> [linux|windows|macos ...]"; current; echo "--- the channel, before:"; show "$work/now.json"; rollout "${@:2}" ;;
  *) die "usage: $0 [show | publish <version> | rollout <percent> [system ...]]" ;;
esac
