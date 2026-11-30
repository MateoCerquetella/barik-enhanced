#!/bin/sh
# Builds "Barik Enhanced.app" from the Rust crate. Run on macOS.
#   scripts/bundle.sh             # Apple Silicon build, ad-hoc signed
#   UNIVERSAL=1 scripts/bundle.sh # arm64 + x86_64
#   SIGN_ID="Developer ID Application: ..." scripts/bundle.sh   # real signature + hardened runtime
set -eu
cd "$(dirname "$0")/.."
ROOT=$(pwd)
ASSETS="$ROOT/../BarikEnhanced/Resources/Assets.xcassets"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
APP="$ROOT/target/Barik Enhanced.app"

TARGETS="aarch64-apple-darwin"
[ "$(uname -m)" = x86_64 ] && TARGETS="x86_64-apple-darwin"
[ "${UNIVERSAL:-0}" = 1 ] && TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
BINS=""
for t in $TARGETS; do
    rustup target add "$t" >/dev/null 2>&1 || true
    cargo build --release --target "$t"
    BINS="$BINS target/$t/release/barik-enhanced"
done

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
# shellcheck disable=SC2086
lipo -create $BINS -output "$APP/Contents/MacOS/BarikEnhanced"
sed "s/__VERSION__/$VERSION/g" bundle/Info.plist > "$APP/Contents/Info.plist"

ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
src="$ASSETS/AppIcon.appiconset"
cp "$src/Icon 16.png"  "$ICONSET/icon_16x16.png"
cp "$src/Icon 17.png"  "$ICONSET/icon_16x16@2x.png"
cp "$src/Icon 33.png"  "$ICONSET/icon_32x32.png"
cp "$src/Icon 34.png"  "$ICONSET/icon_32x32@2x.png"
cp "$src/Icon 128.png" "$ICONSET/icon_128x128.png"
cp "$src/Icon 129.png" "$ICONSET/icon_128x128@2x.png"
cp "$src/Icon 256.png" "$ICONSET/icon_256x256.png"
cp "$src/Icon 257.png" "$ICONSET/icon_256x256@2x.png"
cp "$src/Icon 512.png" "$ICONSET/icon_512x512.png"
cp "$src/Icon 513.png" "$ICONSET/icon_512x512@2x.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

ENTITLEMENTS="$ROOT/../BarikEnhanced/BarikEnhanced.entitlements"
if [ -n "${SIGN_ID:-}" ]; then
    codesign --force --options runtime --timestamp --entitlements "$ENTITLEMENTS" --sign "$SIGN_ID" "$APP"
else
    codesign --force --entitlements "$ENTITLEMENTS" --sign - "$APP"
fi
echo "Built $APP ($VERSION)"
