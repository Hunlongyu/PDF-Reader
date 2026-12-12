#!/usr/bin/env bash
# Package the two native release builds. Keep the keyless signature local to the app.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\([0-9]*\.[0-9]*\.[0-9]*\)"$/\1/p' Cargo.toml)
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Invalid package version" >&2; exit 1; }
out="$PWD/dist/$version"
mkdir -p "$out"
stage=$(mktemp -d "$out/stage.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT
app="$stage/PDF Reader.app"
contents="$app/Contents"
bin="$contents/MacOS/pdf-reader"
lib="$contents/Frameworks/libpdfium.dylib"
resources="$contents/Resources"
mkdir -p "$contents/MacOS" "$contents/Frameworks" "$resources"
lipo -create target/aarch64-apple-darwin/release/pdf-reader \
    target/x86_64-apple-darwin/release/pdf-reader -output "$bin"
cp runtime/macos/libpdfium.dylib "$lib"
cp -R runtime/macos/licenses "$resources/"
test -s "$resources/licenses/BUILD_LICENSES/pdfium.txt"
for file in "$bin" "$lib"; do
    chmod 755 "$file"
    lipo "$file" -verify_arch arm64 x86_64
    file "$file"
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
archive="PDF-Reader-$version-macos-universal.zip"
ditto -c -k --sequesterRsrc --keepParent "$app" "$stage/$archive"
ditto -x -k "$stage/$archive" "$stage/check"
unpacked="$stage/check/PDF Reader.app"
codesign --verify --deep --strict --all-architectures --verbose=2 "$unpacked"
python3 scripts/smoke-reader.py "$unpacked/Contents/MacOS/pdf-reader"
mv "$stage/$archive" "$out/$archive"
shasum -a 256 "$out/$archive"
