//! pauli's view-only account observation, schema `pauli.desk-observation.v1`.
//!
//! This module also opens every sealed JSON file in a snapshot: it checks
//! the envelope and the checksum, then hands marks to
//! [`crate::pauli_marks`], orders and fills to [`crate::pauli_history`]
//! and riskrt's exposure summary to [`crate::riskrt_exposure`].
//!
//! pauli reads the venue with a View-only key and publishes the latest wallet
//! balances as one JSON file. Every amount shown comes from pauli's decimal
//! text. Trailing zeros are dropped and no digit is changed.
//!
//! The only arithmetic here is a check. A row whose total is not exactly its
//! available plus its held amount is damaged, and then nothing from the file
//! is shown.

use crate::model::{
    Alert, BalanceRow, Environment, LedgerFrame, Origin, PositionRow, Scope, SourceReport,
    SourceState,
};
use crate::pauli_history::{self, History};
use crate::pauli_marks::{self, Marks};
use crate::riskrt_exposure::{self, Exposure};
use crate::Amount;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

/// Every file with this extension in a snapshot must be a pauli file.
pub(crate) const EXTENSION: &str = "json";

const SCHEMA: &str = "pauli.desk-observation.v1";
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_DECIMALS: usize = 18;
const MAX_DECIMAL_TEXT: usize = 64;
const MAX_ALERTS: usize = 6;
pub(crate) const HASH_PREFIX: usize = 12;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    schema: String,
    body_sha256: String,
    body: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    environment: String,
    venue: String,
    key_scope: String,
    portfolio_hash: String,
    observed_start_ms: u64,
    observed_end_ms: u64,
    accounts_observed: u64,
    zero_balance_accounts: u64,
    inactive_accounts: u64,
    unreadable_accounts: Vec<Unreadable>,
    cash_currency: String,
    cash: Vec<Wallet>,
    positions: Vec<Wallet>,
    accounting_posted: bool,
    trading_authorized: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wallet {
    currency: String,
    account_hash: String,
    available: String,
    held: String,
    total: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unreadable {
    currency: String,
    account_hash: String,
    reason: String,
    /// The venue's amounts for a wallet it reports as not ready to trade.
    /// All three are given together or not at all.
    #[serde(default)]
    available: Option<String>,
    #[serde(default)]
    held: Option<String>,
    #[serde(default)]
    total: Option<String>,
}

/// One wallet with its three amounts at one common scale.
#[derive(Debug, PartialEq, Eq)]
struct Row {
    currency: String,
    total: Amount,
    held: Amount,
    available: Amount,
}

/// A validated observation, ready to be copied into a frame.
#[derive(Debug)]
struct Observation {
    environment: Environment,
    origin: Origin,
    scope: Scope,
    observed_end_ms: u64,
    detail: String,
    alerts: Vec<String>,
    cash: Vec<Row>,
    positions: Vec<Row>,
    /// Wallets that are not ready to trade but whose amounts pauli gave.
    not_ready: Vec<Row>,
}

/// What a pauli file turned out to hold.
enum Artifact {
    Observation(Observation),
    Marks(Marks),
    Exposure(Exposure),
    History(History),
}

/// Read one pauli file and add it to the frame. The file is shown
/// completely or not at all.
pub(crate) fn load(path: &Path, frame: &mut LedgerFrame) {
    let source = frame.sources.len();
    let mut report = SourceReport {
        origin: Origin::PauliObservation,
        path: path.to_path_buf(),
        state: SourceState::Loaded,
        scope: None,
        sequence: None,
        journal_clock: None,
        modified: None,
        detail: None,
    };

    match read(path).and_then(|bytes| open(&bytes)) {
        Ok(Artifact::Observation(observation)) => apply(observation, source, report, frame),
        Ok(Artifact::Marks(marks)) => pauli_marks::apply(marks, source, report, frame),
        Ok(Artifact::Exposure(exposure)) => {
            riskrt_exposure::apply(exposure, source, report, frame);
        }
        Ok(Artifact::History(history)) => pauli_history::apply(history, source, report, frame),
        Err(reason) => {
            report.state = SourceState::Unreadable(reason);
            frame.sources.push(report);
        }
    }
}

fn apply(
    observation: Observation,
    source: usize,
    mut report: SourceReport,
    frame: &mut LedgerFrame,
) {
    report.origin = observation.origin;
    report.scope = Some(observation.scope);
    report.journal_clock = Some(observation.observed_end_ms);
    report.modified = UNIX_EPOCH.checked_add(Duration::from_millis(observation.observed_end_ms));
    report.detail = Some(observation.detail);

    if observation.environment != frame.environment {
        let recorded = match observation.origin {
            Origin::PauliFixture => "a fictional fixture",
            _ => observation.environment.word(),
        };
        report.state = SourceState::Refused(format!(
            "observation is {recorded}, the desk is showing {}",
            frame.environment.word()
        ));
        frame.sources.push(report);
        return;
    }

    frame.alerts.extend(
        observation
            .alerts
            .into_iter()
            .map(|text| Alert { source, text }),
    );
    frame
        .balances
        .extend(observation.cash.into_iter().map(|row| BalanceRow {
            source,
            currency: row.currency,
            total: row.total,
            held: row.held,
            available: row.available,
        }));
    frame
        .positions
        .extend(observation.positions.into_iter().map(|row| PositionRow {
            source,
            product: row.currency,
            total: row.total,
            held: row.held,
            available: row.available,
        }));
    frame
        .not_ready
        .extend(observation.not_ready.into_iter().map(|row| PositionRow {
            source,
            product: row.currency,
            total: row.total,
            held: row.held,
            available: row.available,
        }));
    frame.sources.push(report);
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("cannot read the file: {error}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("file is larger than 1 MiB".to_owned());
    }
    Ok(bytes)
}

/// Check the envelope, the schema and the checksum, then read the body
/// under the rules of its schema.
fn open(bytes: &[u8]) -> Result<Artifact, String> {
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|error| {
        format!(
            "not a pauli observation: {}",
            shown(&error.to_string(), 120)
        )
    })?;
    let known = [
        SCHEMA,
        pauli_marks::SCHEMA,
        pauli_history::SCHEMA,
        riskrt_exposure::SCHEMA,
    ];
    if !known.contains(&envelope.schema.as_str()) {
        return Err(format!(
            "unsupported schema {}",
            shown(&envelope.schema, 64)
        ));
    }
    if digest(&envelope.body)? != envelope.body_sha256 {
        return Err("checksum mismatch, the file is damaged or was edited".to_owned());
    }
    if envelope.schema == SCHEMA {
        observation(envelope.body).map(Artifact::Observation)
    } else if envelope.schema == pauli_marks::SCHEMA {
        pauli_marks::parse(envelope.body).map(Artifact::Marks)
    } else if envelope.schema == pauli_history::SCHEMA {
        pauli_history::parse(envelope.body).map(Artifact::History)
    } else {
        riskrt_exposure::parse(envelope.body).map(Artifact::Exposure)
    }
}

#[cfg(test)]
fn parse(bytes: &[u8]) -> Result<Observation, String> {
    match open(bytes)? {
        Artifact::Observation(observation) => Ok(observation),
        Artifact::Marks(_) | Artifact::Exposure(_) | Artifact::History(_) => {
            Err("file does not hold balances".to_owned())
        }
    }
}

fn observation(body: Value) -> Result<Observation, String> {
    let body: Body = serde_json::from_value(body).map_err(|error| {
        format!(
            "unexpected observation layout: {}",
            shown(&error.to_string(), 120)
        )
    })?;

    let (environment, origin) = match body.environment.as_str() {
        "live" => (Environment::Live, Origin::PauliObservation),
        "fixture" => (Environment::Paper, Origin::PauliFixture),
        _ => return Err("unknown observation environment".to_owned()),
    };
    if body.key_scope != "view-only" || body.accounting_posted || body.trading_authorized {
        return Err("observation claims authority the desk does not accept".to_owned());
    }
    if !is_label(&body.venue) || !is_hash(&body.portfolio_hash) || !is_currency(&body.cash_currency)
    {
        return Err("invalid venue, portfolio hash or cash currency".to_owned());
    }
    if body.observed_start_ms == 0 || body.observed_end_ms < body.observed_start_ms {
        return Err("invalid observation clock".to_owned());
    }

    let cash = rows(&body.cash, &body.cash_currency, true)?;
    let positions = rows(&body.positions, &body.cash_currency, false)?;

    let listed = cash.len() + positions.len();
    let unreadable = body.unreadable_accounts.len();
    let explained = [
        listed as u64,
        unreadable as u64,
        body.zero_balance_accounts,
        body.inactive_accounts,
    ]
    .iter()
    .try_fold(0_u64, |sum, count| sum.checked_add(*count));
    if explained != Some(body.accounts_observed) {
        return Err("wallet counts do not add up".to_owned());
    }

    let mut alerts = Vec::new();
    let mut not_ready = Vec::new();
    let mut hidden = 0_usize;
    for entry in &body.unreadable_accounts {
        if !is_currency(&entry.currency) || !is_hash(&entry.account_hash) {
            return Err("invalid unreadable wallet entry".to_owned());
        }
        match (&entry.available, &entry.held, &entry.total) {
            (None, None, None) => {}
            // The amounts are shown, flagged, so the wallet needs no alert.
            (Some(available), Some(held), Some(total)) => {
                let row = amounts(&entry.currency, available, held, total)
                    .ok_or_else(|| format!("inconsistent {} wallet amounts", entry.currency))?;
                not_ready.push(row);
                continue;
            }
            _ => return Err("invalid unreadable wallet entry".to_owned()),
        }
        hidden += 1;
        if alerts.len() < MAX_ALERTS {
            alerts.push(format!(
                "pauli could not read the {} wallet {}: {}. Its balance is not shown.",
                entry.currency,
                &entry.account_hash[..HASH_PREFIX],
                shown(&entry.reason, 120)
            ));
        }
    }
    if hidden > MAX_ALERTS {
        alerts.push(format!(
            "pauli could not read {} more wallets. Their balances are not shown.",
            hidden - MAX_ALERTS
        ));
    }
    let flagged = match not_ready.len() {
        0 => String::new(),
        count => format!(", {count} of them not ready with amounts shown"),
    };

    Ok(Observation {
        environment,
        origin,
        scope: Scope {
            venue: body.venue,
            account_id: "view-only wallets".to_owned(),
            portfolio_id: format!("sha256:{}", &body.portfolio_hash[..HASH_PREFIX]),
        },
        observed_end_ms: body.observed_end_ms,
        detail: format!(
            "{} wallets observed: {listed} with a balance, {} empty, {} inactive, {unreadable} unreadable{flagged}",
            body.accounts_observed, body.zero_balance_accounts, body.inactive_accounts
        ),
        alerts,
        cash,
        positions,
        not_ready,
    })
}

fn rows(wallets: &[Wallet], cash_currency: &str, cash: bool) -> Result<Vec<Row>, String> {
    wallets
        .iter()
        .map(|wallet| {
            if !is_currency(&wallet.currency)
                || !is_hash(&wallet.account_hash)
                || (wallet.currency == cash_currency) != cash
            {
                return Err("misplaced or invalid wallet row".to_owned());
            }
            row(wallet).ok_or_else(|| format!("inconsistent {} wallet amounts", wallet.currency))
        })
        .collect()
}

/// Bring a wallet's three amounts to one scale and check that the total is
/// exactly available plus held. An empty wallet is never listed.
fn row(wallet: &Wallet) -> Option<Row> {
    amounts(
        &wallet.currency,
        &wallet.available,
        &wallet.held,
        &wallet.total,
    )
}

fn amounts(currency: &str, available: &str, held: &str, total: &str) -> Option<Row> {
    let available = Decimal::parse(available)?;
    let held = Decimal::parse(held)?;
    let total = Decimal::parse(total)?;
    let scale = available.scale.max(held.scale).max(total.scale);

    let available = available.atoms_at(scale)?;
    let held = held.atoms_at(scale)?;
    let total = total.atoms_at(scale)?;
    if total == 0 || available.checked_add(held)? != total {
        return None;
    }

    Some(Row {
        currency: currency.to_owned(),
        total: Amount::new(total, scale)?,
        held: Amount::new(held, scale)?,
        available: Amount::new(available, scale)?,
    })
}

/// A plain nonnegative decimal: digits, then optionally a point and one to
/// eighteen more digits. No sign, no exponent. These are pauli's own rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Decimal {
    pub(crate) atoms: u128,
    /// Decimal places after dropping trailing zeros.
    pub(crate) scale: u32,
}

impl Decimal {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
        if whole.is_empty()
            || text.len() > MAX_DECIMAL_TEXT
            || text.ends_with('.')
            || fraction.len() > MAX_DECIMALS
            || !digits(whole)
            || !digits(fraction)
        {
            return None;
        }

        let fraction = fraction.trim_end_matches('0');
        let mut atoms = 0_u128;
        for byte in whole.bytes().chain(fraction.bytes()) {
            atoms = atoms
                .checked_mul(10)?
                .checked_add(u128::from(byte - b'0'))?;
        }
        Some(Self {
            atoms,
            scale: u32::try_from(fraction.len()).ok()?,
        })
    }

    /// The same value with `scale` decimal places. Exact, or `None`.
    pub(crate) fn atoms_at(self, scale: u32) -> Option<u128> {
        let factor = 10_u128.checked_pow(scale.checked_sub(self.scale)?)?;
        self.atoms.checked_mul(factor)
    }
}

/// SHA-256 of the body as compact JSON with sorted keys, which is how pauli
/// seals an observation.
fn digest(body: &Value) -> Result<String, String> {
    let mut bytes = Vec::new();
    canonical(body, &mut bytes)?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

fn canonical(value: &Value, out: &mut Vec<u8>) -> Result<(), String> {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(number) => {
            if !number.is_u64() && !number.is_i64() {
                return Err("observation holds a number that is not an integer".to_owned());
            }
            out.extend_from_slice(number.to_string().as_bytes());
        }
        Value::String(text) => quoted(text, out)?,
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                canonical(item, out)?;
            }
            out.push(b']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by(|a, b| a.0.cmp(b.0));
            out.push(b'{');
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                quoted(key, out)?;
                out.push(b':');
                canonical(item, out)?;
            }
            out.push(b'}');
        }
    }
    Ok(())
}

fn quoted(text: &str, out: &mut Vec<u8>) -> Result<(), String> {
    serde_json::to_writer(out, text).map_err(|error| error.to_string())
}

pub(crate) fn is_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

pub(crate) fn is_currency(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 16
        && text
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
}

pub(crate) fn is_label(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 32
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Text from the file, cut to one printable line.
pub(crate) fn shown(text: &str, limit: usize) -> String {
    let mut out: String = text
        .chars()
        .filter(|c| c.is_ascii_graphic() || *c == ' ')
        .take(limit)
        .collect();
    if text.chars().count() > limit {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FIXTURE: &str =
        include_str!("../fixtures/snapshot-observation/pauli/coinbase-accounts.json");

    fn fixture_body() -> Value {
        serde_json::from_str::<Value>(FIXTURE).unwrap()["body"].clone()
    }

    fn live_body() -> Value {
        let mut body = fixture_body();
        body["environment"] = json!("live");
        body
    }

    fn seal(body: &Value) -> Vec<u8> {
        serde_json::to_vec_pretty(&json!({
            "schema": SCHEMA,
            "body_sha256": digest(body).unwrap(),
            "body": body,
        }))
        .unwrap()
    }

    fn refusal(body: &Value) -> String {
        parse(&seal(body)).unwrap_err()
    }

    fn amount(text: &str, scale: u32) -> Amount {
        let decimal = Decimal::parse(text).unwrap();
        Amount::new(decimal.atoms_at(scale).unwrap(), scale).unwrap()
    }

    #[test]
    fn pauli_fixture_parses_with_exact_amounts() {
        let observation = parse(FIXTURE.as_bytes()).unwrap();

        assert_eq!(observation.environment, Environment::Paper);
        assert_eq!(observation.origin, Origin::PauliFixture);
        assert_eq!(observation.scope.venue, "coinbase-spot");
        assert_eq!(observation.scope.portfolio_id, "sha256:11e594f48195");
        assert_eq!(observation.observed_end_ms, 1_798_300_800_750);
        assert_eq!(
            observation.detail,
            "5 wallets observed: 3 with a balance, 1 empty, 1 inactive, 0 unreadable"
        );
        assert!(observation.alerts.is_empty());

        assert_eq!(
            observation.cash,
            [Row {
                currency: "USD".to_owned(),
                total: amount("1275.75", 2),
                held: amount("25", 2),
                available: amount("1250.75", 2),
            }]
        );
        assert_eq!(observation.cash[0].total.to_decimal(2), "1275.75");
        assert_eq!(observation.cash[0].held.to_decimal(2), "25.00");

        let texts: Vec<[String; 4]> = observation
            .positions
            .iter()
            .map(|row| {
                [
                    row.currency.clone(),
                    row.total.to_string(),
                    row.held.to_string(),
                    row.available.to_string(),
                ]
            })
            .collect();
        assert_eq!(
            texts,
            [
                ["BTC", "0.015", "0.000", "0.015"].map(str::to_owned),
                ["ETH", "0.30", "0.05", "0.25"].map(str::to_owned),
            ]
        );
    }

    #[test]
    fn the_checksum_is_computed_the_way_pauli_computes_it() {
        let document: Value = serde_json::from_str(FIXTURE).unwrap();
        assert_eq!(
            document["body_sha256"],
            "b01fadb1586f7fbe9fcbb64d934a46f7f9ecdc58b9f771604a4eb7119cbb57b3"
        );
        assert_eq!(digest(&document["body"]).unwrap(), document["body_sha256"]);

        // Key order in the file does not matter, and escapes are preserved.
        let shuffled: Value =
            serde_json::from_str(r#"{"b":[1,{"z":"q\"\n","a":null}],"a":true}"#).unwrap();
        let mut bytes = Vec::new();
        canonical(&shuffled, &mut bytes).unwrap();
        assert_eq!(
            String::from_utf8(bytes).unwrap(),
            r#"{"a":true,"b":[1,{"a":null,"z":"q\"\n"}]}"#
        );
    }

    #[test]
    fn a_live_observation_is_live_and_a_fixture_never_is() {
        let live = parse(&seal(&live_body())).unwrap();
        assert_eq!(live.environment, Environment::Live);
        assert_eq!(live.origin, Origin::PauliObservation);

        let mut other = fixture_body();
        other["environment"] = json!("paper");
        assert_eq!(refusal(&other), "unknown observation environment");
    }

    #[test]
    fn an_edited_file_fails_its_checksum() {
        let edited = FIXTURE.replace("1250.75", "9250.75");
        assert_ne!(edited, FIXTURE);
        assert!(parse(edited.as_bytes()).unwrap_err().contains("checksum"));
    }

    #[test]
    fn a_resealed_file_still_has_to_be_consistent() {
        let mut total = live_body();
        total["cash"][0]["available"] = json!("9250.75");
        assert_eq!(refusal(&total), "inconsistent USD wallet amounts");

        let mut empty = live_body();
        empty["positions"][0]["available"] = json!("0");
        empty["positions"][0]["total"] = json!("0");
        assert_eq!(refusal(&empty), "inconsistent BTC wallet amounts");

        let mut counts = live_body();
        counts["accounts_observed"] = json!(4);
        assert_eq!(refusal(&counts), "wallet counts do not add up");

        let mut misplaced = live_body();
        misplaced["positions"][0]["currency"] = json!("USD");
        assert_eq!(refusal(&misplaced), "misplaced or invalid wallet row");

        let mut clock = live_body();
        clock["observed_end_ms"] = json!(1);
        assert_eq!(refusal(&clock), "invalid observation clock");
    }

    #[test]
    fn authority_claims_are_refused() {
        for (field, value) in [
            ("trading_authorized", json!(true)),
            ("accounting_posted", json!(true)),
            ("key_scope", json!("trade")),
        ] {
            let mut body = live_body();
            body[field] = value;
            assert_eq!(
                refusal(&body),
                "observation claims authority the desk does not accept",
                "{field}"
            );
        }
    }

    #[test]
    fn unknown_layouts_are_refused() {
        let mut extra = live_body();
        extra["marks"] = json!([]);
        assert!(refusal(&extra).contains("unexpected observation layout"));

        let mut missing = live_body();
        missing.as_object_mut().unwrap().remove("positions");
        assert!(refusal(&missing).contains("unexpected observation layout"));

        let mut number = live_body();
        number["cash"][0]["total"] = json!(1275);
        assert!(refusal(&number).contains("unexpected observation layout"));

        let mut float = live_body();
        float["cash"][0]["total"] = json!(1275.75);
        assert!(parse(&seal_unchecked(&float))
            .unwrap_err()
            .contains("not an integer"));

        let newer = String::from_utf8(seal(&live_body()))
            .unwrap()
            .replace("desk-observation.v1", "desk-observation.v2");
        assert_eq!(
            parse(newer.as_bytes()).unwrap_err(),
            "unsupported schema pauli.desk-observation.v2"
        );

        assert!(parse(b"").unwrap_err().contains("not a pauli observation"));
        assert!(parse(b"{\"schema\":1}")
            .unwrap_err()
            .contains("not a pauli observation"));
        assert!(parse(&FIXTURE.as_bytes()[..400])
            .unwrap_err()
            .contains("not a pauli observation"));
    }

    /// An envelope whose checksum cannot be computed by this reader.
    fn seal_unchecked(body: &Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "schema": SCHEMA,
            "body_sha256": "0".repeat(64),
            "body": body,
        }))
        .unwrap()
    }

    #[test]
    fn a_not_ready_wallet_with_amounts_is_kept_apart_and_needs_no_alert() {
        let mut body = live_body();
        let hash = "ab".repeat(32);
        let not_ready = |extra: Value| {
            let mut entry = json!({
                "currency": "CLV",
                "account_hash": hash,
                "reason": "account is not ready",
            });
            for (key, value) in extra.as_object().unwrap() {
                entry[key] = value.clone();
            }
            entry
        };
        body["unreadable_accounts"] = json!([
            not_ready(json!({"available": "12.5", "held": "0.25", "total": "12.75"})),
            {"currency": "SOL", "account_hash": hash, "reason": "account is not ready"},
        ]);
        body["accounts_observed"] = json!(7);

        let observation = parse(&seal(&body)).unwrap();
        // Only the wallet without amounts is an alert.
        assert_eq!(observation.alerts.len(), 1);
        assert!(observation.alerts[0].contains("the SOL wallet"));
        // The amounts are exact, and are not mixed into the positions.
        assert_eq!(observation.positions.len(), 2);
        assert_eq!(observation.not_ready.len(), 1);
        let row = &observation.not_ready[0];
        assert_eq!(row.currency, "CLV");
        assert_eq!(row.total.to_string(), "12.75");
        assert_eq!(row.held.to_string(), "0.25");
        assert_eq!(row.available.to_string(), "12.50");
        assert!(observation
            .detail
            .ends_with("2 unreadable, 1 of them not ready with amounts shown"));

        // Amounts come all together or not at all, and must add up.
        for bad in [
            json!({"total": "12.75"}),
            json!({"available": "12.5", "held": "0.25"}),
            json!({"available": "12.5", "held": "0.25", "total": "12.76"}),
            json!({"available": "0", "held": "0", "total": "0"}),
            json!({"available": "12.5", "held": "0.25", "total": "-12.75"}),
            json!({"available": "12.5", "held": "0.25", "total": "12.75", "note": "x"}),
        ] {
            body["unreadable_accounts"] = json!([not_ready(bad.clone())]);
            body["accounts_observed"] = json!(6);
            assert!(parse(&seal(&body)).is_err(), "{bad}");
        }
    }

    #[test]
    fn unreadable_wallets_become_alerts_and_the_rest_is_shown() {
        let mut body = live_body();
        let hash = "ab".repeat(32);
        body["unreadable_accounts"] = json!([
            {"currency": "SOL", "account_hash": hash, "reason": "account is not ready"},
        ]);
        body["accounts_observed"] = json!(6);

        let observation = parse(&seal(&body)).unwrap();
        assert_eq!(
            observation.alerts,
            [
                "pauli could not read the SOL wallet abababababab: account is not ready. \
              Its balance is not shown."
            ]
        );
        assert_eq!(observation.cash.len(), 1);
        assert_eq!(observation.positions.len(), 2);
        assert!(observation.detail.ends_with("1 unreadable"));

        let many: Vec<Value> = (0..9)
            .map(|_| json!({"currency": "SOL", "account_hash": hash, "reason": "x\ny"}))
            .collect();
        body["unreadable_accounts"] = json!(many);
        body["accounts_observed"] = json!(14);
        let observation = parse(&seal(&body)).unwrap();
        assert_eq!(observation.alerts.len(), MAX_ALERTS + 1);
        assert!(observation.alerts[0].contains(": xy. "));
        assert!(observation.alerts[MAX_ALERTS].contains("3 more wallets"));
    }

    #[test]
    fn decimals_follow_paulis_rules() {
        let parsed = |text: &str| Decimal::parse(text).map(|d| (d.atoms, d.scale));

        assert_eq!(parsed("0"), Some((0, 0)));
        assert_eq!(parsed("25.00"), Some((25, 0)));
        assert_eq!(parsed("0.01500000"), Some((15, 3)));
        assert_eq!(parsed("1250.75"), Some((125_075, 2)));
        assert_eq!(parsed("0.000000000000000001"), Some((1, 18)));
        assert_eq!(parsed("007"), Some((7, 0)));

        for bad in [
            "",
            ".",
            ".5",
            "5.",
            "-1",
            "+1",
            "1e3",
            "1,000",
            " 1",
            "1.2.3",
            "0x10",
            "NaN",
            "0.0000000000000000001",
        ] {
            assert_eq!(parsed(bad), None, "{bad:?}");
        }
        assert_eq!(parsed(&"9".repeat(40)), None);
        assert_eq!(parsed(&"1".repeat(65)), None);
    }

    #[test]
    fn rescaling_is_exact_or_refused() {
        let small = Decimal::parse("0.25").unwrap();
        assert_eq!(small.atoms_at(2), Some(25));
        assert_eq!(small.atoms_at(18), Some(250_000_000_000_000_000));
        assert_eq!(small.atoms_at(1), None);

        // The largest whole number that still fits at 17 places overflows at 18.
        let large = Decimal::parse("3402823669209384634633").unwrap();
        assert_eq!(
            large.atoms_at(17),
            Some(340_282_366_920_938_463_463_300_000_000_000_000_000)
        );
        assert_eq!(large.atoms_at(18), None);

        let wallet = Wallet {
            currency: "SHIB".to_owned(),
            account_hash: "0".repeat(64),
            available: "123456789012.000000000000000001".to_owned(),
            held: "0.999999999999999999".to_owned(),
            total: "123456789013".to_owned(),
        };
        let row = row(&wallet).unwrap();
        assert_eq!(row.total.to_string(), "123456789013.000000000000000000");
        assert_eq!(row.available.to_string(), "123456789012.000000000000000001");
        assert_eq!(row.held.to_string(), "0.999999999999999999");
    }
}
