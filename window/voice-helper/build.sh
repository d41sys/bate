#!/bin/sh
# Builds the listening helper (main.swift, record.swift) into one program, with its Info.plist embedded.
#
#   window/voice-helper/build.sh <output file>
#
# Needs swiftc (Xcode or the Command Line Tools); the helper is built here, once, so the window
# never compiles anything when the person presses the microphone button.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: build.sh <output file>}
mkdir -p "$(dirname "$out")"
# For the oldest macOS the app runs on, whatever this Mac has: newer calls are behind `#available`.
swiftc -O -target "$(uname -m)-apple-macos13.0" -o "$out" "$here/main.swift" "$here/record.swift" \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker "$here/Info.plist"
