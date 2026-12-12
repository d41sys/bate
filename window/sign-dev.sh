#!/bin/sh
# Signs the programs under target/{debug,release} (appd, agentcore, bate, native) with the self-made
# certificate "Bate Dev" (window/dev-identity.sh makes it the first time, #21), so the
# access list of Bate's items in its keychain file stays valid across rebuilds: a build signed
# ad hoc, or not at all, is a new program to macOS, which asks again after every build.
# Run it after each `cargo build`.
set -eu
cd "$(dirname "$0")/.."
cert="Bate Dev"
target=${CARGO_TARGET_DIR:-target}

keychain=$(window/dev-identity.sh)

signed=0
for profile in debug release; do
    for program in appd agentcore bate native; do
        file=$target/$profile/$program
        [ -f "$file" ] || continue
        # A fixed identifier: the Keychain recognises a program by it and by the certificate.
        # Hardened runtime keeps DYLD_INSERT_LIBRARIES from injecting code that passes peer verification.
        # Debug builds keep get-task-allow so lldb and Instruments can attach during development.
        if [ "$profile" = debug ]; then
            codesign --force --options runtime --entitlements window/bundle/dev-debug.entitlements --keychain "$keychain" --sign "$cert" --identifier "com.oursnever.bate.$program" "$file"
        else
            codesign --force --options runtime --keychain "$keychain" --sign "$cert" --identifier "com.oursnever.bate.$program" "$file"
        fi
        echo "signed $file"
        signed=$((signed + 1))
    done
done
[ "$signed" -gt 0 ] || { echo "nothing to sign under $target: run cargo build first" >&2; exit 1; }
