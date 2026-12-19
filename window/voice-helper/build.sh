#!/bin/sh
# Builds the dictation helper (main.swift) into one program, with its Info.plist embedded.
#
#   window/voice-helper/build.sh <output file>
#
# Needs swiftc (Xcode or the Command Line Tools); the helper is built here, once, so the window
# never compiles anything when the person presses the microphone button.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:?usage: build.sh <output file>}
mkdir -p "$(dirname "$out")"
swiftc -O -o "$out" "$here/main.swift" \
    -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker "$here/Info.plist"
