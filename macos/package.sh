#!/usr/bin/env bash
set -euo pipefail

version="$1"
payload="$2"
output="$3"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
app="$work/dmg/Browser.app"
resources="$app/Contents/Resources"
exe="$app/Contents/MacOS/browser"
plist="$app/Contents/Info.plist"

mkdir -p "$resources" "$(dirname "$exe")"
install -m 755 "$payload/browser" "$exe"
ditto "$payload/ui" "$resources/ui"
cp macos/Browser.icns "$resources/Browser.icns"
cp macos/Info.plist "$plist"
/usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string $version" "$plist"
/usr/libexec/PlistBuddy -c "Add :CFBundleVersion string $version" "$plist"

# Apple Silicon requires a code signature. Ad-hoc signing needs no Developer ID.
codesign --force --sign - "$app"
codesign --verify --deep --strict -R '=identifier "browser.app"' "$app"

base="$output/browser-$version-macos-arm64"
ditto -c -k --keepParent "$app" "$base.zip"
ln -s /Applications "$work/dmg/Applications"
hdiutil create -volname Browser -srcfolder "$work/dmg" -format UDZO "$base.dmg"
hdiutil verify "$base.dmg"
