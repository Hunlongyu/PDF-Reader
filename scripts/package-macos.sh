#!/usr/bin/env bash
# Package one native build as a drag-to-install DMG and a portable ZIP.
set -euo pipefail
cd "$(dirname "$0")/.."
arch=$(uname -m)
case "$arch" in
    arm64) target=aarch64-apple-darwin ;;
    x86_64) target=x86_64-apple-darwin ;;
    *) echo "Unsupported Mac architecture: $arch" >&2; exit 1 ;;
esac
version=$(sed -n 's/^version = "\([0-9]*\.[0-9]*\.[0-9]*\)"$/\1/p' Cargo.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid package version" >&2; exit 1; }
out="$PWD/dist/$version"
mkdir -p "$out"
stage=$(mktemp -d "$out/stage.XXXXXXXX")
mount="$stage/volume"
mounted=false
cleanup() {
    if "$mounted"; then
        hdiutil detach "$mount" -quiet || return
    fi
    rm -rf "$stage"
}
trap cleanup EXIT
app="$stage/image/PDF Reader.app"
contents="$app/Contents"
bin="$contents/MacOS/pdf-reader"
lib="$contents/Frameworks/libpdfium.dylib"
resources="$contents/Resources"
mkdir -p "$contents/MacOS" "$contents/Frameworks" "$resources"
cp "target/$target/release/pdf-reader" "$bin"
cp runtime/macos/libpdfium.dylib "$lib"
cp -R runtime/macos/licenses "$resources/"
test -s "$resources/licenses/BUILD_LICENSES/pdfium.txt"
for file in "$bin" "$lib"; do
    chmod 755 "$file"
    file "$file"
    test "$(lipo -archs "$file")" = "$arch"
done

icons="$stage/Reader.iconset"
mkdir "$icons"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" assets/pdf-reader.png --out "$icons/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" assets/pdf-reader.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$resources/Reader.icns"
python3 - "$contents/Info.plist" "$version" <<'PY'
import plistlib
import sys

with open(sys.argv[1], "wb") as stream:
    plistlib.dump({
        "CFBundleIdentifier": "org.hunlongyu.leafreader",
        "CFBundleDisplayName": "PDF Reader",
        "CFBundleName": "PDF Reader",
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": "pdf-reader",
        "CFBundleIconFile": "Reader.icns",
        "CFBundleShortVersionString": sys.argv[2],
        "CFBundleVersion": sys.argv[2],
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleDevelopmentRegion": "en",
        "CFBundleLocalizations": ["en", "zh-Hans"],
        "LSMinimumSystemVersion": "14.0",
        "LSApplicationCategoryType": "public.app-category.productivity",
        "NSHighResolutionCapable": True,
        "NSPrincipalClass": "NSApplication",
        "CFBundleDocumentTypes": [{
            "CFBundleTypeName": "PDF Document",
            "CFBundleTypeRole": "Viewer",
            "LSHandlerRank": "Alternate",
            "LSItemContentTypes": ["com.adobe.pdf"],
        }],
    }, stream)
PY
plutil -lint "$contents/Info.plist"
codesign --force --sign - --timestamp=none "$lib"
codesign --force --sign - --timestamp=none "$app"
name="PDF-Reader-$version-macos-$arch"
check_app() {
    local bundle="$1/PDF Reader.app"
    codesign --verify --deep --strict --verbose=2 "$bundle"
    test "$(lipo -archs "$bundle/Contents/MacOS/pdf-reader")" = "$arch"
    test "$(lipo -archs "$bundle/Contents/Frameworks/libpdfium.dylib")" = "$arch"
    test -s "$bundle/Contents/Resources/licenses/BUILD_LICENSES/pdfium.txt"
    python3 scripts/smoke-reader.py "$bundle/Contents/MacOS/pdf-reader"
}
ditto -c -k --sequesterRsrc --keepParent "$app" "$stage/$name.zip"
ditto -x -k "$stage/$name.zip" "$stage/unpacked"
check_app "$stage/unpacked"

ln -s /Applications "$stage/image/Applications"
hdiutil create -volname "PDF Reader" -srcfolder "$stage/image" -fs HFS+ -format UDZO "$stage/$name.dmg"
hdiutil verify "$stage/$name.dmg"
hdiutil attach -readonly -nobrowse -noautoopen -mountpoint "$mount" "$stage/$name.dmg"
mounted=true
test "$(readlink "$mount/Applications")" = /Applications
check_app "$mount"
hdiutil detach "$mount"
mounted=false
mv "$stage/$name.zip" "$stage/$name.dmg" "$out/"
shasum -a 256 "$out/$name.dmg" "$out/$name.zip"
