#!/usr/bin/env bash
# Limusic Beta as a .deb and an .rpm (native/DECISIONS.md D129), from the same two binaries as the
# AppImage. Neither bundles a library: each names what it loads, by package (dpkg-shlibdeps) or by
# soname (rpmbuild reads the ELF files), so the system's package manager brings libmpv 2, WebKitGTK
# 4.1 and a new enough glibc (2.39, the build host's). The binaries live in /usr/lib/limusic-native,
# where the app finds limusic-login beside itself, with /usr/bin/limusic-native linked to it. A
# package copy never updates itself (update.rs: no AppImage, nothing to swap); its banner opens the
# release page.
#
#   native/packaging/linux/packages.sh <folder holding limusic-native and limusic-login> <out folder>
#
# Writes <out>/limusic-native-x86_64.deb and .rpm. Needs dpkg-dev and rpm, and the libraries the
# binaries load installed as packages: dpkg-shlibdeps asks dpkg which package holds each one.
set -euo pipefail
[ $# = 2 ] || { echo "usage: $0 <bin folder> <out folder>" >&2; exit 2; }
BIN="$(cd "$1" && pwd)"
mkdir -p "$2"
OUT="$(cd "$2" && pwd)"
HERE="$(cd "$(dirname "$0")" && pwd)"
ICONS="$HERE/../../../src-tauri/icons"
VERSION="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$HERE/../../Cargo.toml" | head -n 1)"
# semver's prerelease hyphen is a tilde in both formats, which sorts it before the release:
# 2.0.0~beta.9 < 2.0.0~beta.10 < 2.0.0. A hyphen would be a Debian revision and is refused by rpm.
PV="${VERSION/-/\~}"
SUMMARY="Limusic Beta, the new Limusic"
ABOUT="A desktop YouTube Music client. This is the beta of its new native app, which shares its
profile with the classic Limusic and installs beside it."

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
root="$work/root"
install -Dm755 "$BIN/limusic-native" "$root/usr/lib/limusic-native/limusic-native"
install -Dm755 "$BIN/limusic-login" "$root/usr/lib/limusic-native/limusic-login"
mkdir -p "$root/usr/bin"
ln -s ../lib/limusic-native/limusic-native "$root/usr/bin/limusic-native"
install -Dm644 "$HERE/limusic-native.desktop" "$root/usr/share/applications/limusic-native.desktop"
for icon in 32:32x32 64:64x64 128:128x128 256:128x128@2x 512:icon; do
  install -Dm644 "$ICONS/${icon#*:}.png" "$root/usr/share/icons/hicolor/${icon%%:*}x${icon%%:*}/apps/limusic-native.png"
done

# Vulkan is opened at run time, so neither format finds it; without it wgpu falls back to GL (EGL,
# which WebKit brings), hence only recommended.

# .deb. dpkg-shlibdeps wants a debian/control to read, whatever it says.
mkdir -p "$work/debian" "$root/DEBIAN"
printf 'Source: limusic-native\n\nPackage: limusic-native\nArchitecture: amd64\n' > "$work/debian/control"
depends="$(cd "$work" && dpkg-shlibdeps -O \
  -eroot/usr/lib/limusic-native/limusic-native -eroot/usr/lib/limusic-native/limusic-login \
  | sed -n 's/^shlibs:Depends=//p')"
[ -n "$depends" ] || { echo "dpkg-shlibdeps found no dependencies" >&2; exit 1; }
cat > "$root/DEBIAN/control" <<EOF
Package: limusic-native
Version: $PV
Architecture: amd64
Maintainer: Limusic <https://github.com/SimoHypers/limusic/issues>
Installed-Size: $(du -sk --exclude=DEBIAN "$root" | cut -f1)
Depends: $depends
Recommends: libvulkan1
Section: sound
Priority: optional
Homepage: https://limusic.app
Description: $SUMMARY
$(printf '%s\n' "$ABOUT" | sed 's/^/ /')
EOF
dpkg-deb --root-owner-group -Zxz --build "$root" "$OUT/limusic-native-x86_64.deb" >/dev/null
rm -r "$root/DEBIAN"

# .rpm. Requires come from the ELF files (libmpv.so.2()(64bit), libc.so.6(GLIBC_2.39)(64bit), ...).
# The binaries are already stripped: no debuginfo package, no build-id links, no brp scripts.
cat > "$work/limusic-native.spec" <<EOF
Name: limusic-native
Version: $PV
Release: 1
Summary: $SUMMARY
License: GPL-3.0-or-later
URL: https://limusic.app
Recommends: libvulkan.so.1()(64bit)
%global debug_package %{nil}
%global _build_id_links none
%global __os_install_post %{nil}
%global _binary_payload w19.zstdio

%description
$ABOUT

%install
cp -a "$root/." "%{buildroot}/"

%files
/usr/bin/limusic-native
/usr/lib/limusic-native
/usr/share/applications/limusic-native.desktop
/usr/share/icons/hicolor/*/apps/limusic-native.png
EOF
rpmbuild --quiet -bb --target x86_64 --define "_topdir $work/rpm" "$work/limusic-native.spec"
mv "$work"/rpm/RPMS/x86_64/limusic-native-*.rpm "$OUT/limusic-native-x86_64.rpm"

# What a user installs: each holds the app where the launcher points, and asks for libmpv.
dpkg-deb -c "$OUT/limusic-native-x86_64.deb" | grep -E ' \./usr/lib/limusic-native/limusic-native$' >/dev/null \
  || { echo "the .deb holds no usr/lib/limusic-native/limusic-native" >&2; exit 1; }
dpkg-deb -f "$OUT/limusic-native-x86_64.deb" Depends | grep libmpv2 >/dev/null \
  || { echo "the .deb does not depend on libmpv2" >&2; exit 1; }
rpm -qlp "$OUT/limusic-native-x86_64.rpm" | grep -x /usr/lib/limusic-native/limusic-native >/dev/null \
  || { echo "the .rpm holds no /usr/lib/limusic-native/limusic-native" >&2; exit 1; }
rpm -qRp "$OUT/limusic-native-x86_64.rpm" | grep -x "libmpv.so.2()(64bit)" >/dev/null \
  || { echo "the .rpm does not require libmpv.so.2" >&2; exit 1; }
ls -l "$OUT"/limusic-native-x86_64.{deb,rpm}
