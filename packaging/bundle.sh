#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Makes packages from the release build, in target/release/bundle/. Run it through `make bundle`.
# The .deb needs only ar and tar. The .rpm needs rpmbuild, the AppImage appimagetool and the Arch
# package makepkg; a format whose tool is missing is skipped with a note (D-052).
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
release="${CARGO_TARGET_DIR:-$root/target}/release"
out="$release/bundle"
app_id=io.github.B4E5Y9S3.Linder
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
machine=$(uname -m)
[ -x "$release/linder" ] || { echo "no $release/linder; run: make bundle" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -rf "$out"
mkdir -p "$out"
skipped=()

# The files of an installation under /usr, shared by the .deb, .rpm and AppImage.
stage="$work/stage"
make -s install-files DESTDIR="$stage" PREFIX=/usr BIN="$release/linder" >/dev/null
strip "$stage/usr/bin/linder" 2>/dev/null || true

make_deb() {
    local arch
    case $machine in x86_64) arch=amd64 ;; aarch64) arch=arm64 ;; *) arch=$machine ;; esac
    local dir="$work/deb"
    mkdir -p "$dir/control"
    cat >"$dir/control/control" <<CONTROL
Package: linder
Version: $version
Architecture: $arch
Maintainer: Linder developers <noreply@github.com>
Installed-Size: $(du -sk "$stage" | cut -f1)
Depends: libgtk-4-1 (>= 4.14), gvfs
Recommends: poppler-utils, libgtk-4-media-gstreamer, gvfs-backends, gvfs-fuse
Section: utils
Priority: optional
Homepage: https://github.com/B4E5Y9S3/linder
Description: Miller-columns file manager inspired by the macOS Finder
CONTROL
    echo 2.0 >"$dir/debian-binary"
    tar --owner=0 --group=0 --numeric-owner -C "$dir/control" -czf "$dir/control.tar.gz" ./control
    tar --owner=0 --group=0 --numeric-owner -C "$stage" -czf "$dir/data.tar.gz" ./usr
    # The order of the members matters to dpkg.
    (cd "$dir" && ar rc "$out/linder_${version}_${arch}.deb" debian-binary control.tar.gz data.tar.gz)
}

make_rpm() {
    local top="$work/rpm"
    mkdir -p "$top/SPECS"
    cat >"$top/SPECS/linder.spec" <<SPEC
%global debug_package %{nil}
%global _build_id_links none
%global __os_install_post %{nil}
Name: linder
Version: ${version//-/_}
Release: 1
Summary: Miller-columns file manager inspired by the macOS Finder
License: GPL-3.0-or-later
URL: https://github.com/B4E5Y9S3/linder
AutoReqProv: no
Requires: gtk4 >= 4.14, gvfs

%description
A Miller-columns file manager for Linux, inspired by the macOS Finder.

%install
cp -a $stage/. %{buildroot}/

%files
/usr/bin/linder
/usr/share/applications/$app_id.desktop
/usr/share/dbus-1/services/$app_id.FileManager1.service
/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.linder.service
/usr/share/xdg-desktop-portal/portals/linder.portal
/usr/share/icons/hicolor/scalable/apps/$app_id.svg
/usr/share/linder
/usr/share/licenses/linder
SPEC
    rpmbuild --quiet -bb --define "_topdir $top" "$top/SPECS/linder.spec"
    cp "$top"/RPMS/*/*.rpm "$out/"
}

# The AppImage does not carry GTK: it needs GTK 4.14 or newer on the machine that runs it.
make_appimage() {
    local dir="$work/Linder.AppDir"
    cp -a "$stage" "$dir"
    ln -s usr/bin/linder "$dir/AppRun"
    cp "$dir/usr/share/applications/$app_id.desktop" "$dir/"
    cp "$dir/usr/share/icons/hicolor/scalable/apps/$app_id.svg" "$dir/"
    ARCH=$machine appimagetool --no-appstream "$dir" "$out/Linder-$version-$machine.AppImage" >"$work/appimage.log" 2>&1 ||
        { cat "$work/appimage.log" >&2; return 1; }
}

make_arch() {
    (cd "$release/arch" && PKGDEST="$out" BUILDDIR="$work/makepkg" makepkg --force --nodeps >"$work/makepkg.log" 2>&1) ||
        { cat "$work/makepkg.log" >&2; return 1; }
}

make_deb
if command -v rpmbuild >/dev/null; then make_rpm; else skipped+=("rpm: sudo pacman -S rpm-tools"); fi
if command -v appimagetool >/dev/null; then make_appimage; else skipped+=("AppImage: put appimagetool on your PATH (AUR: appimagetool-bin)"); fi
if ! command -v makepkg >/dev/null; then
    skipped+=("Arch package: makepkg is only on Arch")
elif [ "$(id -u)" = 0 ]; then
    skipped+=("Arch package: makepkg refuses to run as root")
else
    make_arch
fi

echo "Packages in $out:"
ls -1 "$out"
for note in "${skipped[@]:-}"; do [ -n "$note" ] && echo "Skipped $note"; done
exit 0
