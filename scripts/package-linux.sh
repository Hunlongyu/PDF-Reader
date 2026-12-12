#!/usr/bin/env bash
# Package the x86-64 GNU/Linux binary, then render a PDF from each extracted package.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 022
version=$(sed -n 's/^version = "\([0-9]*\.[0-9]*\.[0-9]*\)"$/\1/p' Cargo.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid package version" >&2; exit 1; }
[[ "$(dpkg --print-architecture)" == amd64 ]] || { echo "Requires an amd64 build host" >&2; exit 1; }
out="$PWD/dist/$version"
mkdir -p "$out"
stage=$(mktemp -d "$out/stage.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
id=org.hunlongyu.leafreader
name="PDF-Reader-$version-linux-x86_64"
archive="$name.tar.gz"
deb="PDF-Reader-$version-linux-amd64.deb"
rpm_file="$name.rpm"
runtime=runtime/linux-x86_64
app="$stage/$name"
install -Dm755 target/x86_64-unknown-linux-gnu/release/pdf-reader "$app/pdf-reader"
install -m755 "$runtime/libpdfium.so" "$app/"
install -m644 assets/pdf-reader.png "$app/$id.png"
cp -R "$runtime/licenses" "$app/"
test -s "$app/licenses/BUILD_LICENSES/pdfium.txt"
tar --owner=0 --group=0 --numeric-owner -czf "$stage/$archive" -C "$stage" "$name"

# Keep private libraries next to the executable, outside the system library path.
root="$stage/deb"
mkdir -p "$root/DEBIAN" "$root/usr/bin" "$root/usr/lib" "$root/usr/share/applications"
cp -R "$app" "$root/usr/lib/pdf-reader"
ln -s ../lib/pdf-reader/pdf-reader "$root/usr/bin/pdf-reader"
install -Dm644 assets/pdf-reader.svg "$root/usr/share/icons/hicolor/scalable/apps/$id.svg"
desktop="$root/usr/share/applications/$id.desktop"
cat > "$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=PDF Reader
GenericName=PDF Viewer
GenericName[zh_CN]=PDF 阅读器
Exec=pdf-reader %F
Icon=$id
StartupWMClass=$id
Terminal=false
Categories=Office;Viewer;
MimeType=application/pdf;
EOF
desktop-file-validate "$desktop"
cat > "$root/DEBIAN/control" <<EOF
Package: pdf-reader
Version: $version
Section: utils
Priority: optional
Architecture: amd64
Maintainer: Hunlongyu <Hunlongyu@users.noreply.github.com>
Homepage: https://github.com/Hunlongyu/PDF-Reader
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libgtk-4-1 (>= 4.14), libc6 (>= 2.39), libgcc-s1, xdg-utils
Description: Lightweight tabbed PDF viewer
 Read PDF documents with page thumbnails, outlines and full-text search.
EOF
dpkg-deb --root-owner-group --build "$root" "$stage/$deb"

# Use a private RPM tree and preserve the exact files shipped in the DEB.
READER_ROOT="$root" rpmbuild -bb --define "_topdir $stage/rpmbuild" \
    --define "reader_version $version" scripts/pdf-reader.spec
mv "$stage/rpmbuild/RPMS/x86_64/pdf-reader-$version-1.x86_64.rpm" "$stage/$rpm_file"
rpm -K "$stage/$rpm_file"
test "$(rpm -qp --qf '%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}' "$stage/$rpm_file")" = "pdf-reader-$version-1.x86_64"
rpm -qp --requires "$stage/$rpm_file" > "$stage/requires"
for dep in 'gtk4 >= 4.14' 'glibc >= 2.39' xdg-utils; do
    grep -Fx "$dep" "$stage/requires"
done
mkdir "$stage/rpm"
(cd "$stage/rpm" && rpm2cpio "$stage/$rpm_file" | cpio -idm --no-absolute-filenames)
diff -r --no-dereference "$root/usr" "$stage/rpm/usr"

# Run GTK on its own display and session bus. Avoid reading or changing the
# developer's preferences, recent documents or desktop file associations.
smoke() (
    export HOME="$stage/home-$1"
    export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share"
    export XDG_CACHE_HOME="$HOME/.cache" XDG_RUNTIME_DIR="$HOME/run"
    mkdir -p -m700 "$XDG_RUNTIME_DIR"
    export GDK_BACKEND=x11 GSK_RENDERER=cairo GSETTINGS_BACKEND=memory GTK_A11Y=none
    xvfb-run -a dbus-run-session -- python3 scripts/smoke-reader.py "${@:2}"
)
mkdir "$stage/unpacked"
tar -xzf "$stage/$archive" -C "$stage/unpacked"
smoke tar "$stage/unpacked/$name/pdf-reader"
dpkg-deb --extract "$stage/$deb" "$stage/installed"
smoke deb "$stage/installed/usr/bin/pdf-reader" --handoff "$@"
smoke rpm "$stage/rpm/usr/bin/pdf-reader" --handoff
mv "$stage/$archive" "$stage/$deb" "$stage/$rpm_file" "$out/"
sha256sum "$out/$archive" "$out/$deb" "$out/$rpm_file"
