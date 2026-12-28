#!/usr/bin/env bash
# Tests desk-live.sh with stand-in programs. It starts no real watcher,
# reads no key, contacts nothing and opens no window.
set -euo pipefail

script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)/desk-live.sh"
work="$(mktemp -d)"
trap 'pkill -f "$work/bin/" 2>/dev/null || true; rm -rf "$work"' EXIT

fail() { printf 'FAIL: %s\n' "$*" >&2; exit 1; }
pass() { printf 'ok   %s\n' "$*"; }

mkdir -p "$work/bin" "$work/pauli" "$work/riskrt"
printf 'not a key\n' >"$work/key.env"
printf '{}\n' >"$work/policy.json"

# Stand-ins that print their arguments and then idle like a watcher.
for name in desk_observation desk_exposure; do
    cat >"$work/bin/$name" <<'STAND_IN'
#!/usr/bin/env bash
echo "$(basename "$0") $*"
while :; do sleep 1; done
STAND_IN
done
# The stand-in window records its arguments and closes after a moment.
cat >"$work/bin/window" <<'STAND_IN'
#!/usr/bin/env bash
echo "$*" >"$(dirname "$0")/../window-args"
sleep 1
STAND_IN
chmod +x "$work/bin/desk_observation" "$work/bin/desk_exposure" "$work/bin/window"

export DESK_LIVE_SNAPSHOT="$work/snapshots/live"
export DESK_POLICY="$work/policy.json"
export DESK_PAULI_REPO="$work/pauli"
export DESK_RISKRT_REPO="$work/riskrt"
export DESK_CREDENTIALS="$work/key.env"
export DESK_OBSERVATION_BIN="$work/bin/desk_observation"
export DESK_EXPOSURE_BIN="$work/bin/desk_exposure"
export DESK_WINDOW_BIN="$work/bin/window"
unset DESK_MARKS DESK_WATCH_SECONDS DESK_LOG_DIR
logs="$work/snapshots/logs"

watchers() { pgrep -f "$work/bin/desk_" >/dev/null 2>&1; }

# 1. --check says what it would do and starts nothing.
out="$(bash "$script" --check)"
grep -q 'pauli watcher   to start' <<<"$out" || fail "check did not plan the pauli watcher: $out"
grep -q 'riskrt watcher  to start' <<<"$out" || fail "check did not plan the riskrt watcher: $out"
grep -q 'nothing was built or started' <<<"$out" || fail "check did not say it started nothing"
[ ! -e "$logs" ] || fail "check wrote logs"
if watchers; then fail "check started a watcher"; fi
pass "check plans and starts nothing"

# 2. Setup mistakes are refused before anything starts.
if out="$(DESK_CREDENTIALS="$work/missing.env" bash "$script" 2>&1)"; then fail "a missing key file was accepted"; fi
grep -q 'key file not found' <<<"$out" || fail "wrong reason for a missing key file: $out"
if out="$(DESK_POLICY="$DESK_LIVE_SNAPSHOT/policy.json" bash "$script" 2>&1)"; then fail "a limits file in the snapshot was accepted"; fi
if out="$(DESK_WATCH_SECONDS=5 bash "$script" 2>&1)"; then fail "a 5 second interval was accepted"; fi
mkdir -p "$work/paper"
printf 'ferrumdesk-snapshot-v1 paper\n' >"$work/paper/DESK_SNAPSHOT"
if out="$(DESK_LIVE_SNAPSHOT="$work/paper" bash "$script" 2>&1)"; then fail "a paper snapshot was accepted"; fi
grep -q 'not a live snapshot directory' <<<"$out" || fail "wrong reason for a paper snapshot: $out"
if watchers; then fail "a refused start left a watcher running"; fi
[ ! -e "$work/window-args" ] || fail "a refused start opened the window"
pass "setup mistakes are refused and start nothing"

# 3. A full run starts both watchers, opens the window, and stops the
#    watchers when the window closes.
bash "$script" >"$work/run.out" 2>&1 || fail "the run failed: $(cat "$work/run.out")"
[ "$(cat "$work/window-args")" = "--ledger $DESK_LIVE_SNAPSHOT --env live" ] || fail "window arguments: $(cat "$work/window-args")"
grep -qx "desk_observation live $work/key.env $DESK_LIVE_SNAPSHOT --watch 15 --marks BTC-USD,ETH-USD,SOL-USD" "$logs/pauli-watch.log" \
    || fail "pauli watcher arguments: $(cat "$logs/pauli-watch.log")"
grep -qx "desk_exposure publish $DESK_LIVE_SNAPSHOT $work/policy.json --watch 15" "$logs/riskrt-watch.log" \
    || fail "riskrt watcher arguments: $(cat "$logs/riskrt-watch.log")"
grep -q 'stopped the watchers started here' "$work/run.out" || fail "the run did not report stopping its watchers"
if watchers; then fail "watchers were left running after the window closed"; fi
pass "a run starts both watchers and stops them with the window"

# 4. Watchers that are already running are neither started twice nor stopped.
bash "$script" --no-desk >"$work/watch.out" 2>&1 &
keeper=$!
for _ in $(seq 1 50); do
    grep -q 'Ctrl-C stops them' "$work/watch.out" 2>/dev/null && break
    sleep 0.2
done
grep -q 'Ctrl-C stops them' "$work/watch.out" || fail "--no-desk did not start: $(cat "$work/watch.out")"
before="$(pgrep -f "$work/bin/desk_" | sort | tr '\n' ' ')"
out="$(bash "$script" --check)"
[ "$(grep -c 'already running' <<<"$out")" = "2" ] || fail "running watchers were not recognised: $out"
rm -f "$work/window-args"
bash "$script" >"$work/second.out" 2>&1 || fail "the second run failed: $(cat "$work/second.out")"
[ -f "$work/window-args" ] || fail "the second run did not open the window"
if grep -q 'stopped the watchers' "$work/second.out"; then fail "the second run stopped watchers it did not start"; fi
[ "$(pgrep -f "$work/bin/desk_" | sort | tr '\n' ' ')" = "$before" ] || fail "the second run changed the running watchers"
kill "$keeper"
wait "$keeper" 2>/dev/null || true
if watchers; then fail "--no-desk left watchers running after it was stopped"; fi
pass "running watchers are reused and left alone"

echo "desk-live tests passed"
