#!/bin/sh
# The release gate (#740): what is published for a `v*` tag is the very file that was accepted,
# never one built for the tag.
#
#   window/release.sh build <adhoc|dev|developer-id>   on the Mac: the archive to accept
#   window/release.sh record <archive>    writes its SHA-256 to docs/releases/v<version>.sha256
#   window/release.sh upload <archive>    a draft release of that version holding the archive
#   window/release.sh publish v<version>  CI, on the tag: checks the draft's archive against
#                                         the record, signs the feed with $BATE_UPDATE_KEY, and
#                                         publishes. Nothing is built or signed again.
set -eu

root=$(cd "$(dirname "$0")/.." && pwd)
work=
trap 'rm -rf -- "${work:-}"' EXIT
trap 'exit 1' HUP INT TERM

fail() {
    echo "release: $*" >&2
    exit 1
}

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -1)
tag="v$version"
name="bate-v$version-macos-arm64.tar.gz"
record="$root/docs/releases/$tag.sha256"

# Prints the digest of $1, or ends the script: a `shasum` that failed or said something else
# leaves nothing to record or to compare. Only its own status reaches `set -e` in an assignment.
sha_of() {
    sum=$(shasum -a 256 "$1") || fail "no SHA-256 was made of $1"
    sum=${sum%% *}
    case $sum in
    *[!0-9a-f]*) fail "no SHA-256 was made of $1" ;;
    esac
    [ ${#sum} -eq 64 ] || fail "no SHA-256 was made of $1"
    printf '%s\n' "$sum"
}

named() {
    [ -f "$1" ] || fail "no such file: $1"
    [ "$(basename "$1")" = "$name" ] || fail "the archive of $tag is named $name, not $(basename "$1")"
}

recorded() {
    [ -f "$record" ] || fail "no accepted SHA-256 is recorded for $tag ($record): nothing is published"
}

# $1 is the recorded file, or the script ends.
verify() {
    recorded
    named "$1"
    want=$(sed -n "s/^\([0-9a-f]\{64\}\)  $name\$/\1/p" "$record")
    if [ -z "$want" ] || [ "$(wc -l < "$record")" -ne 1 ]; then
        fail "$record is not one line of \`<sha256>  $name\`"
    fi
    got=$(sha_of "$1")
    [ "$got" = "$want" ] || fail "$1 is not the accepted file: its SHA-256 is $got, recorded is $want"
}

case "${1:-}" in
build)
    case "${2:-}" in
    adhoc | dev | developer-id) ;;
    *) fail "name the signing tier: adhoc, dev or developer-id" ;;
    esac
    out="$root/target/accept/$tag"
    [ ! -e "$out/$name" ] || fail "$out/$name is already there. A file that may have been accepted is not written over: move it away first"
    if [ -z "${BATE_UPDATE_PUBKEY:-}" ]; then
        echo "release: BATE_UPDATE_PUBKEY is not set: this build will never update itself" >&2
    elif [ "$(printf '%s' "$BATE_UPDATE_PUBKEY" | base64 -d 2> /dev/null | wc -c | tr -d ' ')" != 32 ]; then
        fail "BATE_UPDATE_PUBKEY is not the base64 of a public key of 32 bytes"
    fi
    changed=$(git -C "$root" status --porcelain) || fail "git does not say whether everything is committed"
    [ -z "$changed" ] || fail "a release is built from what is committed. Changed or new: $changed"
    BATE_SIGNING=$2 "$root/window/bundle.sh" "$out"
    "$root/window/smoke-bundle.sh" "$out/Bate.app"
    # No `._` files for extended attributes, which the signature does not cover.
    COPYFILE_DISABLE=1 tar -czf "$out/$name" -C "$out" Bate.app
    sum=$(sha_of "$out/$name")
    echo "$out/$name"
    echo "SHA-256 $sum"
    ;;
record)
    named "${2:-}"
    sum=$(sha_of "$2")
    line="$sum  $name"
    if [ -f "$record" ] && [ "$(cat "$record")" != "$line" ]; then
        fail "$record already records another file for $tag: remove it by hand if that one is not to be published"
    fi
    mkdir -p "$(dirname "$record")"
    printf '%s\n' "$line" > "$record"
    echo "$record: $line"
    ;;
upload)
    verify "${2:-}"
    gh release create "$tag" "$2" --draft --title "$tag" --generate-notes
    echo "Draft $tag holds the accepted file. Commit $record, then push the tag $tag."
    ;;
publish)
    [ "${2:-}" = "$tag" ] || fail "the tag ${2:-(none)} is not the version of Cargo.toml, $version"
    recorded
    seen=$(gh release view "$tag" --json isDraft,assets --jq '.isDraft, .assets[].name') ||
        fail "there is no release $tag: upload the accepted file first"
    [ "$(printf '%s\n' "$seen" | head -1)" = true ] || fail "$tag is not a draft: it is published already"
    assets=$(printf '%s\n' "$seen" | tail -n +2)
    other=$(printf '%s\n' "$assets" | grep -Fvx -e "$name" -e feed.json || true)
    [ -z "$other" ] || fail "the draft also holds files that were not accepted: $other"
    if [ -z "${BATE_UPDATE_KEY:-}" ] && printf '%s\n' "$assets" | grep -Fqx feed.json; then
        fail "the draft holds a feed.json this run cannot sign anew: remove it"
    fi
    work=$(mktemp -d)
    gh release download "$tag" --pattern "$name" --dir "$work"
    verify "$work/$name"
    tar -xzf "$work/$name" -C "$work" Bate.app/Contents/Info.plist Bate.app/Contents/MacOS/appd
    commit=$(plutil -extract BateCommit raw -o - "$work/Bate.app/Contents/Info.plist") ||
        fail "the accepted app does not say which commit it is of"
    # The record and the notes of the release come after the build; nothing else may.
    git -C "$root" diff --quiet "$commit" HEAD -- . ':(exclude)docs' ||
        fail "the tag is not the source of the accepted app, which is of commit $commit"
    appd="$work/Bate.app/Contents/MacOS/appd"
    if [ -z "${BATE_UPDATE_KEY:-}" ]; then
        # Every copy of it, and of those before it, would look for a feed that is not there.
        key=$(env -u GH_TOKEN -u GITHUB_TOKEN "$appd" update key) ||
            fail "the accepted app could not say whether it updates itself"
        [ -z "$key" ] ||
            fail "the accepted app updates itself: BATE_UPDATE_KEY is needed to sign its feed"
    else
        # The accepted app's own program signs the feed for the accepted file, and only with the
        # key it takes updates from. It needs that key alone: not the token that may write releases.
        env -u GH_TOKEN -u GITHUB_TOKEN "$appd" update sign "$work/$name" "$version" > "$work/feed.json"
        gh release upload "$tag" "$work/feed.json" --clobber
    fi
    gh release edit "$tag" --draft=false --verify-tag
    ;;
*)
    fail "usage: window/release.sh build <adhoc|dev|developer-id> | record <archive> | upload <archive> | publish <tag>"
    ;;
esac
