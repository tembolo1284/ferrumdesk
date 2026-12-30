#!/usr/bin/env bash
# Check out the repositories named in ci/siblings, each at its pinned
# revision, into the directory given, or beside this repository.
#
# CI uses this to lay the repositories out side by side. It refuses to touch
# a directory that already exists, so it cannot change a checkout of yours.
set -euo pipefail

here="$(cd "$(dirname "$0")/.." && pwd -P)"
into="${1:-$(dirname "$here")}"
[ -d "$into" ] || { echo "ci-siblings: $into is not a directory" >&2; exit 1; }

count=0
while read -r name url revision rest; do
    case "$name" in
        "" | "#"*) continue ;;
    esac
    if [ -n "$rest" ] || ! printf '%s' "$revision" | grep -Eq '^[0-9a-f]{40}$'; then
        echo "ci-siblings: bad line for $name in ci/siblings" >&2
        exit 1
    fi
    dest="$into/$name"
    if [ -e "$dest" ]; then
        echo "ci-siblings: $dest exists and is left alone" >&2
        exit 1
    fi
    git init --quiet "$dest"
    git -C "$dest" fetch --quiet --depth 1 "$url" "$revision"
    git -C "$dest" checkout --quiet --detach FETCH_HEAD
    if [ "$(git -C "$dest" rev-parse HEAD)" != "$revision" ]; then
        echo "ci-siblings: $name is not at $revision" >&2
        exit 1
    fi
    echo "$name $revision"
    count=$((count + 1))
done <"$here/ci/siblings"
[ "$count" -gt 0 ] || { echo "ci-siblings: ci/siblings names no repository" >&2; exit 1; }
