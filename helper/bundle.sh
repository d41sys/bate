#!/bin/sh
# Wraps bate-helper as "Bate Helper.app": macOS gives Accessibility, Screen Recording and Full Disk Access to an
# app, not to a bare program, and the service looks for it at a fixed path.
#
#   helper/bundle.sh [folder]     folder defaults to ~/Applications
#
# SIGN_IDENTITY names the certificate to sign with (SIGN_KEYCHAIN: the keychain file it is in,
# when that is not one of the user's); the default, "-", signs ad hoc, which macOS treats as a
# new app after every rebuild (the permissions must be given again).
# BATE_HELPER_BIN names a built bate-helper to wrap instead of building one.
# BATE_BUILD_VERSION is the build number it says, the app's when it is made for one.
# BATE_DEBUG_SIGN=1 adds helper/dev-debug.entitlements (get-task-allow) for local debugging;
# release builds stay entitlement-free with the Hardened Runtime enabled.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
dest="${1:-$HOME/Applications}"
[ "$dest" = "/" ] || dest="${dest%/}"
app="$dest/Bate Helper.app"

target=${CARGO_TARGET_DIR:-"$root/target"}
case "$target" in
    /*) ;;
    *) target="$root/$target" ;;
esac
bin=${BATE_HELPER_BIN:-}
if [ -z "$bin" ]; then
    (cd "$root" && cargo build --release --locked -p bate-helper)
    bin="$target/release/bate-helper"
fi

mkdir -p "$dest"
stage=$(mktemp -d "$dest/.bate-helper-stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
trap 'exit 1' HUP INT TERM

mkdir -p "$stage/Bate Helper.app/Contents/MacOS"
cp "$bin" "$stage/Bate Helper.app/Contents/MacOS/bate-helper"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
cat > "$stage/Bate Helper.app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key><string>bate-helper</string>
    <key>CFBundleIdentifier</key><string>com.oursnever.bate.helper</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>Bate Helper</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>${BATE_BUILD_VERSION:-1}</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>LSUIElement</key><true/>
    <key>NSAppleEventsUsageDescription</key><string>Bate Helper sends Apple Events to other apps when you allow a bot to automate them.</string>
</dict>
</plist>
EOF

set -- --force --options runtime --sign "${SIGN_IDENTITY:--}"
if [ -n "${SIGN_KEYCHAIN:-}" ]; then
    set -- "$@" --keychain "$SIGN_KEYCHAIN"
fi
if [ "${BATE_DEBUG_SIGN:-0}" = "1" ]; then
    set -- "$@" --entitlements "$root/helper/dev-debug.entitlements"
fi
codesign "$@" "$stage/Bate Helper.app"
codesign --verify --strict --deep "$stage/Bate Helper.app"

backup="$stage/Bate Helper.app.old"
if [ -e "$app" ] || [ -L "$app" ]; then
    mv "$app" "$backup"
fi
if ! mv "$stage/Bate Helper.app" "$app"; then
    if [ -e "$backup" ] || [ -L "$backup" ]; then
        mv "$backup" "$app" || true
    fi
    exit 1
fi
echo "$app"
