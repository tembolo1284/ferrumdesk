#!/usr/bin/env bash
# Package the Ferrumdesk live Planck test for a Linux x86-64 client host.
set -euo pipefail

repo_root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
target=x86_64-unknown-linux-musl
output="${1:-${repo_root}/target/faraday/planck-live-linux-amd64}"

if (( $# > 1 )); then
    printf 'Usage: %s [output-path]\n' "$0" >&2
    exit 2
fi

messages="$(mktemp)"
trap 'rm -f -- "$messages"' EXIT

cargo test \
    --manifest-path "${repo_root}/Cargo.toml" \
    --locked --release --target "$target" \
    -p fd-portfolio --test planck_live --no-run \
    --message-format=json-render-diagnostics >"$messages"

executable="$(python3 - "$messages" <<'PY'
import json
import sys

executables = set()
with open(sys.argv[1], encoding="utf-8") as messages:
    for line in messages:
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        target = message.get("target", {})
        if (
            message.get("reason") == "compiler-artifact"
            and target.get("name") == "planck_live"
            and "test" in target.get("kind", [])
            and message.get("executable")
        ):
            executables.add(message["executable"])

if len(executables) != 1:
    raise SystemExit(f"Expected one planck_live executable, found {len(executables)}")
print(executables.pop())
PY
)"

program_headers="$(readelf -lW "$executable")"
dynamic_section="$(readelf -dW "$executable")"
if [[ "$program_headers" == *INTERP* || "$dynamic_section" == *'(NEEDED)'* ]]; then
    printf 'Expected a static executable: %s\n' "$executable" >&2
    exit 1
fi

tests="$("$executable" --list)"
if ! grep -Fxq 'live_two_client_partial_fill: test' <<<"$tests"; then
    printf 'Expected live_two_client_partial_fill in the packaged binary\n' >&2
    exit 1
fi

mkdir -p -- "$(dirname -- "$output")"
install -m 0755 -T -- "$executable" "$output"
sha256sum -- "$output"
