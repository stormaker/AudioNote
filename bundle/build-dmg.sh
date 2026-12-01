#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/.."
app="$PWD/target/AudioNote.app"
info="$app/Contents/Info.plist"
if [[ ! -f "$info" ]]; then
    printf 'Build AudioNote first with bash bundle/build-app.sh.\n' >&2
    exit 1
fi
codesign --verify --strict "$app"

version="$(plutil -extract CFBundleShortVersionString raw "$info")"
build="$(plutil -extract CFBundleVersion raw "$info")"
executable="$(plutil -extract CFBundleExecutable raw "$info")"
architectures="$(lipo -archs "$app/Contents/MacOS/$executable")"
filename="AudioNote-${version}-${build}-${architectures// /-}.dmg"
work="$(mktemp -d "$PWD/target/audionote-dmg.XXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir "$work/staging"
ditto "$app" "$work/staging/AudioNote.app"
ln -s /Applications "$work/staging/Applications"

hdiutil create -quiet -volname AudioNote -srcfolder "$work/staging" \
    -fs HFS+ -format UDZO "$work/$filename"
hdiutil verify -quiet "$work/$filename"
mv -fh "$work/$filename" "$PWD/target/$filename"
printf '%s\n' "$PWD/target/$filename"
