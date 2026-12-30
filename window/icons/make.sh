#!/bin/sh
# Draws every picture of Bate's mark, a lowercase b with a lit doorway, from the one shape below.
# Run it after a change of the shape or a colour and commit what it writes:
#   window/icons/app.png              the app's icon (window/bundle.sh makes Bate.icns from it)
#   window/icons/tray.png             the status item's mark: macOS uses its alpha alone
#   window/ui/public/icon.svg         the page's icon
#   window/ui/public/icon-512.png     the page's icon where the system cuts the shape itself
#   window/ui/public/touch-icon.png   the page's icon on a home screen
set -eu
cd "$(dirname "$0")/../.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# In a square of 1024.
letter='M232 226A90 90 0 0 1 412 226V384C448 364 489 354 532 354C680 354 797 471 797 619S680 884 532 884H322A90 90 0 0 1 232 794Z'
door='M426 742V606A106 106 0 0 1 638 606V742A28 28 0 0 1 610 770H454A28 28 0 0 1 426 742Z'
colours='<defs>
    <linearGradient id="night" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2b3742"/><stop offset="1" stop-color="#131a21"/></linearGradient>
    <linearGradient id="wall" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fffdf8"/><stop offset="1" stop-color="#e8dfd0"/></linearGradient>
    <linearGradient id="light" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffcb57"/><stop offset="1" stop-color="#f28c1e"/></linearGradient>
  </defs>'
# The mark at `$1` of its size, in the middle.
mark() {
    printf '<g transform="translate(512 512) scale(%s) translate(-514.5 -510)"><path d="%s" fill="url(#wall)"/><path d="%s" fill="url(#light)"/></g>' "$1" "$letter" "$door"
}
svg() { printf '<svg xmlns="http://www.w3.org/2000/svg" viewBox="%s">\n  %s\n</svg>\n' "$1" "$2"; }
png() { sips -s format png -z "$3" "$3" "$1" --out "$2" > /dev/null; }
# A square drawn large first, so the edges are smooth at any size.
large() { sed "s/<svg /<svg width=\"2048\" height=\"2048\" /" "$1" > "$tmp/large.svg" && sips -s format png "$tmp/large.svg" --out "$tmp/large.png" > /dev/null; }

# Before macOS 26 the system does not cut the shape: the body is 824 of 1024, corners rounded,
# the rest clear. From macOS 26 it crops that rest and fills its own shape with the body, which
# has to be opaque, else the icon is put on a grey plate.
svg '0 0 1024 1024' "$colours
  <g transform=\"translate(100 100) scale(0.8046875)\"><rect width=\"1024\" height=\"1024\" rx=\"230\" fill=\"url(#night)\"/>$(mark 0.88)</g>" > "$tmp/app.svg"
large "$tmp/app.svg"
png "$tmp/large.png" window/icons/app.png 1024

svg '0 0 1024 1024' "$colours
  <rect width=\"1024\" height=\"1024\" rx=\"230\" fill=\"url(#night)\"/>
  $(mark 0.88)" > window/ui/public/icon.svg

# What a system cuts itself has no corners of its own, and keeps clear of the edge.
svg '0 0 1024 1024' "$colours
  <rect width=\"1024\" height=\"1024\" fill=\"url(#night)\"/>
  $(mark 0.76)" > "$tmp/full.svg"
large "$tmp/full.svg"
png "$tmp/large.png" window/ui/public/icon-512.png 512
png "$tmp/large.png" window/ui/public/touch-icon.png 180

# 18 points high in the menu bar, at two pixels a point; the door is a hole.
svg '112 107 805 805' "<path fill-rule=\"evenodd\" d=\"$letter$door\"/>" > "$tmp/tray.svg"
large "$tmp/tray.svg"
png "$tmp/large.png" window/icons/tray.png 36
