#!/bin/sh
# Builds and signs Bate.app (#37): the window (bate), the service (appd) and the engine
# (agentcore) in Contents/MacOS, the service's login item in Contents/Library/LaunchAgents,
# and Bate Helper.app (helper/bundle.sh) in Contents/Helpers.
#
#   window/bundle.sh [--native] [folder]
#                                 folder defaults to target/release; Bate.app is made in it
#
# --native makes the trial bundle: the same app (the same bundle id, Info.plist, service, engine,
# helper and signing), but with the native window (`native`, #355) as its main program in place
# of the web-view one. It is made in target/release/native-trial by default, so that it never
# replaces the usual build; nothing is installed or opened. The page is still built: the service
# serves it to other devices.
#
# SIGN_IDENTITY names the certificate to sign with. Unset: "Bate Dev" if window/dev-identity.sh
# has made it on this Mac (#21; run it once), else "-", an ad-hoc signature. A Developer ID
# Application identity, once there is one, goes here too. An ad-hoc app is a new app to macOS
# after every rebuild: the Keychain and the privacy permissions ask again.
#
# Notarisation needs an Apple Developer ID, so it runs only when BATE_NOTARIZE_PROFILE names a
# `notarytool` keychain profile (`xcrun notarytool store-credentials`) and SIGN_IDENTITY is a
# Developer ID Application certificate: the app is then signed with the hardened runtime,
# submitted, and the ticket stapled to it.
set -eu

tmp_icon=
tmp_zip=
trap 'rm -rf -- "${tmp_icon:-}" "${tmp_zip:-}"' EXIT INT TERM

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
target=${CARGO_TARGET_DIR:-target}
# The window the app opens with: the program that is copied in as `bate`.
window=window
program=bate
folder=$target/release
if [ "${1:-}" = "--native" ]; then
    shift
    window=native
    program=native
    folder=$target/release/native-trial
fi
app="${1:-$folder}/Bate.app"

identity=${SIGN_IDENTITY:-}
# The keychain file "Bate Dev" is in; a named identity is looked for in the user's own.
keychain=
if [ -z "$identity" ]; then
    if [ -f "$HOME/Library/Keychains/bate-dev.keychain-db" ]; then
        identity="Bate Dev"
        keychain=$(window/dev-identity.sh)
    else
        identity="-"
    fi
fi
# The hardened runtime always: with it a program ignores DYLD_INSERT_LIBRARIES; without it, code
# injected into the window would pass the service's signature check. A secure timestamp is
# for notarisation only (it needs the network).
sign_options="--options runtime"
[ -z "${BATE_NOTARIZE_PROFILE:-}" ] || sign_options="--options runtime --timestamp"

# The page is compiled into the window.
(cd window/ui && { [ -d node_modules ] || npm ci; } && npm run build)
cargo build --release --locked -p appd -p agentcore -p "$window"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# Distinct monotonic CFBundleVersion per build (two 32-bit integers: commit count + Unix seconds),
# so LaunchServices and backgroundtaskmanagementd can tell a replaced app from the build before (#167).
commits=$(git rev-list --count HEAD 2>/dev/null || echo 0)
build=${BATE_BUILD_VERSION:-"${commits}.$(date -u +%s)"}

nl='
'
case "$version" in
    *"$nl"*)
        echo "invalid CFBundleShortVersionString: $version" >&2
        exit 1
        ;;
esac
if ! printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+([-.][A-Za-z0-9.]+)?$'; then
    echo "invalid CFBundleShortVersionString: $version" >&2
    exit 1
fi
case "$build" in
    *"$nl"*)
        echo "invalid CFBundleVersion: $build" >&2
        exit 1
        ;;
esac
if ! printf '%s\n' "$build" | grep -Eq '^[0-9]+(\.[0-9]+){0,2}$'; then
    echo "invalid CFBundleVersion: $build" >&2
    exit 1
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Library/LaunchAgents"
# `CFBundleExecutable` is `bate` either way.
cp "$target/release/$program" "$app/Contents/MacOS/bate"
for helper in appd agentcore; do
    cp "$target/release/$helper" "$app/Contents/MacOS/$helper"
done
sed -e "s/__VERSION__/$version/g" -e "s/__BUILD__/$build/g" window/bundle/Info.plist > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
cp window/bundle/com.oursnever.bate.appd.plist "$app/Contents/Library/LaunchAgents/"
# The page's icon is 64 px: the smallest size an app icon may have is made from it.
tmp_icon=$(mktemp -d)
iconset="$tmp_icon/Bate.iconset"
mkdir "$iconset"
sips -z 128 128 window/icons/icon.png --out "$iconset/icon_128x128.png" > /dev/null
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Bate.icns"
SIGN_IDENTITY=$identity SIGN_KEYCHAIN=$keychain helper/bundle.sh "$app/Contents/Helpers" > /dev/null

# Nested code first, the app last: its signature seals what is inside. The identifiers are the
# ones window/sign-dev.sh gives, so the Keychain still knows the service by them.
for program in appd agentcore; do
    # shellcheck disable=SC2086
    codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options --identifier "com.oursnever.bate.$program" "$app/Contents/MacOS/$program"
done
# shellcheck disable=SC2086
codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options "$app/Contents/Helpers/Bate Helper.app"
# shellcheck disable=SC2086
codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options "$app"
for signed in "$app/Contents/MacOS/appd" "$app/Contents/MacOS/agentcore" "$app/Contents/Helpers/Bate Helper.app" "$app"; do
    codesign --verify --strict "$signed"
done

if [ -n "${BATE_NOTARIZE_PROFILE:-}" ]; then
    tmp_zip=$(mktemp -d)
    zip="$tmp_zip/Bate.zip"
    ditto -c -k --keepParent "$app" "$zip"
    xcrun notarytool submit "$zip" --keychain-profile "$BATE_NOTARIZE_PROFILE" --wait
    xcrun stapler staple "$app"
    rm -rf -- "$tmp_zip"
    tmp_zip=
fi
echo "$app (signed with ${identity})"
