#!/bin/sh
# Signs the programs under target/{debug,release} (appd, agentcore, native) with the self-made
# certificate "Bate Dev" (window/dev-identity.sh makes it the first time, #21), so the
# access list of Bate's items in its keychain file stays valid across rebuilds: a build signed
# ad hoc, or not at all, is a new program to macOS, which asks again after every build.
# The dictation helper (window/voice-helper) is built and signed next to them, and the window is
# signed with the audio-input entitlement it needs to record. Run it after each `cargo build`.
set -eu
cd "$(dirname "$0")/.."
cert="Bate Dev"
target=${CARGO_TARGET_DIR:-target}

keychain=$(window/dev-identity.sh)

signed=0
for profile in debug release; do
    for program in appd agentcore native; do
        file=$target/$profile/$program
        [ -f "$file" ] || continue
        # A fixed identifier: the Keychain recognises a program by it and by the certificate.
        # Hardened runtime keeps DYLD_INSERT_LIBRARIES from injecting code that passes peer verification.
        # Debug builds keep get-task-allow so lldb and Instruments can attach during development.
        # The window records speech, so macOS asks for the microphone only if it carries the audio-input entitlement.
        # The service and the window send Apple events as the bundle does, so they carry that entitlement too.
        entitlements=
        case "$program:$profile" in
            native:debug) entitlements=window/bundle/dev-debug-audio.entitlements ;;
            native:*) entitlements=window/bundle/app.entitlements ;;
            appd:debug) entitlements=window/bundle/dev-debug-appd.entitlements ;;
            appd:*) entitlements=window/bundle/appd.entitlements ;;
            *:debug) entitlements=window/bundle/dev-debug.entitlements ;;
        esac
        codesign --force --options runtime ${entitlements:+--entitlements "$entitlements"} --keychain "$keychain" --sign "$cert" --identifier "com.oursnever.bate.$program" "$file"
        echo "signed $file"
        signed=$((signed + 1))
    done
    if [ -f "$target/$profile/native" ]; then
        file=$target/$profile/bate-voice
        window/voice-helper/build.sh "$file"
        codesign --force --options runtime --entitlements window/bundle/audio-input.entitlements --keychain "$keychain" --sign "$cert" --identifier com.oursnever.bate.voice "$file"
        echo "signed $file"
    fi
done
[ "$signed" -gt 0 ] || { echo "nothing to sign under $target: run cargo build first" >&2; exit 1; }
