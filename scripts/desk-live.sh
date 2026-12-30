#!/usr/bin/env bash
# Start the live desk with one command: pauli's watcher for balances,
# prices, open orders and fills, riskrt's exposure watcher, then the
# read-only ledger window. Closing the window stops the watchers this
# script started.
#
# The script reads no credentials. It hands the path of pauli's key file to
# pauli, which is the only program that opens it.
set -euo pipefail

usage() {
    cat <<'USAGE'
usage: desk-live.sh [--no-desk | --check]

  (no option)  build, start both watchers, open the LIVE ledger window.
               Closing the window stops the watchers started here.
  --no-desk    watchers only, until Ctrl-C.
  --check      say what would be started. Builds and starts nothing.

A watcher that already publishes into the snapshot directory is left
alone: it is not started twice and not stopped at the end.

Settings, as environment variables:
  DESK_LIVE_SNAPSHOT   snapshot directory      ~/desk-snapshots/live
  DESK_POLICY          riskrt limits file      ~/desk-snapshots/exposure-policy.json
  DESK_PAULI_REPO      pauli checkout          ../pauli beside this repository
  DESK_RISKRT_REPO     riskrt checkout         ../riskrt beside this repository
  DESK_CREDENTIALS     pauli View-only key     .env_dev in the pauli checkout
  DESK_MARKS           products to price       BTC-USD,ETH-USD,SOL-USD,
                                               ADA-USD,XRP-USD,LINK-USD
  DESK_HISTORY         orders and fills for    the DESK_MARKS products, at most 8.
                                               none leaves them out
  DESK_WATCH_SECONDS   seconds between reads   15
  DESK_LOG_DIR         watcher logs            logs/ beside the snapshot directory
USAGE
}

say() { printf 'desk-live: %s\n' "$*"; }
die() { printf 'desk-live: %s\n' "$*" >&2; exit 1; }

mode="run"
case "${1:-}" in
    "") ;;
    --no-desk) mode="watch" ;;
    --check) mode="check" ;;
    -h | --help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac
[ $# -le 1 ] || { usage >&2; exit 2; }

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
parent="$(dirname "$here")"

SNAPSHOT="${DESK_LIVE_SNAPSHOT:-$HOME/desk-snapshots/live}"
POLICY="${DESK_POLICY:-$HOME/desk-snapshots/exposure-policy.json}"
PAULI="${DESK_PAULI_REPO:-$parent/pauli}"
RISKRT="${DESK_RISKRT_REPO:-$parent/riskrt}"
CREDENTIALS="${DESK_CREDENTIALS:-$PAULI/.env_dev}"
MARKS="${DESK_MARKS:-BTC-USD,ETH-USD,SOL-USD,ADA-USD,XRP-USD,LINK-USD}"
HISTORY="${DESK_HISTORY:-$MARKS}"
EVERY="${DESK_WATCH_SECONDS:-15}"
LOG_DIR="${DESK_LOG_DIR:-$(dirname "$SNAPSHOT")/logs}"

# For the tests only: programs to run in place of the built ones.
OBSERVATION_BIN="${DESK_OBSERVATION_BIN:-}"
EXPOSURE_BIN="${DESK_EXPOSURE_BIN:-}"
WINDOW_BIN="${DESK_WINDOW_BIN:-}"

# ---- checks before anything is started -------------------------------------
case "$EVERY" in
    "" | *[!0-9]*) die "DESK_WATCH_SECONDS must be a whole number, got '$EVERY'" ;;
esac
[ "$EVERY" -ge 10 ] && [ "$EVERY" -le 3600 ] || die "DESK_WATCH_SECONDS must be between 10 and 3600"
if [ "$HISTORY" != "none" ]; then
    commas="${HISTORY//[!,]/}"
    [ "${#commas}" -lt 8 ] || die "DESK_HISTORY names more than 8 products, and pauli takes at most 8. Shorten the list, or set it to none."
fi
[ -d "$PAULI" ] || die "pauli checkout not found at $PAULI. Set DESK_PAULI_REPO."
[ -d "$RISKRT" ] || die "riskrt checkout not found at $RISKRT. Set DESK_RISKRT_REPO."
[ -f "$CREDENTIALS" ] || die "pauli key file not found at $CREDENTIALS. Set DESK_CREDENTIALS."
[ -f "$POLICY" ] || die "limits file not found at $POLICY. Set DESK_POLICY. Its format is in riskrt's docs/desk-exposure.md."
case "$POLICY" in
    "$SNAPSHOT"/*) die "the limits file must sit outside the snapshot directory" ;;
esac
if [ -e "$SNAPSHOT" ]; then
    [ -d "$SNAPSHOT" ] || die "$SNAPSHOT is not a directory"
    marker="$(cat "$SNAPSHOT/DESK_SNAPSHOT" 2>/dev/null || true)"
    [ "$marker" = "ferrumdesk-snapshot-v1 live" ] || die "$SNAPSHOT is not a live snapshot directory (marker: '${marker:-none}'). Nothing was started."
fi

# The process id of a watcher that already publishes into this snapshot.
running() {
    pgrep -af "$1" 2>/dev/null | grep -F -- " $SNAPSHOT" | head -n 1 | cut -d' ' -f1 || true
}
pauli_pid="$(running 'desk_observation( --)? live ')"
riskrt_pid="$(running 'desk_exposure( --)? publish ')"

# A pauli watcher started without --history publishes no orders and fills.
pauli_note="left alone"
if [ -n "$pauli_pid" ] && [ "$HISTORY" != "none" ]; then
    pauli_line="$(pgrep -af 'desk_observation( --)? live ' 2>/dev/null | grep -F -- " $SNAPSHOT" | head -n 1 || true)"
    case "$pauli_line " in
        *" --history "*) ;;
        *) pauli_note="left alone. It was started without --history, so orders and fills stay empty until it is stopped and started again" ;;
    esac
fi

# A riskrt watcher started without --portfolio states no worth.
riskrt_note="left alone"
if [ -n "$riskrt_pid" ]; then
    riskrt_line="$(pgrep -af 'desk_exposure( --)? publish ' 2>/dev/null | grep -F -- " $SNAPSHOT" | head -n 1 || true)"
    case "$riskrt_line " in
        *" --portfolio "*) ;;
        *) riskrt_note="left alone. It was started without --portfolio, so the Risk tab shows no worth until it is stopped and started again" ;;
    esac
fi

say "snapshot     $SNAPSHOT"
say "key file     $CREDENTIALS (path only, never read here)"
say "limits       $POLICY"
say "marks        $MARKS, every $EVERY seconds"
if [ "$HISTORY" = "none" ]; then
    say "history      off, DESK_HISTORY is none"
else
    say "history      open orders and recent fills for $HISTORY"
fi
say "logs         $LOG_DIR"
if [ -n "$pauli_pid" ]; then
    say "pauli watcher   already running (pid $pauli_pid), $pauli_note"
else
    say "pauli watcher   to start"
fi
if [ -n "$riskrt_pid" ]; then
    say "riskrt watcher  already running (pid $riskrt_pid), $riskrt_note"
else
    say "riskrt watcher  to start"
fi
if [ "$mode" = "check" ]; then
    say "check only: nothing was built or started"
    exit 0
fi

# ---- build -----------------------------------------------------------------
target_dir() {
    (cd "$1" && shift && cargo metadata --offline --no-deps --format-version 1 "$@" \
        | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
}
if [ -z "$pauli_pid" ] && [ -z "$OBSERVATION_BIN" ]; then
    say "building the pauli watcher"
    (cd "$PAULI" && cargo build --offline --locked -p pauli-submit --example desk_observation) \
        || die "could not build the pauli watcher"
    OBSERVATION_BIN="$(target_dir "$PAULI")/debug/examples/desk_observation"
fi
if [ -z "$riskrt_pid" ] && [ -z "$EXPOSURE_BIN" ]; then
    say "building the riskrt watcher"
    (cd "$RISKRT" && cargo build --offline --locked --manifest-path integrations/pauli/Cargo.toml --example desk_exposure) \
        || die "could not build the riskrt watcher"
    EXPOSURE_BIN="$(target_dir "$RISKRT" --manifest-path integrations/pauli/Cargo.toml)/debug/examples/desk_exposure"
fi
if [ "$mode" = "run" ] && [ -z "$WINDOW_BIN" ]; then
    say "building the desk"
    (cd "$here" && cargo build --locked -p ferrumdesk) || die "could not build the desk"
    WINDOW_BIN="$(target_dir "$here")/debug/ferrumdesk"
fi

# ---- start -----------------------------------------------------------------
STARTED=""
cleanup() {
    trap - EXIT INT TERM
    for pid in $STARTED; do kill "$pid" 2>/dev/null || true; done
    for pid in $STARTED; do wait "$pid" 2>/dev/null || true; done
    [ -z "$STARTED" ] || say "stopped the watchers started here"
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mkdir -p "$LOG_DIR"
start() {
    name="$1"
    dir="$2"
    log="$LOG_DIR/$3"
    shift 3
    [ ! -f "$log" ] || mv -f "$log" "$log.previous"
    (cd "$dir" && exec "$@") >"$log" 2>&1 &
    STARTED="$STARTED $!"
    say "$name started (pid $!), log $log"
}
if [ -z "$pauli_pid" ]; then
    set -- "$OBSERVATION_BIN" live "$CREDENTIALS" "$SNAPSHOT" --watch "$EVERY" --marks "$MARKS"
    [ "$HISTORY" = "none" ] || set -- "$@" --history "$HISTORY"
    start "pauli watcher" "$PAULI" pauli-watch.log "$@"
fi
if [ -z "$riskrt_pid" ]; then
    start "riskrt watcher" "$RISKRT" riskrt-watch.log \
        "$EXPOSURE_BIN" publish "$SNAPSHOT" "$POLICY" --portfolio --watch "$EVERY"
fi

# A watcher that refuses its setup exits at once. Say so now, not later.
sleep 2
for pid in $STARTED; do
    if ! kill -0 "$pid" 2>/dev/null; then
        tail -n 5 "$LOG_DIR"/pauli-watch.log "$LOG_DIR"/riskrt-watch.log 2>/dev/null >&2 || true
        die "a watcher stopped right after it started. Its last lines are above."
    fi
done

if [ "$mode" = "watch" ]; then
    [ -n "$STARTED" ] || { say "both watchers were already running. Nothing to do."; exit 0; }
    say "watchers running. Ctrl-C stops them."
    wait
    exit 0
fi

say "opening the LIVE window. Close it to stop."
status=0
(cd "$here" && "$WINDOW_BIN" --ledger "$SNAPSHOT" --env live) || status=$?
exit "$status"
