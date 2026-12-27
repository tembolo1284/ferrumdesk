# ferrumdesk

A Rust trader desk with two modes. Both run on your own machine as a desktop
window (egui).

| Mode | Command | What it is |
| --- | --- | --- |
| Local rates desk | `cargo run -p ferrumdesk` | Its own engine, a sim feed, rates pricing and a position blotter. The default |
| Read-only ledger | `cargo run -p ferrumdesk -- --ledger <dir> --env paper` | Shows crypto ledger state that riskrt recorded. It sends no orders and computes nothing |

## Requirements

- Rust 1.97.0, pinned in `rust-toolchain.toml`.
- `ferrumquant` and `riskrt` checked out next to this repository.

## Local rates desk

`cargo run -p ferrumdesk` reads `config/desk.toml` and
`config/instruments.toml`, starts the embedded engine on the sim feed and
opens the rates views. Add `--features fq` to bootstrap with ferrumquant.
Without that feature it uses the built-in demo pricers.

## Read-only ledger

The ledger mode displays what another system recorded. It never writes, never
prices and never does arithmetic on money. Amounts stay exact integers until
they become text.

It reads a snapshot directory, which is a copy. It must not be pointed at
files that riskrt or pauli write to, so it refuses any directory without a
`DESK_SNAPSHOT` marker. Make a snapshot of riskrt paper journals with:

    scripts/paper-snapshot.sh <riskrt-run-or-artifacts-dir> ~/desk-snapshots/paper --watch 5

Then, in another terminal:

    cargo run -p ferrumdesk -- --ledger ~/desk-snapshots/paper --env paper

To see it without any run of your own, use the fixture snapshot:

    cargo run -p ferrumdesk -- --ledger crates/fd-ledger/fixtures/snapshot-paper --env paper

`--env` is required and must match the snapshot. The window carries a PAPER
or LIVE banner for its whole life, and the two are never shown together.

Views: balances, positions, holds, working orders, fills and sources. Every
row names its source and the age of its copy. A copy older than
`--max-age-secs` (default 120) is marked STALE. Missing, refused and
unreadable sources are listed with the reason.

What it does not show yet:

- Live data. No live source exists, so `--env live` shows no data.
- Paper fills. riskrt does not expose them to read-only inspection.
- Prices, values, P&L or risk numbers.
- Venue-level order state. A working order is the one riskrt holds a
  reservation for.

`cargo run -p fd-ledger --example ledger_dump -- <dir> --env paper` prints
the same data as text.

## Checks

    cargo test --workspace
    cargo clippy --workspace --all-targets -- -D warnings
    cargo fmt -p fd-ledger -- --check

The older crates are not rustfmt-formatted yet. Do not run `cargo fmt --all`
here: it also reformats the path dependencies in riskrt and ferrumquant.
