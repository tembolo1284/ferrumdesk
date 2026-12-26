//! Reads the fixture snapshot, which holds journals taken from riskrt's own
//! run artifacts, and checks the rows against what riskrt recorded.

use fd_ledger::{
    Amount, Environment, LedgerFrame, LedgerSource, Section, SnapshotDir, SourceState, MARKER_FILE,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAKER: &str = "gate-run/maker/riskrt.paper";
const TAKER: &str = "gate-run/taker/riskrt.paper";
const BRIDGE: &str = "paper-bridge/paper.riskp";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/snapshot-paper")
}

fn read(root: &Path, environment: Environment) -> LedgerFrame {
    SnapshotDir::new(root, environment).read(SystemTime::now())
}

/// A fresh directory under the test target directory.
fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch directory");
    dir
}

fn mark(dir: &Path, environment: &str) {
    fs::write(
        dir.join(MARKER_FILE),
        format!("ferrumdesk-snapshot-v1 {environment}\n"),
    )
    .expect("write marker");
}

fn usd(atoms: u128) -> Amount {
    Amount::new(atoms, 18).expect("scale")
}

fn btc(atoms: u128) -> Amount {
    Amount::new(atoms, 8).expect("scale")
}

fn source_of(frame: &LedgerFrame, relative: &str) -> usize {
    frame
        .sources
        .iter()
        .position(|source| source.path.ends_with(relative))
        .unwrap_or_else(|| panic!("no source for {relative}"))
}

fn assert_no_rows(frame: &LedgerFrame) {
    assert!(frame.balances.is_empty());
    assert!(frame.positions.is_empty());
    assert!(frame.holds.is_empty());
    assert!(frame.orders.is_empty());
    assert!(frame.alerts.is_empty());
    assert!(frame.fills.rows().is_empty());
}

#[test]
fn every_fixture_journal_loads_and_is_labelled_paper() {
    let frame = read(&fixture(), Environment::Paper);

    assert_eq!(frame.environment, Environment::Paper);
    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert_eq!(frame.sources.len(), 3);
    assert_eq!(frame.loaded_sources(), 3);
    assert!(frame.alerts.is_empty());
    assert!(frame.sources.iter().all(|s| s.modified.is_some()));
    assert!(matches!(frame.fills, Section::Unavailable(_)));
}

#[test]
fn gate_run_buyer_matches_the_recorded_ledger() {
    let frame = read(&fixture(), Environment::Paper);
    let maker = source_of(&frame, MAKER);

    let report = &frame.sources[maker];
    assert_eq!(report.sequence, Some(5));
    assert_eq!(report.journal_clock, Some(1_798_067_881));
    let scope = report.scope.as_ref().expect("scope");
    assert_eq!(scope.account_id, "paper-account-001");
    assert_eq!(scope.portfolio_id, "paper-portfolio-001");

    let cash = frame
        .balances
        .iter()
        .find(|row| row.source == maker)
        .unwrap();
    assert_eq!(cash.currency, "USD");
    assert_eq!(cash.total, usd(6_400_000_000_000_000_000));
    assert_eq!(cash.held, usd(0));
    assert_eq!(cash.available, usd(6_400_000_000_000_000_000));
    assert_eq!(cash.total.to_decimal(2), "6.40");

    let position = frame
        .positions
        .iter()
        .find(|row| row.source == maker)
        .unwrap();
    assert_eq!(position.product, "BTC-USD");
    assert_eq!(position.total, btc(4_000));
    assert_eq!(position.available, btc(4_000));
    assert_eq!(position.total.to_string(), "0.00004000");

    assert!(frame.holds.iter().all(|row| row.source != maker));
    assert!(frame.orders.iter().all(|row| row.source != maker));
}

#[test]
fn gate_run_seller_matches_the_recorded_ledger() {
    let frame = read(&fixture(), Environment::Paper);
    let taker = source_of(&frame, TAKER);

    let cash = frame
        .balances
        .iter()
        .find(|row| row.source == taker)
        .unwrap();
    assert_eq!(cash.total.to_decimal(2), "13.60");
    assert_eq!(cash.available, cash.total);

    let position = frame
        .positions
        .iter()
        .find(|row| row.source == taker)
        .unwrap();
    assert_eq!(position.total, btc(0));
}

#[test]
fn bridge_run_shows_the_active_order_and_its_hold() {
    let frame = read(&fixture(), Environment::Paper);
    let bridge = source_of(&frame, BRIDGE);
    assert_eq!(frame.sources[bridge].sequence, Some(6));
    assert_eq!(frame.sources[bridge].journal_clock, Some(1004));

    let cash = frame
        .balances
        .iter()
        .find(|row| row.source == bridge)
        .unwrap();
    assert_eq!(cash.total.to_decimal(2), "79.80");
    assert_eq!(cash.held.to_decimal(2), "50.50");
    assert_eq!(cash.available.to_decimal(2), "29.30");

    let position = frame
        .positions
        .iter()
        .find(|row| row.source == bridge)
        .unwrap();
    assert_eq!(position.total.to_string(), "0.00040000");
    assert_eq!(position.held, btc(0));

    assert_eq!(frame.holds.len(), 1);
    let hold = &frame.holds[0];
    assert_eq!(hold.source, bridge);
    assert_eq!(hold.client_order_id, "order-2");
    assert_eq!(hold.remaining_lots, 100_000);
    assert_eq!(hold.held_quote, usd(50_500_000_000_000_000_000));
    assert_eq!(hold.held_base, None);

    assert_eq!(frame.orders.len(), 1);
    assert_eq!(frame.orders[0].client_order_id, "order-2");
    assert_eq!(frame.orders[0].remaining_lots, 100_000);
}

#[test]
fn live_mode_refuses_a_snapshot_marked_paper() {
    let frame = read(&fixture(), Environment::Live);

    assert_eq!(frame.environment, Environment::Live);
    assert_eq!(frame.problems.len(), 1);
    assert!(frame.problems[0].contains("marked paper"));
    assert!(frame.sources.is_empty());
    assert_no_rows(&frame);
}

#[test]
fn paper_journal_inside_a_live_snapshot_is_refused() {
    let dir = scratch("paper-journal-in-live");
    mark(&dir, "live");
    fs::copy(fixture().join(MAKER), dir.join("riskrt.paper")).unwrap();

    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.sources.len(), 1);
    assert!(matches!(&frame.sources[0].state, SourceState::Refused(why) if why.contains("paper")));
    assert_eq!(frame.loaded_sources(), 0);
    assert_no_rows(&frame);
}

#[test]
fn directory_without_a_marker_is_not_read() {
    let dir = scratch("no-marker");
    fs::copy(fixture().join(MAKER), dir.join("riskrt.paper")).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.problems.len(), 1);
    assert!(frame.problems[0].contains(MARKER_FILE));
    assert!(frame.sources.is_empty());
    assert_no_rows(&frame);
}

#[test]
fn malformed_marker_is_not_accepted() {
    for text in [
        "",
        "paper",
        "ferrumdesk-snapshot-v1",
        "ferrumdesk-snapshot-v1 PAPER",
        "ferrumdesk-snapshot-v2 paper",
        "ferrumdesk-snapshot-v1 paper live",
    ] {
        let dir = scratch("bad-marker");
        fs::write(dir.join(MARKER_FILE), text).unwrap();
        fs::copy(fixture().join(MAKER), dir.join("riskrt.paper")).unwrap();

        let frame = read(&dir, Environment::Paper);

        assert_eq!(frame.problems.len(), 1, "marker {text:?}");
        assert!(frame.sources.is_empty(), "marker {text:?}");
    }
}

#[test]
fn missing_directory_is_reported_plainly() {
    let dir = scratch("missing").join("not-here");

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.problems.len(), 1);
    assert!(frame.problems[0].contains("missing"));
    assert_no_rows(&frame);
}

#[test]
fn empty_snapshot_says_there_is_no_data() {
    let dir = scratch("empty");
    mark(&dir, "paper");

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.problems, ["no ledger artifacts in this snapshot"]);
    assert_no_rows(&frame);
}

#[test]
fn truncated_copy_is_unreadable_and_shows_no_rows() {
    let dir = scratch("truncated");
    mark(&dir, "paper");
    let bytes = fs::read(fixture().join(BRIDGE)).unwrap();
    fs::write(dir.join("paper.riskp"), &bytes[..bytes.len() - 7]).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.sources.len(), 1);
    assert!(matches!(
        &frame.sources[0].state,
        SourceState::Unreadable(_)
    ));
    assert_no_rows(&frame);
}

#[test]
fn damaged_copy_is_unreadable_and_shows_no_rows() {
    let dir = scratch("damaged");
    mark(&dir, "paper");
    let mut bytes = fs::read(fixture().join(BRIDGE)).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;
    fs::write(dir.join("paper.riskp"), bytes).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.sources.len(), 1);
    assert!(matches!(
        &frame.sources[0].state,
        SourceState::Unreadable(_)
    ));
    assert_no_rows(&frame);
}

#[test]
fn one_bad_copy_does_not_hide_a_good_one() {
    let dir = scratch("mixed");
    mark(&dir, "paper");
    fs::copy(fixture().join(MAKER), dir.join("a-good.paper")).unwrap();
    let bytes = fs::read(fixture().join(BRIDGE)).unwrap();
    fs::write(dir.join("b-short.riskp"), &bytes[..bytes.len() - 7]).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.sources.len(), 2);
    assert_eq!(frame.loaded_sources(), 1);
    assert_eq!(frame.balances.len(), 1);
    assert_eq!(frame.balances[0].source, 0);
    assert_eq!(frame.balances[0].total.to_decimal(2), "6.40");
}

#[test]
fn files_that_are_not_ledger_artifacts_are_ignored() {
    let dir = scratch("other-files");
    mark(&dir, "paper");
    fs::write(dir.join("orders.journal"), b"0123456789abcdef not ours\n").unwrap();
    fs::write(dir.join("tiny"), b"abc").unwrap();
    fs::copy(fixture().join(MAKER), dir.join("riskrt.paper")).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert!(frame.problems.is_empty());
    assert_eq!(frame.sources.len(), 1);
    assert_eq!(frame.loaded_sources(), 1);
}

#[cfg(unix)]
#[test]
fn symlinks_are_never_followed() {
    let dir = scratch("symlink");
    mark(&dir, "paper");
    std::os::unix::fs::symlink(fixture().join(MAKER), dir.join("riskrt.paper")).unwrap();
    std::os::unix::fs::symlink(fixture().join("gate-run"), dir.join("linked-dir")).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert!(frame.sources.is_empty());
    assert_no_rows(&frame);
}

#[test]
fn reading_leaves_every_snapshot_byte_unchanged() {
    let dir = scratch("unchanged");
    mark(&dir, "paper");
    for (from, to) in [(MAKER, "maker.paper"), (BRIDGE, "bridge.riskp")] {
        fs::copy(fixture().join(from), dir.join(to)).unwrap();
    }
    let listing = |dir: &Path| {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let before = (
        listing(&dir),
        fs::read(dir.join("maker.paper")).unwrap(),
        fs::read(dir.join("bridge.riskp")).unwrap(),
    );

    let first = read(&dir, Environment::Paper);
    let second = read(&dir, Environment::Paper);

    assert_eq!(first.balances, second.balances);
    assert_eq!(first.positions, second.positions);
    let after = (
        listing(&dir),
        fs::read(dir.join("maker.paper")).unwrap(),
        fs::read(dir.join("bridge.riskp")).unwrap(),
    );
    assert_eq!(before, after);
}

#[cfg(unix)]
#[test]
fn read_only_copies_can_be_read() {
    use std::os::unix::fs::PermissionsExt;

    let dir = scratch("read-only");
    mark(&dir, "paper");
    let copy = dir.join("riskrt.paper");
    fs::copy(fixture().join(MAKER), &copy).unwrap();
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o444)).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.loaded_sources(), 1);
    fs::set_permissions(&copy, fs::Permissions::from_mode(0o644)).unwrap();
}
