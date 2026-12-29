//! Reads pauli's public marks through a snapshot directory.
//!
//! The paper fixture is pauli's own fictional marks file, byte for byte.
//! Live cases are built here from those fictional prices and sealed the
//! way pauli seals them.

use fd_ledger::{
    Environment, Freshness, LedgerFrame, LedgerSource, Origin, SnapshotDir, SourceState,
    MARKER_FILE,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MARKS: &str = "pauli/coinbase-marks.json";
const BALANCES: &str = "pauli/coinbase-accounts.json";
/// The fixture's BTC book time, the earliest clock in the file.
const BTC_AS_OF_MS: u64 = 1_798_300_800_850;
const LIMIT: Duration = Duration::from_secs(120);

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/snapshot-observation")
}

fn fixture_text(relative: &str) -> String {
    fs::read_to_string(fixture().join(relative)).unwrap()
}

fn fixture_body(relative: &str) -> Value {
    serde_json::from_str::<Value>(&fixture_text(relative)).unwrap()["body"].clone()
}

/// pauli's seal: SHA-256 of the body as compact JSON with sorted keys.
fn seal(schema: &str, body: &Value) -> String {
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(body).unwrap()));
    let document = json!({"schema": schema, "body_sha256": digest, "body": body});
    serde_json::to_string_pretty(&document).unwrap()
}

fn live_marks() -> Value {
    let mut body = fixture_body(MARKS);
    body["environment"] = json!("live");
    body
}

fn live_balances() -> String {
    let mut body = fixture_body(BALANCES);
    body["environment"] = json!("live");
    seal("pauli.desk-observation.v1", &body)
}

/// A fresh snapshot directory holding the given files under `pauli/`.
fn snapshot(name: &str, marker: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("pauli")).unwrap();
    fs::write(
        dir.join(MARKER_FILE),
        format!("ferrumdesk-snapshot-v1 {marker}\n"),
    )
    .unwrap();
    for (relative, text) in files {
        fs::write(dir.join(relative), text).unwrap();
    }
    dir
}

fn at(seconds_after_btc_mark: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(BTC_AS_OF_MS) + Duration::from_secs(seconds_after_btc_mark)
}

fn read(root: &Path, environment: Environment) -> LedgerFrame {
    SnapshotDir::new(root, environment).read(at(10))
}

fn marks_source(frame: &LedgerFrame) -> usize {
    frame
        .sources
        .iter()
        .position(|source| source.path.ends_with(MARKS))
        .expect("a marks source")
}

#[test]
fn pauli_fixture_marks_are_shown_as_fictional_paper_prices() {
    let frame = read(&fixture(), Environment::Paper);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    // Balances, history, marks and riskrt's exposure summary.
    assert_eq!(frame.loaded_sources(), 4);
    let index = marks_source(&frame);
    let source = &frame.sources[index];
    assert_eq!(source.state, SourceState::Loaded);
    assert_eq!(source.origin, Origin::PauliMarksFixture);
    assert!(source.origin.label().contains("fictional"));
    assert!(!source.origin.is_ledger());
    assert_eq!(
        source.scope.as_ref().unwrap().to_string(),
        "coinbase-spot / public market data / no account"
    );
    assert_eq!(
        source.detail.as_deref(),
        Some("3 products asked for: 3 with a price, 0 unavailable")
    );

    let shown: Vec<(&str, String, String)> = frame
        .marks
        .iter()
        .map(|mark| {
            assert_eq!(mark.source, index);
            (
                mark.product.as_str(),
                mark.bid.to_string(),
                mark.ask.to_string(),
            )
        })
        .collect();
    assert_eq!(
        shown,
        [
            ("BTC-USD", "100000.00".into(), "100000.01".into()),
            ("ETH-USD", "4000.00".into(), "4000.01".into()),
            ("SOL-USD", "200.00".into(), "200.01".into()),
        ]
    );
    assert!(frame.missing_marks.is_empty());

    // Marks add no balance, position, hold or order.
    assert_eq!(frame.balances.len(), 1);
    assert_eq!(frame.positions.len(), 2);
    assert!(frame.holds.is_empty());
    assert!(frame.orders.is_empty());
}

#[test]
fn each_mark_ages_from_its_own_clock() {
    let root = fixture();
    let frame = SnapshotDir::new(&root, Environment::Paper).read(at(10));
    let btc = &frame.marks[0];
    let sol = &frame.marks[2];

    assert_eq!(btc.age(at(10)), Some(Duration::from_secs(10)));
    assert_eq!(btc.freshness(at(10), LIMIT), Freshness::Fresh);
    assert_eq!(btc.freshness(at(121), LIMIT), Freshness::Stale);

    // The SOL book is 200 ms newer than the BTC book in the fixture.
    assert_eq!(sol.age(at(10)), Some(Duration::from_millis(9_800)));

    // A clock behind the mark is unknown, never fresh.
    let early = UNIX_EPOCH + Duration::from_millis(BTC_AS_OF_MS - 1);
    assert_eq!(btc.age(early), None);
    assert_eq!(btc.freshness(early, LIMIT), Freshness::Unknown);
}

#[test]
fn live_marks_are_shown_in_a_live_snapshot_beside_live_balances() {
    let marks = seal("pauli.desk-marks.v1", &live_marks());
    let balances = live_balances();
    let dir = snapshot(
        "marks-live",
        "live",
        &[(MARKS, marks.as_str()), (BALANCES, balances.as_str())],
    );
    let frame = read(&dir, Environment::Live);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert_eq!(frame.loaded_sources(), 2);
    assert_eq!(frame.loaded_ledger_sources(), 1);
    assert_eq!(
        frame.sources[marks_source(&frame)].origin,
        Origin::PauliMarks
    );
    assert_eq!(frame.marks.len(), 3);
    assert_eq!(frame.balances.len(), 1);
}

#[test]
fn marks_alone_load_without_any_balance_source() {
    let marks = seal("pauli.desk-marks.v1", &live_marks());
    let dir = snapshot("marks-only", "live", &[(MARKS, marks.as_str())]);
    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.loaded_sources(), 1);
    assert_eq!(frame.loaded_ledger_sources(), 0);
    assert_eq!(frame.marks.len(), 3);
    assert!(frame.balances.is_empty());
    assert!(frame.positions.is_empty());
}

#[test]
fn fictional_marks_are_never_shown_as_live_and_live_marks_never_as_paper() {
    let dir = snapshot(
        "marks-fixture-in-live",
        "live",
        &[(MARKS, fixture_text(MARKS).as_str())],
    );
    let frame = read(&dir, Environment::Live);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused("marks are a fictional fixture, the desk is showing live".to_owned())
    );
    assert!(frame.marks.is_empty());

    let marks = seal("pauli.desk-marks.v1", &live_marks());
    let dir = snapshot("marks-live-in-paper", "paper", &[(MARKS, marks.as_str())]);
    let frame = read(&dir, Environment::Paper);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused("marks are live, the desk is showing paper".to_owned())
    );
    assert!(frame.marks.is_empty());
}

#[test]
fn a_product_pauli_could_not_price_is_listed_with_its_reason() {
    let mut body = live_marks();
    body["marks"].as_array_mut().unwrap().remove(0);
    body["unavailable"] = json!([
        {"product": "BTC-USD", "reason": "public book request failed"},
    ]);
    let marks = seal("pauli.desk-marks.v1", &body);
    let dir = snapshot("marks-unavailable", "live", &[(MARKS, marks.as_str())]);
    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.sources[0].state, SourceState::Loaded);
    assert_eq!(frame.marks.len(), 2);
    assert_eq!(frame.missing_marks.len(), 1);
    assert_eq!(frame.missing_marks[0].product, "BTC-USD");
    assert_eq!(frame.missing_marks[0].reason, "public book request failed");
    assert!(frame.marks.iter().all(|mark| mark.product != "BTC-USD"));
}

#[test]
fn edited_or_damaged_marks_show_no_price_at_all() {
    let edited = seal("pauli.desk-marks.v1", &live_marks()).replace("100000.01", "100000.99");
    let dir = snapshot("marks-edited", "live", &[(MARKS, edited.as_str())]);
    let frame = read(&dir, Environment::Live);
    match &frame.sources[0].state {
        SourceState::Unreadable(reason) => assert!(reason.contains("checksum"), "{reason}"),
        other => panic!("expected an unreadable source, got {other:?}"),
    }
    assert!(frame.marks.is_empty());

    // A crossed book that was sealed again is still refused whole.
    let mut crossed = live_marks();
    crossed["marks"][1]["bid"] = json!("4000.02");
    let crossed = seal("pauli.desk-marks.v1", &crossed);
    let dir = snapshot("marks-crossed", "live", &[(MARKS, crossed.as_str())]);
    let frame = read(&dir, Environment::Live);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Unreadable("inconsistent ETH-USD mark".to_owned())
    );
    assert!(frame.marks.is_empty());
    assert!(frame.missing_marks.is_empty());
}

#[test]
fn a_bad_marks_file_does_not_hide_good_balances() {
    let marks = seal("pauli.desk-marks.v1", &live_marks());
    let balances = live_balances();
    let dir = snapshot(
        "marks-bad-beside-balances",
        "live",
        &[
            (MARKS, &marks[..marks.len() / 2]),
            (BALANCES, balances.as_str()),
        ],
    );
    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.sources.len(), 2);
    assert_eq!(frame.loaded_sources(), 1);
    assert!(frame.marks.is_empty());
    assert_eq!(frame.balances.len(), 1);
    assert_eq!(frame.positions.len(), 2);
}
