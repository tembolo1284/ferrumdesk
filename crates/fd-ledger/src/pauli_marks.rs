//! pauli's public top-of-book marks, schema `pauli.desk-marks.v1`.
//!
//! pauli reads the venue's public market data, with no key, and publishes
//! a bid and an ask for each product it was asked for. They are reference
//! prices for display. This module shows them as recorded and computes
//! nothing from them: no mid, no spread and no value.
//!
//! The envelope and checksum are checked by [`crate::pauli`] before the
//! body reaches this module.

use crate::model::{
    Environment, LedgerFrame, MarkRow, MissingMark, Origin, Scope, SourceReport, SourceState,
};
use crate::pauli::{is_label, shown, Decimal};
use crate::Amount;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::{Duration, UNIX_EPOCH};

pub(crate) const SCHEMA: &str = "pauli.desk-marks.v1";

const SOURCE: &str = "public-top-of-book";
const QUOTE: &str = "USD";
const MAX_PRODUCTS: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    environment: String,
    venue: String,
    source: String,
    quote_currency: String,
    observed_start_ms: u64,
    observed_end_ms: u64,
    marks: Vec<Mark>,
    unavailable: Vec<Unavailable>,
    accounting_posted: bool,
    trading_authorized: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mark {
    product: String,
    bid: String,
    ask: String,
    venue_time_ms: u64,
    requested_at_ms: u64,
    received_at_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Unavailable {
    product: String,
    reason: String,
}

/// One product's prices at one common scale.
#[derive(Debug, PartialEq, Eq)]
struct Quote {
    product: String,
    bid: Amount,
    ask: Amount,
    /// The earlier of the venue's book time and pauli's request time.
    as_of_ms: u64,
}

/// A validated marks file, ready to be copied into a frame.
#[derive(Debug)]
pub(crate) struct Marks {
    environment: Environment,
    origin: Origin,
    scope: Scope,
    observed_end_ms: u64,
    detail: String,
    quotes: Vec<Quote>,
    missing: Vec<(String, String)>,
}

pub(crate) fn parse(body: Value) -> Result<Marks, String> {
    let body: Body = serde_json::from_value(body).map_err(|error| {
        format!(
            "unexpected marks layout: {}",
            shown(&error.to_string(), 120)
        )
    })?;

    let (environment, origin) = match body.environment.as_str() {
        "live" => (Environment::Live, Origin::PauliMarks),
        "fixture" => (Environment::Paper, Origin::PauliMarksFixture),
        _ => return Err("unknown marks environment".to_owned()),
    };
    if body.accounting_posted || body.trading_authorized {
        return Err("marks claim authority the desk does not accept".to_owned());
    }
    if !is_label(&body.venue) || body.source != SOURCE || body.quote_currency != QUOTE {
        return Err("invalid venue, source or quote currency".to_owned());
    }
    if body.observed_start_ms == 0 || body.observed_end_ms < body.observed_start_ms {
        return Err("invalid marks clock".to_owned());
    }

    let mut seen = BTreeSet::new();
    let mut quotes = Vec::with_capacity(body.marks.len());
    for mark in &body.marks {
        if !is_product(&mark.product) || !seen.insert(mark.product.as_str()) {
            return Err("invalid or repeated mark product".to_owned());
        }
        quotes.push(quote(mark).ok_or_else(|| format!("inconsistent {} mark", mark.product))?);
    }

    let mut missing = Vec::with_capacity(body.unavailable.len());
    for entry in &body.unavailable {
        let reason = shown(&entry.reason, 120);
        if !is_product(&entry.product) || !seen.insert(entry.product.as_str()) || reason.is_empty()
        {
            return Err("invalid or repeated unavailable product".to_owned());
        }
        missing.push((entry.product.clone(), reason));
    }

    if seen.is_empty() || seen.len() > MAX_PRODUCTS {
        return Err("marks name no product or too many".to_owned());
    }

    Ok(Marks {
        environment,
        origin,
        scope: Scope {
            venue: body.venue,
            account_id: "public market data".to_owned(),
            portfolio_id: "no account".to_owned(),
        },
        observed_end_ms: body.observed_end_ms,
        detail: format!(
            "{} products asked for: {} with a price, {} unavailable",
            seen.len(),
            quotes.len(),
            missing.len()
        ),
        quotes,
        missing,
    })
}

/// Bring a bid and an ask to one scale. A zero bid, a crossed book or a
/// clock that runs backwards means the row is damaged.
fn quote(mark: &Mark) -> Option<Quote> {
    let bid = Decimal::parse(&mark.bid)?;
    let ask = Decimal::parse(&mark.ask)?;
    let scale = bid.scale.max(ask.scale);
    let bid = bid.atoms_at(scale)?;
    let ask = ask.atoms_at(scale)?;

    if bid == 0
        || bid > ask
        || mark.venue_time_ms == 0
        || mark.requested_at_ms == 0
        || mark.received_at_ms < mark.requested_at_ms
    {
        return None;
    }

    Some(Quote {
        product: mark.product.clone(),
        bid: Amount::new(bid, scale)?,
        ask: Amount::new(ask, scale)?,
        as_of_ms: mark.venue_time_ms.min(mark.requested_at_ms),
    })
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

/// Add a validated marks file to the frame, or refuse it when it belongs
/// to the other environment.
pub(crate) fn apply(
    marks: Marks,
    source: usize,
    mut report: SourceReport,
    frame: &mut LedgerFrame,
) {
    report.origin = marks.origin;
    report.scope = Some(marks.scope);
    report.journal_clock = Some(marks.observed_end_ms);
    report.modified = UNIX_EPOCH.checked_add(Duration::from_millis(marks.observed_end_ms));
    report.detail = Some(marks.detail);

    if marks.environment != frame.environment {
        let recorded = match marks.origin {
            Origin::PauliMarksFixture => "a fictional fixture",
            _ => marks.environment.word(),
        };
        report.state = SourceState::Refused(format!(
            "marks are {recorded}, the desk is showing {}",
            frame.environment.word()
        ));
        frame.sources.push(report);
        return;
    }

    frame
        .marks
        .extend(marks.quotes.into_iter().map(|quote| MarkRow {
            source,
            product: quote.product,
            bid: quote.bid,
            ask: quote.ask,
            as_of: UNIX_EPOCH.checked_add(Duration::from_millis(quote.as_of_ms)),
        }));
    frame.missing_marks.extend(
        marks
            .missing
            .into_iter()
            .map(|(product, reason)| MissingMark {
                source,
                product,
                reason,
            }),
    );
    frame.sources.push(report);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FIXTURE: &str =
        include_str!("../fixtures/snapshot-observation/pauli/coinbase-marks.json");

    fn fixture_body() -> Value {
        serde_json::from_str::<Value>(FIXTURE).unwrap()["body"].clone()
    }

    fn live_body() -> Value {
        let mut body = fixture_body();
        body["environment"] = json!("live");
        body
    }

    fn refusal(body: Value) -> String {
        parse(body).unwrap_err()
    }

    #[test]
    fn pauli_fixture_parses_with_exact_prices() {
        let marks = parse(fixture_body()).unwrap();

        assert_eq!(marks.environment, Environment::Paper);
        assert_eq!(marks.origin, Origin::PauliMarksFixture);
        assert_eq!(marks.scope.venue, "coinbase-spot");
        assert_eq!(marks.observed_end_ms, 1_798_300_801_150);
        assert_eq!(
            marks.detail,
            "3 products asked for: 3 with a price, 0 unavailable"
        );
        assert!(marks.missing.is_empty());

        let shown: Vec<(&str, String, String)> = marks
            .quotes
            .iter()
            .map(|quote| {
                (
                    quote.product.as_str(),
                    quote.bid.to_string(),
                    quote.ask.to_string(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("BTC-USD", "100000.00".to_owned(), "100000.01".to_owned()),
                ("ETH-USD", "4000.00".to_owned(), "4000.01".to_owned()),
                ("SOL-USD", "200.00".to_owned(), "200.01".to_owned()),
            ]
        );
    }

    #[test]
    fn a_bid_and_an_ask_share_their_decimals() {
        // Shapes taken from a real read: the venue drops trailing zeros.
        let mut body = live_body();
        body["marks"][0]["bid"] = json!("49280.79");
        body["marks"][0]["ask"] = json!("49280.8");
        body["marks"][1]["bid"] = json!("1579.9");
        body["marks"][1]["ask"] = json!("1580.09");

        let marks = parse(body).unwrap();
        assert_eq!(marks.environment, Environment::Live);
        assert_eq!(marks.origin, Origin::PauliMarks);
        assert_eq!(marks.quotes[0].bid.to_string(), "49280.79");
        assert_eq!(marks.quotes[0].ask.to_string(), "49280.80");
        assert_eq!(marks.quotes[1].bid.to_string(), "1579.90");
        assert_eq!(marks.quotes[1].ask.to_string(), "1580.09");
    }

    #[test]
    fn a_mark_is_as_old_as_the_earlier_of_its_two_clocks() {
        let marks = parse(fixture_body()).unwrap();
        // The fixture's venue time precedes the request.
        assert_eq!(marks.quotes[0].as_of_ms, 1_798_300_800_850);

        // A venue clock that runs ahead cannot make a price look newer
        // than the moment pauli asked for it.
        let mut body = fixture_body();
        body["marks"][0]["venue_time_ms"] = json!(1_798_300_900_000_u64);
        let marks = parse(body).unwrap();
        assert_eq!(marks.quotes[0].as_of_ms, 1_798_300_800_860);
    }

    #[test]
    fn unavailable_products_are_kept_with_their_reasons() {
        let mut body = live_body();
        let removed = body["marks"].as_array_mut().unwrap().remove(1);
        assert_eq!(removed["product"], "ETH-USD");
        body["unavailable"] = json!([
            {"product": "ETH-USD", "reason": "public book returned HTTP 503"},
        ]);

        let marks = parse(body).unwrap();
        assert_eq!(marks.quotes.len(), 2);
        assert_eq!(
            marks.missing,
            [(
                "ETH-USD".to_owned(),
                "public book returned HTTP 503".to_owned()
            )]
        );
        assert_eq!(
            marks.detail,
            "3 products asked for: 2 with a price, 1 unavailable"
        );
    }

    #[test]
    fn damaged_rows_refuse_the_whole_file() {
        let mut crossed = live_body();
        crossed["marks"][0]["bid"] = json!("100000.02");
        assert_eq!(refusal(crossed), "inconsistent BTC-USD mark");

        let mut zero = live_body();
        zero["marks"][2]["bid"] = json!("0");
        assert_eq!(refusal(zero), "inconsistent SOL-USD mark");

        let mut exponent = live_body();
        exponent["marks"][0]["ask"] = json!("1e6");
        assert_eq!(refusal(exponent), "inconsistent BTC-USD mark");

        let mut clock = live_body();
        clock["marks"][0]["received_at_ms"] = json!(1);
        assert_eq!(refusal(clock), "inconsistent BTC-USD mark");

        let mut twice = live_body();
        let row = twice["marks"][0].clone();
        twice["marks"].as_array_mut().unwrap().push(row);
        assert_eq!(refusal(twice), "invalid or repeated mark product");

        let mut both = live_body();
        both["unavailable"] = json!([{"product": "BTC-USD", "reason": "x"}]);
        assert_eq!(refusal(both), "invalid or repeated unavailable product");

        let mut foreign = live_body();
        foreign["marks"][0]["product"] = json!("BTC-EUR");
        assert_eq!(refusal(foreign), "invalid or repeated mark product");

        let mut empty = live_body();
        empty["marks"] = json!([]);
        assert_eq!(refusal(empty), "marks name no product or too many");
    }

    #[test]
    fn a_locked_book_is_accepted() {
        let mut body = live_body();
        body["marks"][0]["ask"] = json!("100000.00");
        let marks = parse(body).unwrap();
        assert_eq!(marks.quotes[0].bid, marks.quotes[0].ask);
    }

    #[test]
    fn authority_claims_and_unknown_layouts_are_refused() {
        let mut authority = live_body();
        authority["trading_authorized"] = json!(true);
        assert_eq!(
            refusal(authority),
            "marks claim authority the desk does not accept"
        );

        let mut source = live_body();
        source["source"] = json!("authenticated");
        assert_eq!(refusal(source), "invalid venue, source or quote currency");

        let mut quote = live_body();
        quote["quote_currency"] = json!("EUR");
        assert_eq!(refusal(quote), "invalid venue, source or quote currency");

        let mut environment = live_body();
        environment["environment"] = json!("paper");
        assert_eq!(refusal(environment), "unknown marks environment");

        let mut extra = live_body();
        extra["marks"][0]["bid_size"] = json!("1");
        assert!(refusal(extra).contains("unexpected marks layout"));

        let mut number = live_body();
        number["marks"][0]["bid"] = json!(100000);
        assert!(refusal(number).contains("unexpected marks layout"));

        let mut clock = live_body();
        clock["observed_end_ms"] = json!(1);
        assert_eq!(refusal(clock), "invalid marks clock");
    }
}
