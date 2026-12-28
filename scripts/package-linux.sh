#!/usr/bin/env bash
# Build and smoke-test native GNU/Linux packages. Options: [--pro] [--ui].
# Pro builds on Ubuntu 24.04 also need pkg-config and libssl-dev.
set -euo pipefail
cd "$(dirname "$0")/.."
umask 022
arch=$(uname -m)
case "$arch" in
    x86_64) deb_arch=amd64; sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    aarch64) deb_arch=arm64; sha=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
    *) echo "Unsupported architecture: $arch" >&2; exit 1 ;;
esac
test "$(dpkg --print-architecture)" = "$deb_arch"
target="$arch-unknown-linux-gnu"
source scripts/package-common.sh
trap 'rm -rf "$stage"' EXIT
name="$prefix-linux-$arch"
image="$name.AppImage"
deb="$prefix-linux-$deb_arch.deb"
rpm_file="$name.rpm"
runtime=runtime/linux-$arch
app="$stage/$name"
install -Dm755 "$binary" "$app/$exe"
install -m755 "$runtime/libpdfium.so" "$app/"
install -m644 assets/pdf-reader.png "$app/$id.png"
cp -R "$runtime/licenses" "$app/"
test -s "$app/licenses/BUILD_LICENSES/pdfium.txt"

# Keep private libraries next to the executable, outside the system library path.
root="$stage/deb"
mkdir -p "$root/DEBIAN" "$root/usr/bin" "$root/usr/lib" "$root/usr/share/applications"
cp -R "$app" "$root/usr/lib/$exe"
ln -s "../lib/$exe/$exe" "$root/usr/bin/$exe"
install -Dm644 assets/pdf-reader.svg "$root/usr/share/icons/hicolor/scalable/apps/$id.svg"
desktop="$root/usr/share/applications/$id.desktop"
cat > "$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=$product
GenericName=PDF Viewer
GenericName[zh_CN]=PDF 阅读器
Exec=$exe %F
Icon=$id
StartupWMClass=$id
Terminal=false
Categories=Office;Viewer;
MimeType=application/pdf;
EOF
desktop-file-validate "$desktop"
depends='libgtk-4-1 (>= 4.14), libc6 (>= 2.39), libgcc-s1, xdg-utils, cups-client'
rpm_requires=('gtk4 >= 4.14' 'glibc >= 2.39' xdg-utils /usr/bin/lp)
if [[ "$exe" == pdf-reader-pro ]]; then
    # native-tls uses the system OpenSSL. Credentials use /usr/bin/secret-tool.
    depends+=', libssl3t64, ca-certificates, libsecret-tools'
    rpm_requires+=('openssl-libs >= 3' ca-certificates /usr/bin/secret-tool)
fi
cat > "$root/DEBIAN/control" <<EOF
Package: $exe
Version: $version
Section: utils
Priority: optional
Architecture: $deb_arch
Maintainer: Hunlongyu <Hunlongyu@users.noreply.github.com>
Homepage: https://github.com/Hunlongyu/PDF-Reader
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: $depends
Description: Lightweight tabbed PDF viewer
 Read PDF documents with page thumbnails, outlines and full-text search.
EOF
dpkg-deb --root-owner-group --build "$root" "$stage/$deb"
test "$(dpkg-deb -f "$stage/$deb" Depends)" = "$depends"

# Use a private RPM tree and preserve the exact files shipped in the DEB.
READER_ROOT="$root" rpmbuild -bb --define "_topdir $stage/rpmbuild" \
    --define "reader_name $exe" --define "reader_id $id" \
    --define "reader_version $version" scripts/pdf-reader.spec
mv "$stage/rpmbuild/RPMS/$arch/$exe-$version-1.$arch.rpm" "$stage/$rpm_file"
rpm -K "$stage/$rpm_file"
test "$(rpm -qp --qf '%{NAME}-%{VERSION}-%{RELEASE}.%{ARCH}' "$stage/$rpm_file")" = "$exe-$version-1.$arch"
rpm -qp --requires "$stage/$rpm_file" > "$stage/requires"
for dep in "${rpm_requires[@]}"; do
    grep -Fx "$dep" "$stage/requires"
done
if [[ "$exe" == pdf-reader ]] && grep -E '^(openssl-libs |ca-certificates$|/usr/bin/secret-tool$)' "$stage/requires"; then
    echo 'Unexpected Pro dependency in Lite RPM' >&2
    exit 1
fi
mkdir "$stage/rpm"
(cd "$stage/rpm" && rpm2cpio "$stage/$rpm_file" | cpio -idm --no-absolute-filenames)
diff -r --no-dereference "$root/usr" "$stage/rpm/usr"

# AppImage type 2: a pinned static runtime followed by the AppDir SquashFS.
# The same private PDFium and host GTK/glibc dependencies apply to every format.
appdir="$stage/AppDir"
mkdir "$appdir"
cp -a "$root/usr" "$appdir/"
ln -s "usr/bin/$exe" "$appdir/AppRun"
ln -s "usr/share/applications/$id.desktop" "$appdir/$id.desktop"
ln -s "usr/share/icons/hicolor/scalable/apps/$id.svg" "$appdir/$id.svg"
ln -s "$id.svg" "$appdir/.DirIcon"
curl -fsSL --retry 3 "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$arch" -o "$stage/runtime"
echo "$sha  $stage/runtime" | sha256sum --check
curl -fsSL --retry 3 https://raw.githubusercontent.com/AppImage/type2-runtime/dd6cebedcbddde9c82f89b011e8e1d40b6e43868/LICENSE \
    -o "$appdir/usr/lib/$exe/licenses/type2-runtime.txt"
echo "aa154fc9070614bbe7921f89db11efd1dba7a1f3a41685958110e2230f9c0ca1  $appdir/usr/lib/$exe/licenses/type2-runtime.txt" | sha256sum --check
mksquashfs "$appdir" "$stage/payload" -noappend -all-root -no-progress -comp gzip
cat "$stage/runtime" "$stage/payload" > "$stage/$image"
chmod 755 "$stage/$image"
test "$("$stage/$image" --appimage-offset)" = "$(stat -c %s "$stage/runtime")"
(cd "$stage" && "./$image" --appimage-extract >/dev/null)
diff -r --no-dereference "$appdir" "$stage/squashfs-root"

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
smoke extracted "$stage/squashfs-root/AppRun" --handoff
APPIMAGE_EXTRACT_AND_RUN=1 smoke portable "$stage/$image"
dpkg-deb --extract "$stage/$deb" "$stage/installed"
smoke deb "$stage/installed/usr/bin/$exe" --handoff "$@"
smoke rpm "$stage/rpm/usr/bin/$exe" --handoff
mv "$stage/$image" "$stage/$deb" "$stage/$rpm_file" "$out/"
sha256sum "$out/$image" "$out/$deb" "$out/$rpm_file"
