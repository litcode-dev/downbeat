#!/bin/sh
# Builds dist/Downbeat.app and dist/Downbeat-<version>.dmg, signed with Developer ID and
# notarized so they open on any Mac.
#
#   ./scripts/build-app.sh          app and disk image, signed, notarized and stapled (a few minutes)
#   ./scripts/build-app.sh --local  signed ad hoc, for this Mac only (fast)
#
# Notarizing uses the keychain profile made once with:
#   xcrun notarytool store-credentials notary --apple-id <email> --team-id 6634L9XR9C
# Set SIGN_IDENTITY or NOTARY_PROFILE to use a different certificate or profile.
set -eu
cd "$(dirname "$0")/.."

local_only=false
case "${1:-}" in
    --local) local_only=true ;;
    "") ;;
    *) echo "usage: $0 [--local]" >&2; exit 2 ;;
esac
identity=${SIGN_IDENTITY:-"Developer ID Application: SAMAILA AUDU (6634L9XR9C)"}
profile=${NOTARY_PROFILE:-notary}

./scripts/fetch-models.sh
cargo build --release

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app=dist/Downbeat.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/downbeat "$app/Contents/MacOS/Downbeat"
cp assets/icon.icns "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Downbeat</string>
    <key>CFBundleDisplayName</key><string>Downbeat</string>
    <key>CFBundleIdentifier</key><string>app.downbeat.Downbeat</string>
    <key>CFBundleExecutable</key><string>Downbeat</string>
    <key>CFBundleIconFile</key><string>icon</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
</dict>
</plist>
PLIST

if $local_only; then
    codesign --force --sign - "$app"
    echo "Built $app (signed for this Mac only)"
    exit 0
fi

# Sends a file to Apple, waits for the verdict, and stops the build if it's rejected.
notarize() {
    echo "Sending $1 to Apple for notarization..."
    xcrun notarytool submit "$1" --keychain-profile "$profile" --wait --output-format json \
        > dist/notarization.json || true
    status=$(sed -n 's/.*"status" *: *"\([^"]*\)".*/\1/p' dist/notarization.json)
    if [ "$status" != "Accepted" ]; then
        id=$(sed -n 's/.*"id" *: *"\([^"]*\)".*/\1/p' dist/notarization.json)
        echo "Notarization failed (${status:-no status}). See dist/notarization.json" >&2
        [ -n "$id" ] && xcrun notarytool log "$id" --keychain-profile "$profile" >&2
        exit 1
    fi
    rm -f dist/notarization.json
}

# The hardened runtime and a secure timestamp are both required for notarization.
codesign --force --options runtime --timestamp --sign "$identity" "$app"
codesign --verify --strict --verbose=2 "$app"

zip=dist/Downbeat-notarize.zip
stage=dist/dmg-stage
trap 'rm -rf "$zip" "$stage"' EXIT
ditto -c -k --keepParent "$app" "$zip"
notarize "$zip"
xcrun stapler staple "$app"
spctl --assess --type execute --verbose=2 "$app"

# The disk image: the app beside a link to Applications, to drag it across.
dmg=dist/Downbeat-$version.dmg
rm -rf "$stage" "$dmg"
mkdir -p "$stage"
ditto "$app" "$stage/Downbeat.app"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname Downbeat -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"
codesign --force --timestamp --sign "$identity" "$dmg"
notarize "$dmg"
xcrun stapler staple "$dmg"
spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
echo "Built $app and $dmg (signed and notarized)"
