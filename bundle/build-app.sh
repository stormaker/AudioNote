#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/.."
cargo_path="${CARGO:-cargo}"
"$cargo_path" build --locked --release
icon_work="$(mktemp -d "${TMPDIR:-/tmp}/audionote-icons.XXXXXX")"
trap 'rm -rf "$icon_work"' EXIT
iconset="$icon_work/AudioNote.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
    retina=$((size * 2))
    sips -s format png -z "$size" "$size" mockup/AudioNote.svg \
        --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -s format png -z "$retina" "$retina" mockup/AudioNote.svg \
        --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil --convert icns --output "$icon_work/AudioNote.icns" "$iconset"

app="target/AudioNote.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/audionote" "$app/Contents/MacOS/audionote"
install -m 644 bundle/Info.plist "$app/Contents/Info.plist"
install -m 644 "$icon_work/AudioNote.icns" "$app/Contents/Resources/AudioNote.icns"
CARGO="$cargo_path" python3 bundle/licenses.py "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"
# The Rust standard library is linked too. Its notices come with the toolchain documentation.
rust_notices="$("${RUSTC:-rustc}" --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
if [[ -f "$rust_notices" ]]; then
    install -m 644 "$rust_notices" "$app/Contents/Resources/RUST-LICENSES.html"
else
    rm -f "$app/Contents/Resources/RUST-LICENSES.html"
    printf 'Warning: %s is missing. Install rust-docs before distributing the app.\n' "$rust_notices" >&2
fi
codesign --force --sign - "$app"
codesign --verify --strict "$app"
printf '%s\n' "$PWD/$app"
