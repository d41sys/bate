#!/bin/sh
# Builds and signs Bate.app (#37, #355): the native window (copied as bate), the service (appd)
# and the engine (agentcore) in Contents/MacOS, the service's login item in
# Contents/Library/LaunchAgents, the listening helper (window/voice-helper) as bate-voice next to
# the window, and Bate Helper.app (helper/bundle.sh) in Contents/Helpers.
# The web page (window/ui) is still built first so appd can serve it to other devices.
#
#   window/bundle.sh [folder]     folder defaults to target/release; Bate.app is made in it
#
# BATE_SIGNING names the signing tier: `adhoc`, `dev` or `developer-id`; window/release.sh asks
# for one by name. Unset, for a build that is not a release: SIGN_IDENTITY names the certificate,
# else "Bate Dev" if window/dev-identity.sh has made it on this Mac (#21; run it once), else "-",
# an ad-hoc signature.
#
# Notarisation needs an Apple Developer ID, so it runs only when BATE_NOTARIZE_PROFILE names a
# `notarytool` keychain profile (`xcrun notarytool store-credentials`) and SIGN_IDENTITY is a
# Developer ID Application certificate: the app is then signed with the hardened runtime,
# submitted, and the ticket stapled to it.
#
# BATE_TRIAL=<folder> makes "Bate Trial.app" for window/trial.sh, never for a release, with <folder>
# for its data: it is in the app, so that the app opened in any way (Finder, the Dock, a
# notification) finds it and never the data and the service of the installed Bate. It has a name of
# its own, and an id that no other folder's trial has. Its service and its Bate Helper take stand-ins,
# as a debug build's do, and BATE_IMESSAGE_DB names the Messages history that the helper reads. The
# helper has an id of its own too: what macOS lets the installed one do, it lets this one do only when
# it is allowed again. All else is what a release has.
set -eu

tmp_icon=
tmp_zip=
trap 'rm -rf -- "${tmp_icon:-}" "${tmp_zip:-}"' EXIT
trap 'exit 1' HUP INT TERM

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
target=${CARGO_TARGET_DIR:-target}
trial=${BATE_TRIAL:-}
trial_id=com.oursnever.bate.trial.$(printf '%s' "$trial" | cksum | cut -d ' ' -f 1)
app="${1:-$target/release}/Bate${trial:+ Trial}.app"

identity=${SIGN_IDENTITY:-}
# The keychain file "Bate Dev" is in; a named identity is looked for in the user's own.
keychain=
refuse() {
    echo "bundle: $*" >&2
    exit 2
}
[ -z "$trial" ] || [ -z "${BATE_SIGNING:-}${BATE_NOTARIZE_PROFILE:-}" ] || refuse "BATE_TRIAL makes no release: unset BATE_SIGNING and BATE_NOTARIZE_PROFILE"
[ -z "$trial" ] || [ -n "${BATE_IMESSAGE_DB:-}" ] || refuse "BATE_TRIAL needs BATE_IMESSAGE_DB, the Messages history it reads in place of the real one"
dev_keychain="$HOME/Library/Keychains/bate-dev.keychain-db"
case "${BATE_SIGNING:-}" in
"")
    if [ -z "$identity" ]; then
        if [ -f "$dev_keychain" ]; then
            identity="Bate Dev"
        else
            identity="-"
        fi
    fi
    ;;
adhoc)
    [ -z "$identity" ] || [ "$identity" = "-" ] || refuse "BATE_SIGNING=adhoc signs with no certificate: unset SIGN_IDENTITY"
    [ -z "${BATE_NOTARIZE_PROFILE:-}" ] || refuse "an ad-hoc signature is not notarised: unset BATE_NOTARIZE_PROFILE"
    identity="-"
    gives="Signed ad hoc, with no certificate: the service cannot tell Bate's programs by their signer, so it takes a connection from any program running as you; macOS treats every build as a new app, so the Keychain and the privacy permissions ask again after an update; a downloaded copy is blocked until the person allows it in System Settings > Privacy & Security."
    ;;
dev)
    [ -z "$identity" ] || [ "$identity" = "Bate Dev" ] || refuse "BATE_SIGNING=dev signs with Bate Dev: unset SIGN_IDENTITY"
    [ -z "${BATE_NOTARIZE_PROFILE:-}" ] || refuse "a self-made certificate is not notarised: unset BATE_NOTARIZE_PROFILE"
    [ -f "$dev_keychain" ] || refuse "there is no Bate Dev certificate on this Mac: run window/dev-identity.sh once"
    identity="Bate Dev"
    gives="Signed with the self-made certificate Bate Dev, not notarised: the service takes connections only from programs signed with it, which anyone who can run programs as you on the Mac that holds it can do; builds signed with it are the same app to macOS; other Macs do not trust it, so a downloaded copy is blocked until the person allows it in System Settings > Privacy & Security."
    ;;
developer-id)
    case "$identity" in
    "Developer ID Application:"*) ;;
    *) refuse "BATE_SIGNING=developer-id needs SIGN_IDENTITY to name a Developer ID Application certificate" ;;
    esac
    [ -n "${BATE_NOTARIZE_PROFILE:-}" ] || refuse "BATE_SIGNING=developer-id needs BATE_NOTARIZE_PROFILE: without notarisation macOS blocks a downloaded copy"
    gives="Signed with a Developer ID and notarised by Apple: macOS opens a downloaded copy; the service takes connections only from programs signed with the same certificate; builds signed with it are the same app to macOS."
    ;;
*)
    refuse "BATE_SIGNING must be adhoc, dev or developer-id, not \"$BATE_SIGNING\""
    ;;
esac
[ -z "${gives:-}" ] || echo "bundle: $gives" >&2
# The hardened runtime always: with it a program ignores DYLD_INSERT_LIBRARIES; without it, code
# injected into the window would pass the service's signature check. A secure timestamp is
# for notarisation only (it needs the network).
sign_options="--options runtime"
[ -z "${BATE_NOTARIZE_PROFILE:-}" ] || sign_options="--options runtime --timestamp"

# The page is built first: appd embeds it to serve other devices on the local network.
# A release takes the packages of the lock file, whatever is there from before.
(cd window/ui && { [ -z "${BATE_SIGNING:-}" ] && [ -d node_modules ] || npm ci; } && npm run build)
if [ -n "$trial" ]; then
    set -- -p bate-helper --config profile.release.package.appd.debug-assertions=true \
        --config profile.release.package.bate-helper.debug-assertions=true
else
    set --
fi
cargo build --release --locked -p appd -p agentcore -p native "$@"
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
# `CFBundleExecutable` is `bate`: copy the native window binary in as `bate`.
cp "$target/release/native" "$app/Contents/MacOS/bate"
for helper in appd agentcore; do
    cp "$target/release/$helper" "$app/Contents/MacOS/$helper"
done
# The starter recipes: a release build reads them here and nowhere in the source tree.
cp -R recipes "$app/Contents/Resources/recipes"
# The speech models the engine listens to recordings with, from the ones fetched for this target.
window/speech-models.sh "$target/Resources/speech"
cp -R "$target/Resources/speech" "$app/Contents/Resources/speech"
cp LICENSE NOTICE "$app/Contents/Resources/"
# Both helpers say the version and the build of the app they are in.
export BATE_BUILD_VERSION="$build"
window/voice-helper/build.sh "$app/Contents/MacOS/bate-voice"
# The commit says which source the app is of: `window/release.sh publish` compares the tag with it.
commit=$(git rev-parse HEAD 2>/dev/null || echo unknown)
sed -e "s/__VERSION__/$version/g" -e "s/__BUILD__/$build/g" -e "s/__COMMIT__/$commit/g" window/bundle/Info.plist > "$app/Contents/Info.plist"
if [ -n "$trial" ]; then
    plutil -replace CFBundleIdentifier -string "$trial_id" "$app/Contents/Info.plist"
    plutil -replace CFBundleName -string "Bate Trial" "$app/Contents/Info.plist"
    plutil -replace CFBundleDisplayName -string "Bate Trial" "$app/Contents/Info.plist"
    plutil -replace NSServices.0.NSPortName -string "Bate Trial" "$app/Contents/Info.plist"
    plutil -replace NSServices.0.NSMenuItem.default -string "Ask Bate Trial" "$app/Contents/Info.plist"
    plutil -insert LSEnvironment -dictionary "$app/Contents/Info.plist"
    plutil -insert LSEnvironment.APPD_HOME -string "$trial" "$app/Contents/Info.plist"
fi
plutil -lint "$app/Contents/Info.plist"
cp window/bundle/com.oursnever.bate.appd.plist "$app/Contents/Library/LaunchAgents/"
# Every size an app icon has, from the one drawing (window/icons/make.sh).
tmp_icon=$(mktemp -d)
iconset="$tmp_icon/Bate.iconset"
mkdir "$iconset"
for size in 16 32 128 256 512; do
    double=$((size * 2))
    sips -z "$size" "$size" window/icons/app.png --out "$iconset/icon_${size}x${size}.png" > /dev/null
    sips -z "$double" "$double" window/icons/app.png --out "$iconset/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Bate.icns"
[ "$identity" != "Bate Dev" ] || [ ! -f "$dev_keychain" ] || keychain=$(window/dev-identity.sh)
SIGN_IDENTITY=$identity SIGN_KEYCHAIN=$keychain BATE_HELPER_BIN=${trial:+$target/release/bate-helper} \
    helper/bundle.sh "$app/Contents/Helpers" > /dev/null
if [ -n "$trial" ]; then
    # Before it is signed again below. The service starts it through the system, which hands on
    # nothing of the service's environment.
    helper_plist="$app/Contents/Helpers/Bate Helper.app/Contents/Info.plist"
    plutil -replace CFBundleIdentifier -string "$trial_id.helper" "$helper_plist"
    plutil -replace CFBundleName -string "Bate Trial Helper" "$helper_plist"
    plutil -insert LSEnvironment -dictionary "$helper_plist"
    plutil -insert LSEnvironment.BATE_IMESSAGE_DB -string "$BATE_IMESSAGE_DB" "$helper_plist"
fi

# Nested code first, the app last: its signature seals what is inside. The identifiers are the
# ones window/sign-dev.sh gives, so the Keychain still knows the service by them.
# The service runs the scripts that drive Mail, Calendar and the other Apple apps: without the
# Apple events entitlement the hardened runtime refuses them and macOS never asks the person.
# shellcheck disable=SC2086
codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options --entitlements window/bundle/appd.entitlements --identifier com.oursnever.bate.appd "$app/Contents/MacOS/appd"
# shellcheck disable=SC2086
codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options --identifier com.oursnever.bate.agentcore "$app/Contents/MacOS/agentcore"
# The dictation helper records the microphone itself, so it carries the audio-input entitlement.
# shellcheck disable=SC2086
codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options --entitlements window/bundle/audio-input.entitlements --identifier com.oursnever.bate.voice "$app/Contents/MacOS/bate-voice"
# shellcheck disable=SC2086
codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options "$app/Contents/Helpers/Bate Helper.app"
# The window starts the dictation helper, which macOS counts as the window's own request: the
# hardened runtime denies the microphone to a program without this entitlement. It also answers
# to macOS for the service's Apple events.
# shellcheck disable=SC2086
codesign --force --sign "$identity" ${keychain:+--keychain "$keychain"} $sign_options --entitlements window/bundle/app.entitlements "$app"
for signed in "$app/Contents/MacOS/appd" "$app/Contents/MacOS/agentcore" "$app/Contents/MacOS/bate-voice" "$app/Contents/Helpers/Bate Helper.app" "$app"; do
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
