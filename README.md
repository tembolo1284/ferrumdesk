# ferrumdesk

A Rust trader desk with two modes. Both run on your own machine as a desktop
window (egui).

| Mode | Command | What it is |
| --- | --- | --- |
| Local rates desk | `cargo run -p ferrumdesk` | Its own engine, a sim feed, rates pricing and a position blotter. The default |
| Read-only ledger | `cargo run -p ferrumdesk -- --ledger <dir> --env paper\|live` | Shows crypto ledger state that riskrt and pauli recorded. It sends no orders and computes nothing |

## Requirements

- Rust 1.97.0, pinned in `rust-toolchain.toml`.
- `ferrumquant` and `riskrt` checked out next to this repository.
- For live balances, `pauli` with its `desk_observation` example. The desk
  does not link pauli. It only reads the file pauli publishes.

## Local rates desk

`cargo run -p ferrumdesk` reads `config/desk.toml` and
`config/instruments.toml`, starts the embedded engine on the sim feed and
opens the rates views. Add `--features fq` to bootstrap with ferrumquant.
Without that feature it uses the built-in demo pricers.

## Read-only ledger

The ledger mode displays what another system recorded. It never writes and
never prices. Amounts stay exact integers until they become text. The only
arithmetic on money is one check: an observed wallet whose total is not
exactly its available plus its held amount is rejected as damaged.

It reads a snapshot directory and refuses any directory without a
`DESK_SNAPSHOT` marker, so it cannot be pointed at files that riskrt or
pauli write to by accident. `--env` is required and must match the marker
and every artifact inside. The window carries a PAPER or LIVE banner for its
whole life, and the two are never shown together.

### Live balances from Coinbase

pauli reads the venue with a View-only key and publishes the latest wallet
balances. From the pauli root:

    cargo run --offline --locked -p pauli-submit --example desk_observation -- \
        live .env_dev ~/desk-snapshots/live --watch 15

Then, from this repository:

    cargo run -p ferrumdesk -- --ledger ~/desk-snapshots/live --env live

USD is shown under Balances and every other wallet under Positions, each
with total, held and available as pauli recorded them. Age runs from the
moment pauli finished reading the venue. If the watcher stops, the rows turn
STALE after `--max-age-secs` (default 120). A wallet pauli could not read is
raised as an alert and its balance is not shown. A wallet the venue reports
as not ready to trade is shown under Positions in red when pauli gives its
amounts. It is part of no risk number.

Add `--marks BTC-USD,ETH-USD,SOL-USD` to that pauli command to publish
prices as well. They appear on the Marks tab as bid and ask from the venue's
public top of book. Each mark has its own age, measured from the earlier of
the venue's book time and pauli's request. A product pauli could not price
is listed with the reason. Marks are reference prices: the desk computes no
mid, spread or value from them.

Add `--history BTC-USD,ETH-USD,SOL-USD` to publish the venue's open orders
and recent fills as well, as `pauli/coinbase-history.json`. They appear on
the Working orders and Fills tabs. An open order shows its product, side,
status and filled size. Fills are listed newest first with the venue's
price, size and commission, and a fill the venue sized in quote currency
says so. Both tabs name the products covered, count the fills pauli did not
list, and name any product pauli could not read. The desk derives nothing
from a fill: no value, no position and no P&L.

riskrt can add an exposure summary to the same directory, as
`riskrt/crypto-exposure.json`: the value of each product in your limits
file against its limit, computed by riskrt. The file may name BTC, ETH, SOL,
ADA, XRP and LINK. See `docs/desk-exposure.md` in the riskrt repo.
The desk reads and checks that file and shows it on the Risk tab: quantity,
mark, value, limit, share of the limit used and share of the gross for each
product, then the gross line. A breached limit and a product riskrt could
not measure are stated in red. Wallets outside the summary are named. The
desk computes none of these numbers.

Started with `--portfolio`, riskrt also states what the covered holdings and
the cash are worth. The Risk tab shows that as the worth at the bid, with the
holdings by product and the cash. It is priced at the bid and rounded down,
so it sits below the exposure, which is priced at the ask and rounded up.
riskrt states it only when every covered product and the cash are measured.
Otherwise the tab says no worth is stated, and why. It is not a P&L: there
is no cost in it.

riskrt's limits file can name wallets to count as cash, for example
`"cash_at_par": ["USDC"]`. riskrt then counts each unit in them as one
dollar and adds them to the worth. The Risk tab shows that amount apart
from the holdings and the cash, and says it is the limits file's own price
with no market price behind it. It changes no exposure and no limit.

### One command for the live desk

    scripts/desk-live.sh

It builds what is needed, starts pauli's watcher with marks, open orders
and fills for BTC, ETH, SOL, ADA, XRP and LINK, starts riskrt's exposure
watcher with `--portfolio`, and opens the LIVE window. Closing the window
stops the watchers it started. A watcher that is already publishing into
the snapshot directory is left alone. If it
was started without `--history`, the script says so, and orders and fills
stay empty until that watcher is stopped and started again.
`DESK_HISTORY=none` leaves orders and fills out. A riskrt watcher started
without `--portfolio` is named the same way, and the Risk tab shows no worth
until it is restarted.

Both windows draw at 1.15 times egui's own size and open at 1600 by 940.
Ctrl with + or - changes the size while a window is open, and Ctrl with 0
goes back to egui's own size. The choice is not kept for the next run.

`--no-desk` runs the watchers only, and `--check` says what would be started
without starting anything. Paths, products and the interval are environment
variables, listed by `scripts/desk-live.sh --help`. The script never reads
the key file. It passes the path to pauli. Watcher output goes to
`~/desk-snapshots/logs`, and those lines carry no amounts.

### Paper journals from riskrt

Copy riskrt paper journals into a snapshot with:

    scripts/paper-snapshot.sh <riskrt-run-or-artifacts-dir> ~/desk-snapshots/paper --watch 5

Then, in another terminal:

    cargo run -p ferrumdesk -- --ledger ~/desk-snapshots/paper --env paper

Here age runs from when the copy was written.

### Fixtures

To see the window without any run of your own:

    cargo run -p ferrumdesk -- --ledger crates/fd-ledger/fixtures/snapshot-paper --env paper
    cargo run -p ferrumdesk -- --ledger crates/fd-ledger/fixtures/snapshot-observation --env paper

The second holds pauli's fictional observation, history and marks and
riskrt's fictional exposure summary. All four are labelled fictional and are
refused in live mode.

### Views and limits

Views: balances, positions, marks, risk, holds, working orders, fills and
sources. Every row names its source and its age. Missing, refused and unreadable sources
are listed with the reason.

A cell shows cash to two decimals, a quantity to eight and a price to at
most eight. Digits past that are cut, never rounded. The cut is marked with an ellipsis and
hovering the amount shows every digit.

What it does not show yet:

- The price, size and time of a working order. pauli's history read does
  not carry them yet.
- Orders and fills in products pauli was not asked for, and fills older
  than pauli lists.
- Per-order holds for a live venue. No source publishes them.
- Paper fills. riskrt does not expose them to read-only inspection.
- P&L. Values and limit use are shown only as riskrt measured them, and
  only for the products in your limits file. The desk computes nothing
  from marks.
- Venues other than Coinbase spot.

`cargo run -p fd-ledger --example ledger_dump -- <dir> --env paper|live`
prints the same data as text. Add `--counts-only` to leave out every amount.

## Checks

    scripts/ci.sh

That one script runs every check: the fixtures against their digests and
against their owners' files, `scripts/fmt.sh --check`, the lock file, the
workspace tests, strict clippy, the fixture dump and the launcher tests. It
needs ferrumquant, riskrt and pauli checked out beside this repository.

CI runs the same script on every push to main and on every pull request. It
checks the three repositories out at the revisions named in `ci/siblings`,
so a change that needs a newer one of them moves its hash there.

Every crate here is rustfmt-formatted. `scripts/fmt.sh` formats them, and
with `--check` it only reports. Do not run `cargo fmt --all` here: it also
reformats the path dependencies in riskrt and ferrumquant.
