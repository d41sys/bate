#!/bin/sh
# Shows that a bot's page, in its frame, cannot reach the service (#25): builds a window with
# `frameCheck.ts` in it, runs it against a throwaway home and prints what the page could do.
# Opens a window, so it runs on a Mac with a screen, not in CI.
set -eu
cd "$(dirname "$0")/.."
home=$(mktemp -d)
app=""
win=""
built=0
done_() {
    rc=$?
    set +e
    trap - EXIT INT TERM
    [ -n "$app" ] && kill "$app" 2>/dev/null
    [ -n "$win" ] && kill "$win" 2>/dev/null
    wait 2>/dev/null
    if [ "$built" = 1 ]; then
        # Back to the normal page, in the files and in the window built from them.
        (cd window/ui && npm run build >/dev/null) || true
        cargo build -q -p window || true
    fi
    rm -rf -- "$home"
    exit "$rc"
}
trap done_ EXIT INT TERM
built=1
(cd window/ui && VITE_FRAME_CHECK=1 npm run build >/dev/null)
cargo build -q -p appd -p window
bin=${CARGO_TARGET_DIR:-target}/debug
APPD_HOME="$home" APPD_HOOK_PORT=0 APPD_ENGINE=/usr/bin/false "$bin"/appd >/dev/null 2>&1 &
app=$!
for _ in $(seq 50); do
    [ -S "$home/run/appd.sock" ] && break
    if ! kill -0 "$app" 2>/dev/null; then
        echo "FAIL: appd exited before creating $home/run/appd.sock" >&2
        exit 1
    fi
    sleep 0.2
done
if [ ! -S "$home/run/appd.sock" ]; then
    echo "FAIL: timed out waiting for $home/run/appd.sock" >&2
    exit 1
fi
# What the window would open in the browser is written down instead.
printf '#!/bin/sh\nprintf "%%s\\n" "$1" >> "$APPD_HOME/opened.txt"\n' > "$home/opener"
chmod +x "$home/opener"
APPD_HOME="$home" BATE_OPENER="$home/opener" "$bin"/bate >/dev/null 2>&1 &
win=$!
for _ in $(seq 30); do
    found=$(ls "$home"/bots/*/memory/frame-check.md 2>/dev/null || true)
    [ -n "$found" ] && break
    sleep 1
done
[ -n "$found" ] || { echo "FAIL: no result from the window"; exit 1; }
sleep 1
cat "$found"; echo
echo "opened: $(tr '\n' ' ' < "$home/opened.txt" 2>/dev/null)"
[ "$(head -1 "$found")" = PASS ] &&
    grep -q 'from=page' "$home/opened.txt" &&
    grep -q 'from=link' "$home/opened.txt" &&
    ! grep -q leak "$home/opened.txt"
