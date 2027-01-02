#!/bin/sh
# Opens a second Bate beside the one in use, to try a change on: the app as window/bundle.sh builds
# it from this checkout, with data, a service and an id of its own ("Bate Trial"). The Bate in use is
# not stopped, and neither its data nor its login item is touched.
#
#   window/trial.sh [open] [folder]     builds it, starts it and opens its window; what already runs
#                                       is left running (and then nothing is built)
#   window/trial.sh stop [folder]       closes the window and stops the service; the data stays
#   window/trial.sh remove [folder]     the same, and deletes the folder
#
# The app itself holds the place of its data, so it can be opened from the Dock or the Finder too. A
# program in it that is run by hand (appd status, appd run) needs APPD_HOME=<folder>/home: without it
# that program is one of the installed Bate.
#
# The folder holds the app, its data (home/), the logs and the stand-ins. It is
# /private/tmp/bate-trial-<user id> unless one is given; two trials at once need two folders.
#
# What a bot reaches is made up: window/trial/server.py is the model server and Telegram, and says
# how to make the model call a tool and how to write to a bot, and makes the Messages history;
# window/trial/osascript is Mail, Calendar and the other Apple apps. Real are: installed agents (Claude
# Code and the like), web sites, Discord, the calendar that Today shows once you turn that on, the
# files and commands a bot is allowed, and the `desktop` tool and Quick Ask, which see and control the apps on this Mac once you allow it. macOS asks for that anew:
# the trial's Bate Helper has an id of its own and nothing of what you gave the installed one.
#
# It is signed as window/bundle.sh signs. With a certificate the service takes connections only from
# programs signed with it, as the installed one does; SIGN_IDENTITY=- signs ad hoc, and any
# program of yours can then talk to the socket. A trial that keeps a secret (a model key, a channel's
# token) and is then signed in another way, or ad hoc after a change, is a stranger to its own keychain,
# and macOS asks for a password nobody has: `remove` it first.
set -eu

die() {
    echo "trial: $*" >&2
    exit 1
}
usage="usage: window/trial.sh [open | stop | remove] [folder]"
root=$(cd "$(dirname "$0")/.." && pwd -P)
command=${1-open}
dir=${2-/private/tmp/bate-trial-$(id -u)}
[ -n "$dir" ] || die "the folder is an empty word: $usage"
case "$dir" in /*) ;; *) dir=$PWD/$dir ;; esac
[ $# -le 2 ] || die "$usage"
case "$command" in
open)
    # Only a folder this script made is used again: `remove` deletes it whole.
    if [ ! -e "$dir" ]; then
        # The path of a socket is at most 103 bytes; 8 are kept for the /private of a /tmp.
        [ "$(printf '%s' "$dir/home/run/helper.sock" | wc -c)" -le 95 ] || die "$dir is too long a path for a socket"
        (umask 077 && mkdir -p "$dir" && cp -R "$root/window/trial" "$dir/stand-ins")
    fi
    [ -f "$dir/stand-ins/server.py" ] || die "$dir is there and is not a trial"
    ;;
stop | remove) [ -f "$dir/stand-ins/server.py" ] || die "there is no trial in $dir" ;;
*) die "$usage" ;;
esac
dir=$(cd "$dir" && pwd -P)
[ "$(stat -f %u "$dir")" = "$(id -u)" ] || die "$dir belongs to somebody else"

# One at a time in a folder: a second `open` waits, and then finds it open.
until shlock -f "$dir/lock" -p $$; do
    [ -d "$dir" ] || die "$dir was removed"
    sleep 1
done
trap 'rm -f -- "$dir/lock"' EXIT
trap 'exit 1' HUP INT TERM

app="$dir/Bate Trial.app"
domain="gui/$(id -u)"
name=com.oursnever.bate.trial.$(printf '%s' "$dir" | cksum | cut -d ' ' -f 1)
runs() { launchctl print "$domain/$name.$1" > /dev/null 2>&1; }
# The window's program as pgrep and pkill look for it: a pattern, so what is special in one is escaped.
program="^$(printf '%s' "$app" | sed 's/[][\\.*^$+?(){}|]/\\&/g')/Contents/MacOS/bate\$"
window() { pgrep -f "$program" > /dev/null; }

# Waits up to $1 seconds until the rest, a command, succeeds.
await() {
    tries=$(($1 * 5))
    shift
    until "$@"; do
        tries=$((tries - 1))
        [ "$tries" -gt 0 ] || return 1
        sleep 0.2
    done
}

# Gives launchd the job $1, which it keeps up as it does the installed service: the variables it
# gets (NAME=value), `--`, then the program and its arguments.
job() {
    plist="$dir/$name.$1.plist"
    plutil -create xml1 "$plist"
    plutil -insert Label -string "$name.$1" "$plist"
    plutil -insert RunAtLoad -bool true "$plist"
    plutil -insert KeepAlive -dictionary "$plist"
    plutil -insert KeepAlive.SuccessfulExit -bool false "$plist"
    plutil -insert ThrottleInterval -integer 5 "$plist"
    plutil -insert StandardOutPath -string "$dir/$1.log" "$plist"
    plutil -insert StandardErrorPath -string "$dir/$1.log" "$plist"
    plutil -insert EnvironmentVariables -dictionary "$plist"
    plutil -insert ProgramArguments -array "$plist"
    shift
    while [ "$1" != -- ]; do
        plutil -insert "EnvironmentVariables.${1%%=*}" -string "${1#*=}" "$plist"
        shift
    done
    shift
    for arg in "$@"; do plutil -insert ProgramArguments -string "$arg" -append "$plist"; done
    launchctl bootstrap "$domain" "$plist"
}

end() {
    ! runs "$1" || launchctl bootout "$domain/$name.$1" || true
    await 30 not_running "$1" || die "$name.$1 does not stop"
}
not_running() { ! runs "$1"; }
no_window() { ! window; }

if [ "$command" != open ]; then
    pkill -f "$program" || true
    await 10 no_window || die "the window does not close"
    end service
    end servers
    if [ "$command" = remove ]; then
        rm -rf -- "$dir"
        echo "Removed $dir."
    else
        echo "Stopped. The data is in $dir/home."
    fi
    exit 0
fi

if ! runs service && ! runs servers && ! window; then
    echo "Building (the log is $dir/build.log)..."
    # It never updates itself: with no key it takes no release for Bate's.
    if ! env -u BATE_UPDATE_PUBKEY -u BATE_SIGNING -u BATE_NOTARIZE_PROFILE BATE_TRIAL="$dir/home" \
        BATE_IMESSAGE_DB="$dir/stand-ins/messages.db" \
        "$root/window/bundle.sh" "$dir" > "$dir/build.log" 2>&1; then
        tail -20 "$dir/build.log" >&2
        die "it does not build"
    fi
    cp "$root"/window/trial/* "$dir/stand-ins/"
fi

answers() { [ -s "$dir/port" ] && curl -fsS -o /dev/null "http://127.0.0.1:$(cat "$dir/port")/v1/models" 2> /dev/null; }
had=$(cat "$dir/port" 2> /dev/null || true)
if ! runs servers; then
    python3=$(command -v python3) || die "python3 is needed for the stand-ins"
    job servers -- "$python3" "$dir/stand-ins/server.py" "$dir"
fi
await 15 answers || die "the stand-ins do not answer: see $dir/servers.log"
# The service was told the address when it started.
[ "$(cat "$dir/port")" = "$had" ] || end service
servers="http://127.0.0.1:$(cat "$dir/port")"

serves() { APPD_HOME="$dir/home" "$app/Contents/MacOS/appd" status --json 2> /dev/null | grep -q '"running": *true'; }
if ! runs service; then
    mkdir -p "$dir/Trash"
    job service \
        "PATH=/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
        "APPD_HOME=$dir/home" \
        "APPD_KEYCHAIN=$dir/secrets.keychain" \
        "APPD_TRASH=$dir/Trash" \
        "APPD_HOOK_PORT=0" \
        "APPD_LAN_PORT=0" \
        "BATE_MODEL_BASE_URL=$servers/v1" \
        "BATE_MODEL=trial" \
        "BATE_TELEGRAM_API=$servers" \
        "BATE_OSASCRIPT=$dir/stand-ins/osascript" \
        "BATE_SHORTCUTS=$dir/stand-ins/shortcuts" \
        "BATE_IMESSAGE_DB=$dir/stand-ins/messages.db" \
        "BATE_IMESSAGE_SEND_CMD=$dir/stand-ins/imessage-send" \
        -- "$app/Contents/MacOS/appd"
fi
await 30 serves || die "the service does not answer: see $dir/home/logs/appd.log and $dir/service.log"

if window; then
    open "$app"
else
    # The app holds its home itself; without it the window would be one on the real data.
    [ "$(plutil -extract LSEnvironment.APPD_HOME raw "$app/Contents/Info.plist")" = "$dir/home" ] || die "the app in $dir is not a trial's"
    open -n "$app" --stdout "$dir/window.log" --stderr "$dir/window.log"
    await 15 window || die "the window does not open: see $dir/window.log"
fi

cat <<END
Bate Trial is open.
  folder     $dir
  logs       $dir/home/logs/appd.log, window.log, servers.log, model.log, telegram.log, stand-ins/apple.log
  model      $servers/v1 (a line like: tool run {"command":"date"})
  Telegram   any token like 1:trial; to write to the bot: curl -d 'hello' '$servers/say?chat=7'
  restart    launchctl kickstart -k $domain/$name.service
  end        window/trial.sh stop '$dir'   (or remove)
END
