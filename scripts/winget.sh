#!/usr/bin/env bash
# Offers a published stable release to winget, Windows' own package manager: `winget install limusic`.
# It writes the three manifests winget wants, which point at the release's setup.exe, and opens the
# pull request on microsoft/winget-pkgs from the maintainer's fork. Installed copies go on updating
# themselves; winget reads the version they write to the registry, so the two agree.
#
#   LIMUSIC_DRY_RUN=1 scripts/winget.sh 2.0.1     only write the manifests, and say where
#   scripts/winget.sh 2.0.1                       open the pull request: public at once
#
# Run it after scripts/channel.sh publish. Betas are refused: winget would give them to everyone.
# Microsoft's bot asks for its contributor licence agreement once, on the first pull request.
set -euo pipefail

REPO="SimoHypers/limusic"
UPSTREAM="microsoft/winget-pkgs"
ID="SimoHypers.Limusic"
SCHEMA=1.28.0
die() { echo "$*" >&2; exit 1; }

[ $# = 1 ] || die "usage: $0 <version>"
VERSION="$1"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "$VERSION is not a stable version"

setup="limusic_${VERSION}_x64-setup.exe"
release="$(gh release view "v$VERSION" --repo "$REPO" --json isDraft,isPrerelease,publishedAt,assets)"
[ "$(jq -r .isDraft <<<"$release")" = false ] || die "v$VERSION is still a draft"
[ "$(jq -r .isPrerelease <<<"$release")" = false ] || die "v$VERSION is marked a prerelease"
# GitHub's own checksum of the file it serves.
sha="$(jq -r --arg n "$setup" '.assets[] | select(.name == $n) | .digest // "" | ltrimstr("sha256:") | ascii_upcase' <<<"$release")"
[[ "$sha" =~ ^[0-9A-F]{64}$ ]] || die "no checksum for $setup in v$VERSION"

out="$(mktemp -d)"
path="manifests/${ID:0:1}"
path="${path,,}/${ID/.//}/$VERSION"
manifest() { # manifest <file suffix> <type>, the body on stdin
  {
    echo "# yaml-language-server: \$schema=https://aka.ms/winget-manifest.$2.$SCHEMA.schema.json"
    printf '\nPackageIdentifier: %s\nPackageVersion: %s\n' "$ID" "$VERSION"
    cat
    printf 'ManifestType: %s\nManifestVersion: %s\n' "$2" "$SCHEMA"
  } > "$out/$ID$1.yaml"
}

manifest "" version <<EOF
DefaultLocale: en-US
EOF

# ProductCode is the setup's uninstall key (UNINST_KEY in native/packaging/windows/installer.nsi):
# how winget knows an installed copy, whoever installed it.
manifest .installer installer <<EOF
InstallerType: nullsoft
Scope: user
InstallModes:
- interactive
- silent
UpgradeBehavior: install
Protocols:
- limusic
ProductCode: LimusicNative
ReleaseDate: $(jq -r '.publishedAt[:10]' <<<"$release")
Installers:
- Architecture: x64
  InstallerUrl: https://github.com/$REPO/releases/download/v$VERSION/$setup
  InstallerSha256: $sha
EOF

manifest .locale.en-US defaultLocale <<EOF
PackageLocale: en-US
Publisher: Limusic
PublisherUrl: https://limusic.app
PublisherSupportUrl: https://github.com/$REPO/issues
PackageName: Limusic
PackageUrl: https://limusic.app
License: GPL-3.0-or-later
LicenseUrl: https://github.com/$REPO/blob/master/LICENSE
ShortDescription: Desktop YouTube Music client
Description: Plays YouTube Music without a browser, with your library, synced lyrics, karaoke and listening together with friends. Unofficial, not affiliated with YouTube or Google.
Moniker: limusic
Tags:
- lyrics
- music
- music-player
- youtube-music
ReleaseNotesUrl: https://github.com/$REPO/releases/tag/v$VERSION
EOF

if [ -n "${LIMUSIC_DRY_RUN:-}" ]; then
  echo "$out ($path)"
  exit 0
fi

open="$(gh pr list --repo "$UPSTREAM" --state open --search "$ID $VERSION in:title" --json url --jq '.[0].url // ""')"
[ -z "$open" ] || die "already open: $open"
known="$(gh api "repos/$UPSTREAM/contents/${path%/*}" --jq '.[].name' 2>/dev/null)" || known=
! grep -qx "$VERSION" <<<"$known" || die "winget already has $VERSION"

me="$(gh api user --jq .login)"
fork="$me/${UPSTREAM#*/}"
gh repo view "$fork" >/dev/null 2>&1 || gh repo fork "$UPSTREAM" --clone=false --default-branch-only
# One commit on top of upstream's, made through the API: a clone of that repository is gigabytes.
gh api -X POST "repos/$fork/merge-upstream" -f branch=master >/dev/null
base="$(gh api "repos/$fork/git/ref/heads/master" --jq .object.sha)"
tree="$(for f in "$out"/*.yaml; do
  jq -n --arg p "$path/${f##*/}" --rawfile c "$f" '{path: $p, mode: "100644", type: "blob", content: $c}'
done | jq -s --arg base "$base" '{base_tree: $base, tree: .}' \
  | gh api -X POST "repos/$fork/git/trees" --input - --jq .sha)"
kind="New version"
[ -n "$known" ] || kind="New package"
title="$kind: $ID version $VERSION"
commit="$(gh api -X POST "repos/$fork/git/commits" -f message="$title" -f tree="$tree" -f "parents[]=$base" --jq .sha)"
# The branch may be there from a run that stopped before its pull request.
gh api -X POST "repos/$fork/git/refs" -f ref="refs/heads/limusic-$VERSION" -f sha="$commit" >/dev/null 2>&1 \
  || gh api -X PATCH "repos/$fork/git/refs/heads/limusic-$VERSION" -f sha="$commit" -F force=true >/dev/null
gh pr create --repo "$UPSTREAM" --base master --head "$me:limusic-$VERSION" --title "$title" \
  --body "Limusic $VERSION, a desktop YouTube Music client. Release notes: https://github.com/$REPO/releases/tag/v$VERSION"
