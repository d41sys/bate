#!/bin/sh
# Builds the listening helper (main.swift, record.swift) into one program, with its Info.plist embedded.
#
#   window/voice-helper/build.sh <output file>
#
# BATE_BUILD_VERSION is the build number it says: the app's, when it is made for one.
# Needs swiftc (Xcode or the Command Line Tools); the helper is built here, once, so the window
# never compiles anything when the person presses the microphone button.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: build.sh <output file>}
mkdir -p "$(dirname "$out")"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/../../Cargo.toml" | head -1)
plist=$(mktemp)
trap 'rm -f -- "$plist"' EXIT
trap 'exit 1' HUP INT TERM
sed -e "s/__VERSION__/$version/g" -e "s/__BUILD__/${BATE_BUILD_VERSION:-1}/g" "$here/Info.plist" > "$plist"
# For the oldest macOS the app runs on, whatever this Mac has: newer calls are behind `#available`.
swiftc -O -target "$(uname -m)-apple-macos13.0" -o "$out" "$here/main.swift" "$here/record.swift" \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker "$plist"
