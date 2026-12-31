#!/bin/sh
# Fetches the speech models that the engine listens to recordings with, and unpacks them.
#
#   window/speech-models.sh [folder]    defaults to target/Resources/speech, where an engine
#                                       built by hand (target/debug, target/release) finds them
#
# Each is pinned by the commit it comes from and by its SHA-256. What is there already is kept.
# The models are Apache-2.0; silero_vad.onnx is MIT (NOTICE).
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"${CARGO_TARGET_DIR:-$root/target}/Resources/speech"}
from=https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models

mkdir -p "$out"
tmp=$(mktemp -d "$out/.fetch.XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT INT TERM

# $1 is the file, $2 the SHA-256 of it packed, $3 of it unpacked.
fetch() {
    if [ -f "$out/$1" ] && [ "$(shasum -a 256 < "$out/$1")" = "$3  -" ]; then
        return
    fi
    curl -fsSL --retry 3 -o "$tmp/$1.gz" "$from/$1.gz"
    [ "$(shasum -a 256 < "$tmp/$1.gz")" = "$2  -" ] || {
        echo "speech-models: $1.gz is not the pinned file" >&2
        exit 1
    }
    gunzip "$tmp/$1.gz"
    [ "$(shasum -a 256 < "$tmp/$1")" = "$3  -" ] || {
        echo "speech-models: $1 is not the pinned file" >&2
        exit 1
    }
    mv "$tmp/$1" "$out/$1"
}

fetch vi.tzf \
    57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe \
    6c4f2ad58ad6444bae8c636c98d0ed6ef8305f266bac5769d948dcb366ade31f
fetch en-es-it-pt.tzf \
    7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20 \
    93d31b5893148bc52012611ad0075fd84d1b51eee5b32bac8fca39fa1c8afdf3
fetch tinylid.bin \
    40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876 \
    fd4535843d26625a3267b5ca269e145007c62188da718672930bb409653e64bc
fetch silero_vad.onnx \
    4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13 \
    f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31
