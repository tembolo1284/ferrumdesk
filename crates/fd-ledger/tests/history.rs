//! Reads pauli's order and fill history through a snapshot directory.
//!
//! The paper fixture is pauli's own fictional history file, byte for byte.
//! Live cases are built here from those fictional rows and sealed the way
//! pauli seals them.

use fd_ledger::{
    Environment, LedgerFrame, LedgerSource, Origin, Section, SnapshotDir, SourceState, MARKER_FILE,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const HISTORY: &str = "pauli/coinbase-history.json";
const BALANCES: &str = "pauli/coinbase-accounts.json";
const SCHEMA: &str = "pauli.desk-history.v1";
/// When the fixture's history read ended.
const OBSERVED_END_MS: u64 = 1_798_300_801_650;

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

fn live_history() -> Value {
    let mut body = fixture_body(HISTORY);
    body["environment"] = json!("live");
    body
}

fn live_balances() -> Value {
    let mut body = fixture_body(BALANCES);
    body["environment"] = json!("live");
    body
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

fn at(seconds_after_read: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(OBSERVED_END_MS) + Duration::from_secs(seconds_after_read)
}

fn read(root: &Path, environment: Environment) -> LedgerFrame {
    SnapshotDir::new(root, environment).read(at(10))
}

fn history_source(frame: &LedgerFrame) -> usize {
    frame
        .sources
        .iter()
        .position(|source| source.path.ends_with(HISTORY))
        .expect("a history source")
}

#[test]
fn pauli_fixture_history_is_shown_as_fictional_paper_rows() {
    let frame = read(&fixture(), Environment::Paper);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert!(frame.alerts.is_empty(), "{:?}", frame.alerts);
    let index = history_source(&frame);
    let source = &frame.sources[index];
    assert_eq!(source.state, SourceState::Loaded);
    assert_eq!(source.origin, Origin::PauliHistoryFixture);
    assert!(source.origin.label().contains("fictional"));
    assert!(!source.origin.is_ledger());
    assert!(!source.origin.has_order_detail());
    assert_eq!(
        source.scope.as_ref().unwrap().to_string(),
        "coinbase-spot / view-only orders and fills / sha256:11e594f48195"
    );
    assert_eq!(source.journal_clock, Some(OBSERVED_END_MS));
    assert_eq!(source.age(at(10)), Some(Duration::from_secs(10)));
    assert_eq!(
        source.detail.as_deref(),
        Some("3 products asked for, 0 unavailable. Open orders: 1. Fills listed: 3 of 4 seen")
    );

    let coverage: Vec<(&str, [u64; 4])> = frame
        .history_coverage
        .iter()
        .map(|row| {
            assert_eq!(row.source, index);
            assert_eq!(
                row.fills_from,
                Some(UNIX_EPOCH + Duration::from_millis(1_797_696_001_650))
            );
            (
                row.product.as_str(),
                [
                    row.orders_seen,
                    row.open_orders,
                    row.fills_seen,
                    row.fills_listed,
                ],
            )
        })
        .collect();
    assert_eq!(
        coverage,
        [
            ("BTC-USD", [3, 1, 3, 2]),
            ("ETH-USD", [2, 0, 1, 1]),
            ("SOL-USD", [0, 0, 0, 0]),
        ]
    );
    assert!(frame.missing_history.is_empty());

    assert_eq!(frame.venue_orders.len(), 1);
    let order = &frame.venue_orders[0];
    assert_eq!(order.source, index);
    assert_eq!(
        (
            order.product.as_str(),
            order.side.as_str(),
            order.status.as_str()
        ),
        ("BTC-USD", "BUY", "OPEN")
    );
    assert_eq!(order.filled.to_string(), "0.001");
    assert_eq!(order.order_hash.len(), 64);
    assert!(order.client_order_hash.is_some());

    let fills: Vec<(&str, &str, String, String, bool, String)> = frame
        .venue_fills
        .iter()
        .map(|fill| {
            assert_eq!(fill.source, index);
            (
                fill.product.as_str(),
                fill.side.as_str(),
                fill.price.to_string(),
                fill.size.to_string(),
                fill.size_in_quote,
                fill.commission.to_string(),
            )
        })
        .collect();
    assert_eq!(
        fills,
        [
            (
                "BTC-USD",
                "BUY",
                "99000".into(),
                "0.0005".into(),
                false,
                "0.2970".into()
            ),
            (
                "ETH-USD",
                "BUY",
                "4000".into(),
                "25".into(),
                true,
                "0.1500".into()
            ),
            (
                "BTC-USD",
                "BUY",
                "99950".into(),
                "0.0010".into(),
                false,
                "0.5997".into()
            ),
        ]
    );
    let last = &frame.venue_fills[2];
    assert_eq!(last.trade_time, "2026-12-26T15:58:00.125Z");
    assert_eq!(
        last.traded_at,
        Some(UNIX_EPOCH + Duration::from_millis(1_798_300_680_125))
    );
    assert_eq!(last.age(at(10)), Some(Duration::from_millis(131_525)));
    assert_eq!(last.order_hash, order.order_hash);
}

#[test]
fn history_adds_no_balance_position_hold_or_paper_order() {
    let frame = read(&fixture(), Environment::Paper);

    assert_eq!(frame.balances.len(), 1);
    assert_eq!(frame.positions.len(), 2);
    assert!(frame.not_ready.is_empty());
    assert!(frame.holds.is_empty());
    assert!(frame.orders.is_empty());
    assert!(matches!(frame.fills, Section::Unavailable(_)));
    // One source records an account. History, marks and exposure do not.
    assert_eq!(frame.loaded_ledger_sources(), 1);
    assert_eq!(frame.marks.len(), 3);
    assert_eq!(frame.exposure.len(), 3);
}

#[test]
fn live_history_is_shown_in_a_live_snapshot_beside_live_balances() {
    let history = seal(SCHEMA, &live_history());
    let balances = seal("pauli.desk-observation.v1", &live_balances());
    let dir = snapshot(
        "history-live",
        "live",
        &[(HISTORY, history.as_str()), (BALANCES, balances.as_str())],
    );
    let frame = read(&dir, Environment::Live);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert!(frame.alerts.is_empty(), "{:?}", frame.alerts);
    assert_eq!(frame.loaded_sources(), 2);
    assert_eq!(frame.loaded_ledger_sources(), 1);
    assert_eq!(
        frame.sources[history_source(&frame)].origin,
        Origin::PauliHistory
    );
    assert_eq!(frame.venue_orders.len(), 1);
    assert_eq!(frame.venue_fills.len(), 3);
    assert_eq!(frame.history_coverage.len(), 3);
    assert_eq!(frame.balances.len(), 1);
}

#[test]
fn history_alone_loads_without_any_balance_source() {
    let history = seal(SCHEMA, &live_history());
    let dir = snapshot("history-only", "live", &[(HISTORY, history.as_str())]);
    let frame = read(&dir, Environment::Live);

    assert!(frame.alerts.is_empty(), "{:?}", frame.alerts);
    assert_eq!(frame.loaded_sources(), 1);
    assert_eq!(frame.loaded_ledger_sources(), 0);
    assert_eq!(frame.venue_fills.len(), 3);
    assert!(frame.balances.is_empty());
    assert!(frame.positions.is_empty());
}

#[test]
fn fictional_history_is_never_shown_as_live_and_live_history_never_as_paper() {
    let dir = snapshot(
        "history-fixture-in-live",
        "live",
        &[(HISTORY, fixture_text(HISTORY).as_str())],
    );
    let frame = read(&dir, Environment::Live);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused("history is a fictional fixture, the desk is showing live".to_owned())
    );

    let live = seal(SCHEMA, &live_history());
    let dir = snapshot(
        "history-live-in-paper",
        "paper",
        &[(HISTORY, live.as_str())],
    );
    let frame = read(&dir, Environment::Paper);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused("history is live, the desk is showing paper".to_owned())
    );

    assert_eq!(frame.loaded_sources(), 0);
    assert!(frame.venue_orders.is_empty());
    assert!(frame.venue_fills.is_empty());
    assert!(frame.history_coverage.is_empty());
    assert!(frame.missing_history.is_empty());
}

#[test]
fn an_unavailable_product_is_listed_with_its_reason() {
    let mut body = live_history();
    body["products"].as_array_mut().unwrap().remove(2);
    body["unavailable"] = json!([{"product": "SOL-USD", "reason": "history returned HTTP 503"}]);
    let text = seal(SCHEMA, &body);
    let dir = snapshot("history-unavailable", "live", &[(HISTORY, text.as_str())]);
    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.sources[0].state, SourceState::Loaded);
    assert_eq!(frame.history_coverage.len(), 2);
    assert_eq!(frame.missing_history.len(), 1);
    assert_eq!(frame.missing_history[0].product, "SOL-USD");
    assert_eq!(frame.missing_history[0].reason, "history returned HTTP 503");
    // The other products are still shown.
    assert_eq!(frame.venue_fills.len(), 3);
}

#[test]
fn an_edited_or_damaged_history_shows_nothing() {
    // One digit changed after pauli sealed the file.
    let edited = fixture_text(HISTORY).replace("99950.00", "99950.01");
    let dir = snapshot("history-edited", "paper", &[(HISTORY, edited.as_str())]);
    let frame = read(&dir, Environment::Paper);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Unreadable("checksum mismatch, the file is damaged or was edited".to_owned())
    );
    assert!(frame.venue_fills.is_empty());

    // Sealed correctly, but a fill row breaks pauli's rules.
    let mut body = live_history();
    body["fills"][0]["side"] = json!("HOLD");
    let text = seal(SCHEMA, &body);
    let dir = snapshot("history-damaged", "live", &[(HISTORY, text.as_str())]);
    let frame = read(&dir, Environment::Live);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Unreadable("inconsistent fill row".to_owned())
    );
    assert!(frame.venue_orders.is_empty());
    assert!(frame.venue_fills.is_empty());
    assert!(frame.history_coverage.is_empty());

    // A field the desk does not know is refused, never ignored.
    let mut body = live_history();
    body["open_orders"][0]["limit_price"] = json!("99950.00");
    let text = seal(SCHEMA, &body);
    let dir = snapshot("history-unknown-field", "live", &[(HISTORY, text.as_str())]);
    let frame = read(&dir, Environment::Live);
    match &frame.sources[0].state {
        SourceState::Unreadable(reason) => {
            assert!(reason.starts_with("unexpected history layout"), "{reason}");
        }
        other => panic!("unexpected state {other:?}"),
    }
}

#[test]
fn history_for_another_portfolio_than_the_balances_raises_an_alert() {
    let mut other = live_history();
    other["portfolio_hash"] =
        json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
    let history = seal(SCHEMA, &other);
    let balances = seal("pauli.desk-observation.v1", &live_balances());
    let dir = snapshot(
        "history-other-portfolio",
        "live",
        &[(HISTORY, history.as_str()), (BALANCES, balances.as_str())],
    );
    let frame = read(&dir, Environment::Live);

    // Both files load. The mismatch is said, and each row keeps its source.
    assert_eq!(frame.loaded_sources(), 2);
    let index = history_source(&frame);
    assert_eq!(frame.alerts.len(), 1);
    assert_eq!(frame.alerts[0].source, index);
    assert_eq!(
        frame.alerts[0].text,
        "orders and fills are for another portfolio than the balances shown"
    );
    assert_eq!(
        frame.sources[index].scope.as_ref().unwrap().portfolio_id,
        "sha256:aaaaaaaaaaaa"
    );
    assert_eq!(frame.venue_fills.len(), 3);
    assert!(frame.venue_fills.iter().all(|fill| fill.source == index));
}
