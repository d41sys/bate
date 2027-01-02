#!/bin/sh
# Verifies a built Bate.app bundle layout, plists, deep code signature, and Hardened Runtime.
#
#   window/smoke-bundle.sh [path/to/Bate.app]
#                                 defaults to ${CARGO_TARGET_DIR:-target}/release/Bate.app
set -eu

target=${CARGO_TARGET_DIR:-target}
app=${1:-"$target/release/Bate.app"}

fail() {
    printf 'smoke-bundle: %s\n' "$1" >&2
    exit 1
}

[ -d "$app" ] || fail "missing bundle directory: $app"

for rel in \
    "Contents/Info.plist" \
    "Contents/Library/LaunchAgents/com.oursnever.bate.appd.plist" \
    "Contents/Resources/Bate.icns"
do
    [ -f "$app/$rel" ] || fail "missing required file: $app/$rel"
done

# The starter recipes: a release build finds them here and nowhere else.
for recipe in "$(dirname "$0")"/../recipes/*.md; do
    rel="Contents/Resources/recipes/${recipe##*/}"
    [ -f "$app/$rel" ] || fail "missing required file: $app/$rel"
done

# The engine listens to a recording with the speech models in the app, in a sandbox and with no
# network: a sentence of the system's voice comes back as its words.
heard=$(mktemp -d)
trap 'rm -rf -- "$heard"' EXIT
trap 'exit 1' HUP INT TERM
say -v Samantha -o "$heard/said.m4a" "The meeting starts at nine. Please send the report on Friday." || fail "the system voice said nothing"
"$app/Contents/MacOS/agentcore" __document recording < "$heard/said.m4a" > "$heard/words" || fail "the engine did not listen to a recording: $(cat "$heard/words")"
grep -qi 'report' "$heard/words" || fail "the engine did not hear what was said: $(cat "$heard/words")"

[ -d "$app/Contents/Helpers/Bate Helper.app" ] || fail "missing helper bundle: $app/Contents/Helpers/Bate Helper.app"

for bin in bate appd agentcore bate-voice; do
    path="$app/Contents/MacOS/$bin"
    [ -f "$path" ] || fail "missing executable: $path"
    [ -x "$path" ] || fail "not executable: $path"
done

plutil -lint "$app/Contents/Info.plist" > /dev/null
plutil -lint "$app/Contents/Library/LaunchAgents/com.oursnever.bate.appd.plist" > /dev/null

# The helpers are of the same version and build as the app.
launchctl plist "$app/Contents/MacOS/bate-voice" > "$heard/voice.plist" || fail "the voice helper has no Info.plist"
for key in CFBundleShortVersionString CFBundleVersion; do
    want=$(plutil -extract "$key" raw -o - "$app/Contents/Info.plist")
    [ "$(plutil -extract "$key" raw -o - "$app/Contents/Helpers/Bate Helper.app/Contents/Info.plist")" = "$want" ] || fail "$key of Bate Helper is not the app's"
    grep -Fq "$want" "$heard/voice.plist" || fail "$key of the voice helper is not the app's"
done

codesign --verify --strict --deep --verbose=2 "$app"

check_runtime() {
    signed_path=$1
    details=$(codesign -d --verbose=2 "$signed_path" 2>&1)
    printf '%s\n' "$details" | grep -Eq 'flags=.*runtime' || fail "hardened runtime flag missing on: $signed_path"
}

check_runtime "$app"
codesign -d --entitlements :- "$app" 2> /dev/null | grep -q 'com.apple.security.device.audio-input' || fail "microphone entitlement missing on: $app"
check_apple_events() {
    codesign -d --entitlements :- "$1" 2> /dev/null | grep -q 'com.apple.security.automation.apple-events' || fail "Apple events entitlement missing on: $1"
}
check_apple_events "$app"
check_runtime "$app/Contents/MacOS/appd"
check_apple_events "$app/Contents/MacOS/appd"
check_runtime "$app/Contents/MacOS/agentcore"
check_runtime "$app/Contents/MacOS/bate-voice"
codesign -d --entitlements :- "$app/Contents/MacOS/bate-voice" 2> /dev/null | grep -q 'com.apple.security.device.audio-input' || fail "microphone entitlement missing on: $app/Contents/MacOS/bate-voice"
check_runtime "$app/Contents/Helpers/Bate Helper.app"

printf 'smoke-bundle: OK (%s)\n' "$app"
