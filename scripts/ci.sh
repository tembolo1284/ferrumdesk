#!/usr/bin/env bash
# Every check this repository has to pass. CI runs exactly this script.
#
# It needs ferrumquant, riskrt and pauli checked out beside this repository.
# It reads no credentials, contacts no venue and changes no file outside
# target/.
set -uo pipefail

cd "$(dirname "$0")/.."
parent="$(cd .. && pwd -P)"
fixtures="crates/fd-ledger/fixtures"
observation="$fixtures/snapshot-observation"
pauli_fixtures="$parent/pauli/crates/pauli-submit/fixtures"
riskrt_fixture="$parent/riskrt/integrations/pauli/fixtures/desk/desk-exposure-v1.json"
logs="$PWD/target/ci-logs"
rm -rf "$logs"
mkdir -p "$logs"
failed=""
ran=0

check() {
    name="$1"
    shift
    ran=$((ran + 1))
    if "$@" >"$logs/$name.log" 2>&1; then
        echo "PASS  $name"
    else
        echo "FAIL  $name"
        failed="$failed $name"
    fi
}

# The fixtures are the files their digests were recorded for.
fixture_digests() {
    (cd "$fixtures" && { sha256sum -c SHA256SUMS 2>/dev/null || shasum -a 256 -c SHA256SUMS; })
}

# Every fixture is its owner's own file, byte for byte.
fixture_from_owners() {
    cmp "$observation/pauli/coinbase-accounts.json" "$pauli_fixtures/desk-observation-v1.json" || return 1
    cmp "$observation/pauli/coinbase-marks.json" "$pauli_fixtures/desk-marks-v1.json" || return 1
    cmp "$observation/pauli/coinbase-history.json" "$pauli_fixtures/desk-history-v1.json" || return 1
    cmp "$observation/riskrt/crypto-exposure.json" "$riskrt_fixture"
}

dump() {
    cargo run --quiet --locked -p fd-ledger --example ledger_dump -- "$@"
}

# The fictional fixture reads as paper with these amounts, and is refused
# as live.
dump_fixture() {
    dump "$observation" --env paper >"$logs/fixture-paper.txt" || return 1
    grep -q 'USD  total 1275.75  held 25.00  available 1250.75' "$logs/fixture-paper.txt" || return 1
    grep -q 'BTC-USD  bid 100000.00  ask 100000.01' "$logs/fixture-paper.txt" || return 1
    grep -q 'gross  2700.02 USD, 5401 bps of limit 5000.00' "$logs/fixture-paper.txt" || return 1
    grep -q 'fill  2026-12-26T15:58:00.125Z  BTC-USD BUY  price 99950  size 0.0010  commission 0.5997' "$logs/fixture-paper.txt" || return 1
    if dump "$observation" --env live >"$logs/fixture-live.txt"; then return 1; fi
    grep -q 'PROBLEM' "$logs/fixture-live.txt"
}

# The launcher with stand-in programs: no real watcher, key or window.
desk_live_test() {
    bash -n scripts/desk-live.sh && bash scripts/desk-live-test.sh
}

check fixture-digests fixture_digests
check fixture-from-owners fixture_from_owners
check format bash scripts/fmt.sh --check
check lock cargo metadata --locked --format-version 1
check tests cargo test --locked --workspace
check clippy cargo clippy --locked --workspace --all-targets -- -D warnings
check dump-fixture dump_fixture
check desk-live-test desk_live_test

for name in $failed; do
    echo
    echo "-- FAILED $name, last 40 lines of its log"
    tail -n 40 "$logs/$name.log"
done

echo
if [ -z "$failed" ]; then
    echo "ci: all $ran checks passed"
else
    echo "ci: failed:$failed"
    exit 1
fi
