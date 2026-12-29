//! pauli's view-only order and fill history, schema `pauli.desk-history.v1`.
//!
//! pauli reads the venue's own history for the products it was asked for
//! and publishes the orders the venue still lists as open and the recent
//! fills. This module shows them as recorded. It derives nothing: no base
//! amount for a quote-sized fill, no value, no fee currency, no position
//! and no profit.
//!
//! Identifiers are the hashes pauli published, never the venue's own.
//!
//! The envelope and checksum are checked by [`crate::pauli`] before the
//! body reaches this module.

use crate::model::{
    Alert, Environment, HistoryCoverage, LedgerFrame, MissingHistory, Origin, Scope, SourceReport,
    SourceState, VenueFillRow, VenueOrderRow,
};
use crate::pauli::{is_hash, is_label, shown, Decimal, HASH_PREFIX};
use crate::Amount;
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const SCHEMA: &str = "pauli.desk-history.v1";

const QUOTE: &str = "USD";
const MAX_PRODUCTS: usize = 8;
const MAX_TIME_TEXT: usize = 40;
/// An order in one of these states is finished, so pauli never lists it.
const FINISHED: [&str; 4] = ["FILLED", "CANCELLED", "EXPIRED", "FAILED"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    environment: String,
    venue: String,
    key_scope: String,
    portfolio_hash: String,
    observed_start_ms: u64,
    observed_end_ms: u64,
    fills_from_ms: u64,
    products: Vec<Counts>,
    open_orders: Vec<Order>,
    fills: Vec<Fill>,
    unavailable: Vec<Unavailable>,
    accounting_posted: bool,
    trading_authorized: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Counts {
    product: String,
    orders_seen: u64,
    open_orders: u64,
    fills_seen: u64,
    fills_listed: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    product: String,
    order_hash: String,
    /// Absent when the venue gave no client identifier.
    #[serde(default)]
    client_order_hash: Option<String>,
    side: String,
    status: String,
    filled_size: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fill {
    product: String,
    fill_hash: String,
    order_hash: String,
    side: String,
    price: String,
    size: String,
    size_in_quote: bool,
    commission: String,
    trade_time: String,
    trade_time_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unavailable {
    product: String,
    reason: String,
}

#[derive(Debug, PartialEq, Eq)]
struct OpenOrder {
    product: String,
    order_hash: String,
    client_order_hash: Option<String>,
    side: String,
    status: String,
    filled: Amount,
}

#[derive(Debug, PartialEq, Eq)]
struct Execution {
    product: String,
    fill_hash: String,
    order_hash: String,
    side: String,
    price: Amount,
    size: Amount,
    size_in_quote: bool,
    commission: Amount,
    trade_time: String,
    trade_time_ms: u64,
}

/// A validated history file, ready to be copied into a frame.
#[derive(Debug)]
pub(crate) struct History {
    environment: Environment,
    origin: Origin,
    scope: Scope,
    observed_end_ms: u64,
    fills_from_ms: u64,
    detail: String,
    coverage: Vec<(String, [u64; 4])>,
    orders: Vec<OpenOrder>,
    fills: Vec<Execution>,
    missing: Vec<(String, String)>,
}

pub(crate) fn parse(body: Value) -> Result<History, String> {
    let body: Body = serde_json::from_value(body).map_err(|error| {
        format!(
            "unexpected history layout: {}",
            shown(&error.to_string(), 120)
        )
    })?;

    let (environment, origin) = match body.environment.as_str() {
        "live" => (Environment::Live, Origin::PauliHistory),
        "fixture" => (Environment::Paper, Origin::PauliHistoryFixture),
        _ => return Err("unknown history environment".to_owned()),
    };
    if body.key_scope != "view-only" || body.accounting_posted || body.trading_authorized {
        return Err("history claims authority the desk does not accept".to_owned());
    }
    if !is_label(&body.venue) || !is_hash(&body.portfolio_hash) {
        return Err("invalid venue or portfolio hash".to_owned());
    }
    if body.observed_start_ms == 0
        || body.observed_end_ms < body.observed_start_ms
        || body.fills_from_ms > body.observed_end_ms
    {
        return Err("invalid history clock".to_owned());
    }

    // What each listed product says it holds: open orders, then fills.
    let mut expected: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    let mut coverage = Vec::with_capacity(body.products.len());
    for entry in &body.products {
        if !is_product(&entry.product)
            || entry.open_orders > entry.orders_seen
            || entry.fills_listed > entry.fills_seen
            || expected
                .insert(
                    entry.product.as_str(),
                    (entry.open_orders, entry.fills_listed),
                )
                .is_some()
        {
            return Err("invalid or repeated history product".to_owned());
        }
        coverage.push((
            entry.product.clone(),
            [
                entry.orders_seen,
                entry.open_orders,
                entry.fills_seen,
                entry.fills_listed,
            ],
        ));
    }

    let mut named: BTreeSet<&str> = expected.keys().copied().collect();
    let mut missing = Vec::with_capacity(body.unavailable.len());
    for entry in &body.unavailable {
        let reason = shown(&entry.reason, 120);
        if !is_product(&entry.product) || !named.insert(entry.product.as_str()) || reason.is_empty()
        {
            return Err("invalid or repeated unavailable product".to_owned());
        }
        missing.push((entry.product.clone(), reason));
    }
    if named.is_empty() || named.len() > MAX_PRODUCTS {
        return Err("history names no product or too many".to_owned());
    }

    let mut found: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    let mut seen = BTreeSet::new();

    let mut filled = Vec::with_capacity(body.open_orders.len());
    for order in &body.open_orders {
        let known_client = order.client_order_hash.as_deref().is_none_or(is_hash);
        if !expected.contains_key(order.product.as_str())
            || !is_hash(&order.order_hash)
            || !seen.insert(("order", order.order_hash.as_str()))
            || !known_client
            || !is_side(&order.side)
            || !is_status(&order.status)
            || FINISHED.contains(&order.status.as_str())
        {
            return Err("inconsistent open order row".to_owned());
        }
        filled.push(Decimal::parse(&order.filled_size).ok_or("inconsistent open order row")?);
        found.entry(order.product.as_str()).or_default().0 += 1;
    }

    let mut amounts = Vec::with_capacity(body.fills.len());
    for fill in &body.fills {
        let price = Decimal::parse(&fill.price);
        let size = Decimal::parse(&fill.size);
        let commission = Decimal::parse(&fill.commission);
        let (Some(price), Some(size), Some(commission)) = (price, size, commission) else {
            return Err("inconsistent fill row".to_owned());
        };
        if !expected.contains_key(fill.product.as_str())
            || !is_hash(&fill.fill_hash)
            || !seen.insert(("fill", fill.fill_hash.as_str()))
            || !is_hash(&fill.order_hash)
            || !is_side(&fill.side)
            || price.atoms == 0
            || size.atoms == 0
            || fill.trade_time.is_empty()
            || fill.trade_time.len() > MAX_TIME_TEXT
            || shown(&fill.trade_time, MAX_TIME_TEXT) != fill.trade_time
            || fill.trade_time_ms < body.fills_from_ms
        {
            return Err("inconsistent fill row".to_owned());
        }
        amounts.push((price, size, commission));
        found.entry(fill.product.as_str()).or_default().1 += 1;
    }

    for (product, counts) in &expected {
        if found.get(product).copied().unwrap_or_default() != *counts {
            return Err("history counts do not match the listed rows".to_owned());
        }
    }

    let orders = open_orders(&body.open_orders, &filled).ok_or("history amount is too large")?;
    let fills = executions(&body.fills, &amounts).ok_or("history amount is too large")?;

    let listed: u64 = coverage.iter().map(|(_, counts)| counts[3]).sum();
    let fills_seen = coverage
        .iter()
        .try_fold(0_u64, |sum, (_, counts)| sum.checked_add(counts[2]))
        .ok_or("history counts are too large")?;

    Ok(History {
        environment,
        origin,
        scope: Scope {
            venue: body.venue,
            account_id: "view-only orders and fills".to_owned(),
            portfolio_id: format!("sha256:{}", &body.portfolio_hash[..HASH_PREFIX]),
        },
        observed_end_ms: body.observed_end_ms,
        fills_from_ms: body.fills_from_ms,
        detail: format!(
            "{} products asked for, {} unavailable. Open orders: {}. Fills listed: {} of {} seen",
            named.len(),
            missing.len(),
            orders.len(),
            listed,
            fills_seen
        ),
        coverage,
        orders,
        fills,
        missing,
    })
}

/// Open orders, with the filled sizes of one product at one scale.
fn open_orders(rows: &[Order], filled: &[Decimal]) -> Option<Vec<OpenOrder>> {
    let mut scales: BTreeMap<&str, u32> = BTreeMap::new();
    for (row, amount) in rows.iter().zip(filled) {
        let scale = scales.entry(row.product.as_str()).or_default();
        *scale = (*scale).max(amount.scale);
    }

    rows.iter()
        .zip(filled)
        .map(|(row, amount)| {
            let scale = scales[row.product.as_str()];
            Some(OpenOrder {
                product: row.product.clone(),
                order_hash: row.order_hash.clone(),
                client_order_hash: row.client_order_hash.clone(),
                side: row.side.clone(),
                status: row.status.clone(),
                filled: Amount::new(amount.atoms_at(scale)?, scale)?,
            })
        })
        .collect()
}

/// Fills, with each column of one product at one scale so the digits line
/// up. Base-sized and quote-sized fills are scaled apart, and commissions
/// share one scale across the file. No digit is changed.
fn executions(rows: &[Fill], amounts: &[(Decimal, Decimal, Decimal)]) -> Option<Vec<Execution>> {
    let mut prices: BTreeMap<&str, u32> = BTreeMap::new();
    let mut sizes: BTreeMap<(&str, bool), u32> = BTreeMap::new();
    let mut commission_scale = 0;
    for (row, (price, size, commission)) in rows.iter().zip(amounts) {
        let scale = prices.entry(row.product.as_str()).or_default();
        *scale = (*scale).max(price.scale);
        let scale = sizes
            .entry((row.product.as_str(), row.size_in_quote))
            .or_default();
        *scale = (*scale).max(size.scale);
        commission_scale = commission_scale.max(commission.scale);
    }

    rows.iter()
        .zip(amounts)
        .map(|(row, (price, size, commission))| {
            let price_scale = prices[row.product.as_str()];
            let size_scale = sizes[&(row.product.as_str(), row.size_in_quote)];
            Some(Execution {
                product: row.product.clone(),
                fill_hash: row.fill_hash.clone(),
                order_hash: row.order_hash.clone(),
                side: row.side.clone(),
                price: Amount::new(price.atoms_at(price_scale)?, price_scale)?,
                size: Amount::new(size.atoms_at(size_scale)?, size_scale)?,
                size_in_quote: row.size_in_quote,
                commission: Amount::new(commission.atoms_at(commission_scale)?, commission_scale)?,
                trade_time: row.trade_time.clone(),
                trade_time_ms: row.trade_time_ms,
            })
        })
        .collect()
}

/// A product is BASE-USD, with an upper-case base of at most 16 characters.
fn is_product(text: &str) -> bool {
    text.strip_suffix(QUOTE)
        .and_then(|rest| rest.strip_suffix('-'))
        .is_some_and(|base| {
            !base.is_empty()
                && base.len() <= 16
                && base
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        })
}

fn is_side(text: &str) -> bool {
    matches!(text, "BUY" | "SELL")
}

/// The venue's status word: upper-case letters and underscores.
fn is_status(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 40
        && text
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
}

fn moment(ms: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_millis(ms))
}

/// Add a validated history file to the frame, or refuse it when it belongs
/// to the other environment.
pub(crate) fn apply(
    history: History,
    source: usize,
    mut report: SourceReport,
    frame: &mut LedgerFrame,
) {
    report.origin = history.origin;
    report.scope = Some(history.scope);
    report.journal_clock = Some(history.observed_end_ms);
    report.modified = moment(history.observed_end_ms);
    report.detail = Some(history.detail);

    if history.environment != frame.environment {
        let recorded = match history.origin {
            Origin::PauliHistoryFixture => "a fictional fixture",
            _ => history.environment.word(),
        };
        report.state = SourceState::Refused(format!(
            "history is {recorded}, the desk is showing {}",
            frame.environment.word()
        ));
        frame.sources.push(report);
        return;
    }

    let fills_from = moment(history.fills_from_ms);
    frame
        .history_coverage
        .extend(
            history
                .coverage
                .into_iter()
                .map(|(product, counts)| HistoryCoverage {
                    source,
                    product,
                    orders_seen: counts[0],
                    open_orders: counts[1],
                    fills_seen: counts[2],
                    fills_listed: counts[3],
                    fills_from,
                }),
        );
    frame
        .venue_orders
        .extend(history.orders.into_iter().map(|row| VenueOrderRow {
            source,
            product: row.product,
            order_hash: row.order_hash,
            client_order_hash: row.client_order_hash,
            side: row.side,
            status: row.status,
            filled: row.filled,
        }));
    frame
        .venue_fills
        .extend(history.fills.into_iter().map(|row| VenueFillRow {
            source,
            product: row.product,
            fill_hash: row.fill_hash,
            order_hash: row.order_hash,
            side: row.side,
            price: row.price,
            size: row.size,
            size_in_quote: row.size_in_quote,
            commission: row.commission,
            trade_time: row.trade_time,
            traded_at: moment(row.trade_time_ms),
        }));
    frame
        .missing_history
        .extend(
            history
                .missing
                .into_iter()
                .map(|(product, reason)| MissingHistory {
                    source,
                    product,
                    reason,
                }),
        );
    frame.sources.push(report);
}

/// Orders and fills belong to one portfolio. When a loaded history is for
/// another portfolio than every loaded balance source of its venue, say
/// so. The rows stay, each under its own source and scope.
pub(crate) fn check_portfolios(frame: &mut LedgerFrame) {
    let is_history =
        |origin: Origin| matches!(origin, Origin::PauliHistory | Origin::PauliHistoryFixture);
    let is_balances =
        |origin: Origin| matches!(origin, Origin::PauliObservation | Origin::PauliFixture);

    let mut alerts = Vec::new();
    for (index, history) in frame.sources.iter().enumerate() {
        let Some(scope) = history.scope.as_ref() else {
            continue;
        };
        if !history.is_loaded() || !is_history(history.origin) {
            continue;
        }

        let mut portfolios = frame
            .sources
            .iter()
            .filter(|source| source.is_loaded() && is_balances(source.origin))
            .filter_map(|source| source.scope.as_ref())
            .filter(|other| other.venue == scope.venue)
            .map(|other| other.portfolio_id.as_str())
            .peekable();

        if portfolios.peek().is_some() && portfolios.all(|other| other != scope.portfolio_id) {
            alerts.push(Alert {
                source: index,
                text: "orders and fills are for another portfolio than the balances shown"
                    .to_owned(),
            });
        }
    }
    frame.alerts.extend(alerts);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FIXTURE: &str =
        include_str!("../fixtures/snapshot-observation/pauli/coinbase-history.json");

    fn fixture_body() -> Value {
        serde_json::from_str::<Value>(FIXTURE).unwrap()["body"].clone()
    }

    fn refusal(edit: impl FnOnce(&mut Value)) -> String {
        let mut body = fixture_body();
        edit(&mut body);
        parse(body).unwrap_err()
    }

    #[test]
    fn pauli_fixture_parses_with_exact_amounts() {
        let history = parse(fixture_body()).unwrap();

        assert_eq!(history.environment, Environment::Paper);
        assert_eq!(history.origin, Origin::PauliHistoryFixture);
        assert_eq!(history.scope.venue, "coinbase-spot");
        assert_eq!(history.scope.portfolio_id, "sha256:11e594f48195");
        assert_eq!(history.observed_end_ms, 1_798_300_801_650);
        assert_eq!(history.fills_from_ms, 1_797_696_001_650);
        assert_eq!(
            history.detail,
            "3 products asked for, 0 unavailable. Open orders: 1. Fills listed: 3 of 4 seen"
        );
        assert_eq!(
            history.coverage,
            [
                ("BTC-USD".to_owned(), [3, 1, 3, 2]),
                ("ETH-USD".to_owned(), [2, 0, 1, 1]),
                ("SOL-USD".to_owned(), [0, 0, 0, 0]),
            ]
        );
        assert!(history.missing.is_empty());

        assert_eq!(history.orders.len(), 1);
        let order = &history.orders[0];
        assert_eq!(order.product, "BTC-USD");
        assert_eq!(order.side, "BUY");
        assert_eq!(order.status, "OPEN");
        assert_eq!(order.filled.to_string(), "0.001");
        assert!(order.client_order_hash.as_deref().is_some_and(is_hash));

        let shown: Vec<[String; 5]> = history
            .fills
            .iter()
            .map(|fill| {
                [
                    fill.product.clone(),
                    fill.price.to_string(),
                    fill.size.to_string(),
                    fill.commission.to_string(),
                    fill.trade_time.clone(),
                ]
            })
            .collect();
        assert_eq!(
            shown,
            [
                [
                    "BTC-USD",
                    "99000",
                    "0.0005",
                    "0.2970",
                    "2026-12-24T09:30:15Z"
                ],
                [
                    "ETH-USD",
                    "4000",
                    "25",
                    "0.1500",
                    "2026-12-25T12:00:00.123456Z"
                ],
                [
                    "BTC-USD",
                    "99950",
                    "0.0010",
                    "0.5997",
                    "2026-12-26T15:58:00.125Z"
                ],
            ]
            .map(|row| row.map(str::to_owned))
        );
        assert!(history.fills[1].size_in_quote);
        assert!(!history.fills[0].size_in_quote);
        assert_eq!(history.fills[2].order_hash, order.order_hash);
        assert_eq!(history.fills[0].trade_time_ms, 1_798_104_615_000);
    }

    #[test]
    fn columns_of_one_product_share_their_decimals() {
        // Shapes a venue returns: trailing zeros dropped on some rows.
        let mut body = fixture_body();
        body["fills"][0]["price"] = json!("99000.5");
        body["fills"][2]["price"] = json!("99950.25");
        body["fills"][0]["size"] = json!("0.0005");
        body["fills"][2]["size"] = json!("0.00163807");
        body["fills"][1]["commission"] = json!("0.149999999999999999");
        let history = parse(body).unwrap();

        let fills = &history.fills;
        assert_eq!(fills[0].price.to_string(), "99000.50");
        assert_eq!(fills[2].price.to_string(), "99950.25");
        assert_eq!(fills[0].size.to_string(), "0.00050000");
        assert_eq!(fills[2].size.to_string(), "0.00163807");
        // Another product, and a quote-sized fill, keep their own scale.
        assert_eq!(fills[1].price.to_string(), "4000");
        assert_eq!(fills[1].size.to_string(), "25");
        // Commissions share one scale across the file.
        assert_eq!(fills[1].commission.to_string(), "0.149999999999999999");
        assert_eq!(fills[0].commission.to_string(), "0.297000000000000000");
    }

    #[test]
    fn a_live_history_is_live_and_an_order_may_lack_a_client_hash() {
        let mut body = fixture_body();
        body["environment"] = json!("live");
        body["open_orders"][0]
            .as_object_mut()
            .unwrap()
            .remove("client_order_hash");
        body["open_orders"][0]["status"] = json!("UNKNOWN_ORDER_STATUS");
        let history = parse(body).unwrap();

        assert_eq!(history.environment, Environment::Live);
        assert_eq!(history.origin, Origin::PauliHistory);
        assert_eq!(history.orders[0].client_order_hash, None);
        assert_eq!(history.orders[0].status, "UNKNOWN_ORDER_STATUS");
    }

    #[test]
    fn an_unavailable_product_is_kept_with_its_reason() {
        let mut body = fixture_body();
        body["products"].as_array_mut().unwrap().remove(2);
        body["unavailable"] =
            json!([{"product": "SOL-USD", "reason": "history returned HTTP 503"}]);
        let history = parse(body).unwrap();

        assert_eq!(
            history.missing,
            [("SOL-USD".to_owned(), "history returned HTTP 503".to_owned())]
        );
        assert_eq!(
            history.detail,
            "3 products asked for, 1 unavailable. Open orders: 1. Fills listed: 3 of 4 seen"
        );
    }

    #[test]
    fn authority_scope_and_clock_are_checked() {
        assert_eq!(
            refusal(|body| body["trading_authorized"] = json!(true)),
            "history claims authority the desk does not accept"
        );
        assert_eq!(
            refusal(|body| body["accounting_posted"] = json!(true)),
            "history claims authority the desk does not accept"
        );
        assert_eq!(
            refusal(|body| body["key_scope"] = json!("trade")),
            "history claims authority the desk does not accept"
        );
        assert_eq!(
            refusal(|body| body["environment"] = json!("paper")),
            "unknown history environment"
        );
        assert_eq!(
            refusal(|body| body["portfolio_hash"] = json!("abc")),
            "invalid venue or portfolio hash"
        );
        assert_eq!(
            refusal(|body| body["venue"] = json!("Coinbase Spot")),
            "invalid venue or portfolio hash"
        );
        assert_eq!(
            refusal(|body| body["observed_start_ms"] = json!(0)),
            "invalid history clock"
        );
        assert_eq!(
            refusal(|body| body["observed_end_ms"] = json!(1)),
            "invalid history clock"
        );
        assert_eq!(
            refusal(|body| body["fills_from_ms"] = json!(1_798_300_801_651_u64)),
            "invalid history clock"
        );
        assert!(refusal(|body| body["extra"] = json!(1)).starts_with("unexpected history layout"));
        assert!(refusal(|body| body["fills"][0]["trade_id"] = json!("x"))
            .starts_with("unexpected history layout"));
    }

    #[test]
    fn products_and_counts_must_agree_with_the_rows() {
        let product = "invalid or repeated history product";
        assert_eq!(
            refusal(|body| body["products"][0]["product"] = json!("BTC-EUR")),
            product
        );
        assert_eq!(
            refusal(|body| body["products"][1]["product"] = json!("BTC-USD")),
            product
        );
        assert_eq!(
            refusal(|body| body["products"][0]["orders_seen"] = json!(0)),
            product
        );
        assert_eq!(
            refusal(|body| body["products"][0]["fills_seen"] = json!(1)),
            product
        );

        let counts = "history counts do not match the listed rows";
        assert_eq!(
            refusal(|body| body["products"][0]["open_orders"] = json!(0)),
            counts
        );
        assert_eq!(
            refusal(|body| body["products"][0]["fills_listed"] = json!(3)),
            counts
        );
        assert_eq!(
            refusal(|body| {
                body["fills"].as_array_mut().unwrap().remove(0);
            }),
            counts
        );

        let unavailable = "invalid or repeated unavailable product";
        assert_eq!(
            refusal(|body| body["unavailable"] = json!([{"product": "BTC-USD", "reason": "x"}])),
            unavailable
        );
        assert_eq!(
            refusal(|body| body["unavailable"] = json!([{"product": "ADA-USD", "reason": ""}])),
            unavailable
        );
        assert_eq!(
            refusal(|body| {
                body["products"] = json!([]);
                body["open_orders"] = json!([]);
                body["fills"] = json!([]);
            }),
            "history names no product or too many"
        );
        assert_eq!(
            refusal(|body| {
                let extra: Vec<Value> = (0..6)
                    .map(|index| json!({"product": format!("A{index}-USD"), "reason": "x"}))
                    .collect();
                body["unavailable"] = json!(extra);
            }),
            "history names no product or too many"
        );
    }

    #[test]
    fn damaged_order_rows_refuse_the_whole_file() {
        let order = "inconsistent open order row";
        let edits: [fn(&mut Value); 9] = [
            |row| row["product"] = json!("ADA-USD"),
            |row| row["order_hash"] = json!("abc"),
            |row| row["client_order_hash"] = json!("abc"),
            |row| row["side"] = json!("HOLD"),
            |row| row["status"] = json!("open"),
            |row| row["status"] = json!("FILLED"),
            |row| row["status"] = json!("CANCELLED"),
            |row| row["filled_size"] = json!("-1"),
            |row| row["filled_size"] = json!("1e-3"),
        ];
        for (index, edit) in edits.iter().enumerate() {
            assert_eq!(
                refusal(|body| edit(&mut body["open_orders"][0])),
                order,
                "edit {index}"
            );
        }

        // The same order listed twice.
        assert_eq!(
            refusal(|body| {
                let again = body["open_orders"][0].clone();
                body["open_orders"].as_array_mut().unwrap().push(again);
                body["products"][0]["open_orders"] = json!(2);
            }),
            order
        );
    }

    #[test]
    fn damaged_fill_rows_refuse_the_whole_file() {
        let fill = "inconsistent fill row";
        let edits: [fn(&mut Value); 11] = [
            |row| row["product"] = json!("ADA-USD"),
            |row| row["fill_hash"] = json!("abc"),
            |row| row["order_hash"] = json!("abc"),
            |row| row["side"] = json!("buy"),
            |row| row["price"] = json!("0"),
            |row| row["price"] = json!("1,000.00"),
            |row| row["size"] = json!("0.0"),
            |row| row["commission"] = json!(""),
            |row| row["trade_time"] = json!(""),
            |row| row["trade_time"] = json!("2026-12-24\n09:30"),
            // Before the window pauli says it listed.
            |row| row["trade_time_ms"] = json!(1_797_696_001_649_u64),
        ];
        for (index, edit) in edits.iter().enumerate() {
            assert_eq!(
                refusal(|body| edit(&mut body["fills"][0])),
                fill,
                "edit {index}"
            );
        }

        // The same fill listed twice.
        assert_eq!(
            refusal(|body| {
                let first = body["fills"][0]["fill_hash"].clone();
                body["fills"][2]["fill_hash"] = first;
            }),
            fill
        );
    }
}
