//! Reads pauli's view-only observation through a snapshot directory.
//!
//! The paper fixture is pauli's own fictional observation, byte for byte.
//! Live cases are built here, sealed the way pauli seals them, so no real
//! balance ever appears in this repository.

use fd_ledger::{
    Environment, Freshness, LedgerFrame, LedgerSource, Origin, Section, SnapshotDir, SourceState,
    MARKER_FILE,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const OBSERVATION: &str = "pauli/coinbase-accounts.json";
const OBSERVED_END_MS: u64 = 1_798_300_800_750;
const LIMIT: Duration = Duration::from_secs(120);

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/snapshot-observation")
}

fn fixture_body() -> Value {
    let text = fs::read_to_string(fixture().join(OBSERVATION)).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["body"].clone()
}

/// pauli's seal: SHA-256 of the body as compact JSON with sorted keys.
fn seal(body: &Value) -> String {
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(body).unwrap()));
    let document = json!({
        "schema": "pauli.desk-observation.v1",
        "body_sha256": digest,
        "body": body,
    });
    serde_json::to_string_pretty(&document).unwrap()
}

fn live_body() -> Value {
    let mut body = fixture_body();
    body["environment"] = json!("live");
    body
}

/// A fresh snapshot directory holding one observation.
fn snapshot(name: &str, marker: &str, document: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("pauli")).unwrap();
    fs::write(
        dir.join(MARKER_FILE),
        format!("ferrumdesk-snapshot-v1 {marker}\n"),
    )
    .unwrap();
    fs::write(dir.join(OBSERVATION), document).unwrap();
    dir
}

fn observed_end() -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(OBSERVED_END_MS)
}

/// Read as if ten seconds had passed since pauli finished its observation.
fn read(root: &Path, environment: Environment) -> LedgerFrame {
    SnapshotDir::new(root, environment).read(observed_end() + Duration::from_secs(10))
}

fn assert_no_rows(frame: &LedgerFrame) {
    assert!(frame.balances.is_empty());
    assert!(frame.positions.is_empty());
    assert!(frame.alerts.is_empty());
}

fn unreadable_reason(frame: &LedgerFrame) -> &str {
    match &frame.sources[0].state {
        SourceState::Unreadable(reason) => reason,
        other => panic!("expected an unreadable source, got {other:?}"),
    }
}

#[test]
fn pauli_fixture_is_shown_as_fictional_paper_data() {
    let frame = read(&fixture(), Environment::Paper);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    // The fixture snapshot also holds pauli's fictional history and marks
    // and riskrt's fictional exposure summary, covered in tests/history.rs,
    // tests/marks.rs and tests/exposure.rs. Balances come first.
    assert_eq!(frame.sources.len(), 4);
    assert_eq!(frame.loaded_ledger_sources(), 1);
    let source = &frame.sources[0];
    assert_eq!(source.state, SourceState::Loaded);
    assert_eq!(source.origin, Origin::PauliFixture);
    assert!(source.origin.label().contains("fictional"));
    assert!(source.path.ends_with(OBSERVATION));
    assert_eq!(
        source.scope.as_ref().unwrap().to_string(),
        "coinbase-spot / view-only wallets / sha256:11e594f48195"
    );
    assert_eq!(source.sequence, None);
    assert_eq!(source.journal_clock, Some(OBSERVED_END_MS));
    assert_eq!(
        source.detail.as_deref(),
        Some("5 wallets observed: 3 with a balance, 1 empty, 1 inactive, 0 unreadable")
    );

    assert_eq!(frame.balances.len(), 1);
    let cash = &frame.balances[0];
    assert_eq!((cash.source, cash.currency.as_str()), (0, "USD"));
    assert_eq!(cash.total.to_decimal(2), "1275.75");
    assert_eq!(cash.held.to_decimal(2), "25.00");
    assert_eq!(cash.available.to_decimal(2), "1250.75");

    let positions: Vec<(&str, String, String, String)> = frame
        .positions
        .iter()
        .map(|row| {
            (
                row.product.as_str(),
                row.total.to_string(),
                row.held.to_string(),
                row.available.to_string(),
            )
        })
        .collect();
    assert_eq!(
        positions,
        [
            ("BTC", "0.015".into(), "0.000".into(), "0.015".into()),
            ("ETH", "0.30".into(), "0.05".into(), "0.25".into()),
        ]
    );

    // An observation carries wallet totals, never orders or fills.
    assert!(frame.holds.is_empty());
    assert!(frame.orders.is_empty());
    assert!(!source.origin.has_order_detail());
    assert!(matches!(frame.fills, Section::Unavailable(_)));
}

#[test]
fn age_is_measured_from_the_end_of_the_venue_read_not_from_the_file() {
    let root = fixture();
    let at = |seconds: u64| {
        let now = observed_end() + Duration::from_secs(seconds);
        let frame = SnapshotDir::new(&root, Environment::Paper).read(now);
        let source = &frame.sources[0];
        (source.age(now), source.freshness(now, LIMIT))
    };

    assert_eq!(at(10), (Some(Duration::from_secs(10)), Freshness::Fresh));
    assert_eq!(at(121), (Some(Duration::from_secs(121)), Freshness::Stale));

    // A clock that is behind the observation is unknown, never fresh.
    let early = observed_end() - Duration::from_secs(5);
    let frame = SnapshotDir::new(&root, Environment::Paper).read(early);
    assert_eq!(frame.sources[0].age(early), None);
    assert_eq!(frame.sources[0].freshness(early, LIMIT), Freshness::Unknown);
}

#[test]
fn live_observation_is_shown_in_a_live_snapshot() {
    let dir = snapshot("observation-live", "live", &seal(&live_body()));
    let frame = read(&dir, Environment::Live);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert_eq!(frame.environment, Environment::Live);
    assert_eq!(frame.sources[0].state, SourceState::Loaded);
    assert_eq!(frame.sources[0].origin, Origin::PauliObservation);
    assert_eq!(frame.balances.len(), 1);
    assert_eq!(frame.positions.len(), 2);
    assert_eq!(frame.balances[0].total.to_decimal(2), "1275.75");
}

#[test]
fn fictional_fixture_is_never_shown_as_live() {
    let text = fs::read_to_string(fixture().join(OBSERVATION)).unwrap();
    let dir = snapshot("observation-fixture-in-live", "live", &text);
    let frame = read(&dir, Environment::Live);

    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused(
            "observation is a fictional fixture, the desk is showing live".to_owned()
        )
    );
    assert_no_rows(&frame);
}

#[test]
fn live_observation_is_never_shown_as_paper() {
    let dir = snapshot("observation-live-in-paper", "paper", &seal(&live_body()));
    let frame = read(&dir, Environment::Paper);

    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused("observation is live, the desk is showing paper".to_owned())
    );
    assert_no_rows(&frame);

    // And the marker still decides first.
    let frame = read(&dir, Environment::Live);
    assert!(frame.sources.is_empty());
    assert!(frame.problems[0].contains("marked paper"));
}

#[test]
fn edited_observation_is_unreadable_and_shows_no_rows() {
    let edited = seal(&live_body()).replace("1250.75", "9250.75");
    let dir = snapshot("observation-edited", "live", &edited);
    let frame = read(&dir, Environment::Live);

    assert!(unreadable_reason(&frame).contains("checksum"));
    assert_eq!(frame.loaded_sources(), 0);
    assert_no_rows(&frame);
}

#[test]
fn truncated_observation_is_unreadable_and_shows_no_rows() {
    let whole = seal(&live_body());
    let dir = snapshot("observation-truncated", "live", &whole[..whole.len() / 2]);
    let frame = read(&dir, Environment::Live);

    assert!(unreadable_reason(&frame).contains("not a pauli observation"));
    assert_no_rows(&frame);
}

#[test]
fn any_other_json_file_is_reported_not_silently_ignored() {
    let dir = snapshot("observation-other-json", "live", &seal(&live_body()));
    fs::write(dir.join("notes.json"), "{\"hello\": 1}").unwrap();
    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.sources.len(), 2);
    assert_eq!(frame.loaded_sources(), 1);
    let other = frame
        .sources
        .iter()
        .find(|source| source.path.ends_with("notes.json"))
        .unwrap();
    assert!(matches!(other.state, SourceState::Unreadable(_)));
    assert_eq!(frame.balances.len(), 1);
}

#[test]
fn staging_files_and_other_hidden_names_are_never_read() {
    let dir = snapshot("observation-staging", "live", &seal(&live_body()));
    let half = &seal(&live_body())[..200];
    fs::write(dir.join("pauli/.coinbase-accounts.json.4242.tmp"), half).unwrap();
    fs::create_dir_all(dir.join(".hidden")).unwrap();
    fs::write(dir.join(".hidden/other.json"), half).unwrap();

    let frame = read(&dir, Environment::Live);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert_eq!(frame.sources.len(), 1);
    assert_eq!(frame.loaded_sources(), 1);
}

#[test]
fn wallets_pauli_could_not_read_are_raised_as_alerts() {
    let mut body = live_body();
    body["unreadable_accounts"] = json!([{
        "currency": "SOL",
        "account_hash": "cd".repeat(32),
        "reason": "account is not ready",
    }]);
    body["accounts_observed"] = json!(6);
    let dir = snapshot("observation-unreadable-wallet", "live", &seal(&body));
    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.sources[0].state, SourceState::Loaded);
    assert_eq!(frame.alerts.len(), 1);
    assert_eq!(frame.alerts[0].source, 0);
    assert!(frame.alerts[0].text.contains("SOL wallet cdcdcdcdcdcd"));
    assert!(frame.alerts[0].text.contains("account is not ready"));
    assert_eq!(frame.positions.len(), 2);
    assert!(frame.sources[0]
        .detail
        .as_deref()
        .unwrap()
        .ends_with("1 unreadable"));
}

#[test]
fn observation_and_paper_journal_can_share_a_paper_snapshot() {
    let text = fs::read_to_string(fixture().join(OBSERVATION)).unwrap();
    let dir = snapshot("observation-with-journal", "paper", &text);
    let journal = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures/snapshot-paper/gate-run/maker/riskrt.paper");
    fs::copy(journal, dir.join("riskrt.paper")).unwrap();

    let frame = read(&dir, Environment::Paper);

    assert_eq!(frame.sources.len(), 2);
    assert_eq!(frame.loaded_sources(), 2);
    let origins: Vec<Origin> = frame.sources.iter().map(|source| source.origin).collect();
    assert!(origins.contains(&Origin::PauliFixture));
    assert!(origins.contains(&Origin::RiskrtPaperJournal));
    // Every row still points at the source it came from.
    for row in &frame.balances {
        let origin = frame.sources[row.source].origin;
        let expected = if row.total.to_decimal(2) == "1275.75" {
            Origin::PauliFixture
        } else {
            Origin::RiskrtPaperJournal
        };
        assert_eq!(origin, expected);
    }
}

#[test]
fn reading_leaves_the_observation_unchanged() {
    let dir = snapshot("observation-untouched", "live", &seal(&live_body()));
    let before = fs::read(dir.join(OBSERVATION)).unwrap();
    let listing = |dir: &Path| {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let top = listing(&dir);
    let inner = listing(&dir.join("pauli"));

    for _ in 0..3 {
        read(&dir, Environment::Live);
    }

    assert_eq!(fs::read(dir.join(OBSERVATION)).unwrap(), before);
    assert_eq!(listing(&dir), top);
    assert_eq!(listing(&dir.join("pauli")), inner);
}
