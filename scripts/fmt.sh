#!/usr/bin/env bash
# Format this workspace's own crates, or check them with --check.
#
# Use this, not cargo fmt --all. That command also rewrites the path
# dependencies outside this repository, riskrt and ferrumquant.
set -euo pipefail

cd "$(dirname "$0")/.."

case "${1:-}" in
    "") check="" ;;
    --check) check="--check" ;;
    *)
        echo "usage: scripts/fmt.sh [--check]" >&2
        exit 2
        ;;
esac

packages=""
for manifest in crates/*/Cargo.toml; do
    name="$(sed -n 's/^name *= *"\(.*\)"$/\1/p' "$manifest" | head -n 1)"
    [ -n "$name" ] || { echo "fmt: no package name in $manifest" >&2; exit 1; }
    packages="$packages -p $name"
done

# shellcheck disable=SC2086
if [ -n "$check" ]; then
    cargo fmt $packages -- --check
else
    cargo fmt $packages
fi
