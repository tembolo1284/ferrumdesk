#!/usr/bin/env bash
# Copy riskrt paper journals into a snapshot directory for ferrumdesk --ledger.
#
# The desk never opens the files that riskrt writes to, because riskrt's
# reader takes a file lock that can make a writer fail. This script makes
# the copy the desk reads. It only reads the source: no locks, no writes.
set -euo pipefail

MARKER="DESK_SNAPSHOT"
MARKER_TEXT="ferrumdesk-snapshot-v1 paper"
MAGIC="RRTP0001"

usage() {
    cat <<'USAGE'
usage: paper-snapshot.sh <source-dir> <snapshot-dir> [--watch SECONDS]

Copies every riskrt paper journal found under <source-dir> into
<snapshot-dir>, keeping relative paths, and marks the snapshot as paper.
With --watch it repeats until interrupted.

<snapshot-dir> must be new, empty, or an earlier paper snapshot. Files in
it that no longer exist in the source are removed, so it must not hold
anything else.

Then run:
  cargo run -p ferrumdesk -- --ledger <snapshot-dir> --env paper
USAGE
}

die() { printf 'paper-snapshot: %s\n' "$*" >&2; exit 1; }

src=""
dest=""
watch=0
while [ $# -gt 0 ]; do
    case "$1" in
        -h | --help) usage; exit 0 ;;
        --watch)
            [ $# -ge 2 ] || die "--watch needs a number of seconds"
            watch="$2"
            shift 2
            ;;
        -*) die "unknown flag $1" ;;
        *)
            if [ -z "$src" ]; then
                src="$1"
            elif [ -z "$dest" ]; then
                dest="$1"
            else
                die "unexpected argument $1"
            fi
            shift
            ;;
    esac
done
[ -n "$src" ] && [ -n "$dest" ] || { usage >&2; exit 2; }
case "$watch" in
    '' | *[!0-9]*) die "--watch needs a whole number of seconds" ;;
esac

[ -d "$src" ] || die "source $src is not a directory"
src="$(cd "$src" && pwd -P)"

if [ -e "$dest" ]; then
    [ -d "$dest" ] && [ ! -L "$dest" ] || die "$dest exists and is not a plain directory"
    if [ -f "$dest/$MARKER" ]; then
        [ "$(cat "$dest/$MARKER")" = "$MARKER_TEXT" ] || die "$dest is not a paper snapshot"
    elif [ -n "$(ls -A "$dest")" ]; then
        die "$dest is not empty and has no $MARKER marker. Refusing to write there."
    fi
else
    mkdir -p "$dest"
fi
dest="$(cd "$dest" && pwd -P)"

case "$dest/" in
    "$src/"*) die "the snapshot must not be inside the source" ;;
esac
case "$src/" in
    "$dest/"*) die "the source must not be inside the snapshot" ;;
esac

stage="$dest.staging.$$"
cleanup() { rm -rf "$stage"; }
trap cleanup EXIT
trap 'exit 130' INT TERM

is_journal() {
    [ "$(head -c 8 "$1" 2>/dev/null | tr -d '\0')" = "$MAGIC" ]
}

snapshot_once() {
    rm -rf "$stage"
    mkdir -p "$stage"
    printf '%s\n' "$MARKER_TEXT" >"$stage/marker"
    mv -f "$stage/marker" "$dest/$MARKER"

    : >"$stage/kept"
    count=0
    while IFS= read -r -d '' file; do
        is_journal "$file" || continue
        rel="${file#"$src"/}"
        mkdir -p "$dest/$(dirname "$rel")"
        # Copy beside the snapshot, then rename, so the desk never sees a
        # half-written file under its final name.
        cp "$file" "$stage/copy"
        mv -f "$stage/copy" "$dest/$rel"
        printf '%s\n' "$rel" >>"$stage/kept"
        count=$((count + 1))
    done < <(find "$src" -type f -print0)

    # Drop copies whose source is gone.
    while IFS= read -r -d '' old; do
        rel="${old#"$dest"/}"
        [ "$rel" = "$MARKER" ] && continue
        grep -Fxq -- "$rel" "$stage/kept" || rm -f "$old"
    done < <(find "$dest" -type f -print0)
    find "$dest" -mindepth 1 -depth -type d -empty -exec rmdir {} + 2>/dev/null || true

    printf '%s copied %s paper journal(s) to %s\n' "$(date '+%H:%M:%S')" "$count" "$dest"
}

snapshot_once
while [ "$watch" -gt 0 ]; do
    sleep "$watch"
    snapshot_once
done
