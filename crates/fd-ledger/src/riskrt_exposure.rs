//! riskrt's exposure summary, schema `riskrt.desk-exposure.v1`.
//!
//! riskrt values the covered holdings from pauli's balances and marks and
//! measures them against limits. This module shows what riskrt recorded.
//! It computes no value, share or limit use of its own, and it checks only
//! that the file is whole and says nothing it should not.
//!
//! The envelope and checksum are checked by [`crate::pauli`] before the
//! body reaches this module.

use crate::model::{
    Environment, ExposureMeasure, ExposureRow, ExposureState, GrossRow, GrossState, LedgerFrame,
    Origin, OutsideRow, Scope, SourceReport, SourceState, ValueRow, ValueState,
};
use crate::pauli::{is_currency, is_hash, is_label, shown, Decimal};
use crate::Amount;
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) const SCHEMA: &str = "riskrt.desk-exposure.v1";

const BASIS: &str = "pauli-desk-observation";
const QUOTE: &str = "USD";
const VALUATION: &str = "ask";
/// How riskrt prices the portfolio value, as opposed to the exposure.
const VALUE_AT: &str = "bid";
const QUANTITY_SCALE: u32 = 8;
const PRICE_SCALE: u32 = 2;
/// The finest tick a line may state for itself, in decimals.
const MAX_PRICE_SCALE: u32 = 18;
const MAX_PRODUCTS: usize = 16;
const MAX_OUTSIDE: usize = 256;
/// riskrt lets a limits file name at most this many wallets as cash.
const MAX_PAR_CASH: usize = 4;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    environment: String,
    venue: String,
    basis: String,
    quote_currency: String,
    valuation: String,
    assessed_at_ms: u64,
    evidence_as_of_ms: u64,
    max_age_seconds: u64,
    policy: PolicyRef,
    inputs: Inputs,
    units: Units,
    assets: Vec<AssetLine>,
    gross: GrossLine,
    // Present only when riskrt was asked to state what the holdings and
    // the cash are worth.
    #[serde(default)]
    portfolio: Option<PortfolioLine>,
    outside: Vec<Outside>,
    complete_and_idle: bool,
    accounting_posted: bool,
    trading_authorized: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyRef {
    version: u64,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    balances: InputRef,
    marks: InputRef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InputRef {
    body_sha256: String,
    observed_start_ms: u64,
    observed_end_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Units {
    quantity_scale: u32,
    price_scale: u32,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase", deny_unknown_fields)]
enum AssetLine {
    Measured {
        product: String,
        total: String,
        available: String,
        // riskrt's own rounding to lots and ticks. Its verify action
        // checks them. The desk shows the exact quantity and price.
        #[serde(rename = "position_lots")]
        _position_lots: u64,
        bid: String,
        ask: String,
        #[serde(rename = "mark_ticks")]
        _mark_ticks: u64,
        // Present only when riskrt measured this product in a finer tick
        // than the file's `units.price_scale`, as it does for a coin
        // priced near a dollar.
        #[serde(default)]
        price_scale: Option<u8>,
        as_of_ms: u64,
        marked_usd: String,
        limit_usd: String,
        utilization_bps: u64,
        headroom_usd: String,
        excess_usd: String,
        breached: bool,
        concentration_bps: Option<u64>,
    },
    Unknown {
        product: String,
        limit_usd: String,
        reason: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase", deny_unknown_fields)]
enum GrossLine {
    Measured {
        marked_usd: String,
        limit_usd: String,
        utilization_bps: u64,
        headroom_usd: String,
        excess_usd: String,
        breached: bool,
    },
    Unknown {
        limit_usd: String,
        reason: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "lowercase", deny_unknown_fields)]
enum PortfolioLine {
    Measured {
        valuation: String,
        // The venue's exact cash total. riskrt's verify action checks it
        // against `cash_usd`. The desk shows the cents riskrt stated.
        cash: String,
        cash_usd: String,
        holdings: Vec<Valued>,
        holdings_usd: String,
        // Present only when the limits file names wallets to count as
        // cash at one dollar a unit.
        #[serde(default)]
        par_cash: Vec<ParCash>,
        #[serde(default)]
        par_cash_usd: Option<String>,
        net_usd: String,
        unvalued_wallets: u64,
    },
    Unknown {
        reason: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParCash {
    currency: String,
    // The wallets' exact total. riskrt's verify action checks it against
    // `value_usd`. The desk shows the dollars riskrt stated.
    total: String,
    value_usd: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Valued {
    product: String,
    value_usd: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Outside {
    currency: String,
    reason: String,
}

/// One covered product, validated.
#[derive(Debug)]
struct Line {
    product: String,
    limit: Amount,
    /// The measurement and its evidence clock, or why there is none.
    state: Result<(ExposureMeasure, u64), String>,
}

/// A validated exposure file, ready to be copied into a frame.
#[derive(Debug)]
pub(crate) struct Exposure {
    environment: Environment,
    origin: Origin,
    scope: Scope,
    assessed_at_ms: u64,
    evidence_as_of_ms: u64,
    detail: String,
    lines: Vec<Line>,
    gross_limit: Amount,
    gross: GrossState,
    /// Boxed so a summary stays about as large as the other files.
    value: Option<Box<ValueState>>,
    outside: Vec<(String, String)>,
}

pub(crate) fn parse(body: Value) -> Result<Exposure, String> {
    let body: Body = serde_json::from_value(body).map_err(|error| {
        format!(
            "unexpected exposure layout: {}",
            shown(&error.to_string(), 120)
        )
    })?;

    let (environment, origin) = match body.environment.as_str() {
        "live" => (Environment::Live, Origin::RiskrtExposure),
        "fixture" => (Environment::Paper, Origin::RiskrtExposureFixture),
        _ => return Err("unknown exposure environment".to_owned()),
    };
    if body.complete_and_idle || body.accounting_posted || body.trading_authorized {
        return Err("exposure claims authority the desk does not accept".to_owned());
    }
    if !is_label(&body.venue)
        || body.basis != BASIS
        || body.quote_currency != QUOTE
        || body.valuation != VALUATION
    {
        return Err("unknown venue, basis, quote currency or valuation".to_owned());
    }
    if body.units.quantity_scale != QUANTITY_SCALE || body.units.price_scale != PRICE_SCALE {
        return Err("unknown exposure units".to_owned());
    }
    if body.policy.version == 0
        || !is_hash(&body.policy.sha256)
        || !is_hash(&body.inputs.balances.body_sha256)
        || !is_hash(&body.inputs.marks.body_sha256)
        || body.max_age_seconds == 0
    {
        return Err("invalid policy or input reference".to_owned());
    }
    for input in [&body.inputs.balances, &body.inputs.marks] {
        if input.observed_start_ms == 0 || input.observed_end_ms < input.observed_start_ms {
            return Err("invalid input clock".to_owned());
        }
    }
    if body.evidence_as_of_ms == 0 || body.evidence_as_of_ms > body.assessed_at_ms {
        return Err("invalid exposure clock".to_owned());
    }
    if body.assets.is_empty() || body.assets.len() > MAX_PRODUCTS {
        return Err("exposure covers no product or too many".to_owned());
    }

    let clocks = body.evidence_as_of_ms..=body.assessed_at_ms;
    let mut seen = BTreeSet::new();
    let mut lines = Vec::with_capacity(body.assets.len());
    for asset in &body.assets {
        let parsed = line(asset).filter(|parsed| match &parsed.state {
            Ok((_, as_of_ms)) => clocks.contains(as_of_ms),
            Err(_) => true,
        });
        let Some(parsed) = parsed else {
            return Err("inconsistent exposure line".to_owned());
        };
        if !seen.insert(parsed.product.clone()) {
            return Err("repeated exposure product".to_owned());
        }
        lines.push(parsed);
    }

    let unknown = lines.iter().filter(|line| line.state.is_err()).count();
    let shares = lines
        .iter()
        .filter_map(|line| line.state.as_ref().ok())
        .filter(|(measure, _)| measure.concentration_bps.is_some())
        .count();
    let (gross_limit, gross) = gross(&body.gross).ok_or("inconsistent gross line")?;
    // riskrt states a total and shares only when every product is measured.
    let whole = unknown == 0;
    if matches!(gross, GrossState::Measured { .. }) != whole
        || shares != if whole { lines.len() } else { 0 }
    {
        return Err("gross line does not match the product lines".to_owned());
    }

    let mut outside = Vec::with_capacity(body.outside.len());
    let mut named = BTreeSet::new();
    for entry in &body.outside {
        let reason = shown(&entry.reason, 120);
        if !is_currency(&entry.currency) || reason.is_empty() || !named.insert(&entry.currency) {
            return Err("invalid or repeated wallet outside".to_owned());
        }
        outside.push((entry.currency.clone(), reason));
    }
    if outside.len() > MAX_OUTSIDE {
        return Err("too many wallets outside".to_owned());
    }

    let value = match &body.portfolio {
        Some(portfolio) => Some(Box::new(
            value(portfolio, &lines, &outside)
                .ok_or("portfolio value does not match the product lines")?,
        )),
        None => None,
    };

    Ok(Exposure {
        environment,
        origin,
        scope: Scope {
            venue: body.venue,
            account_id: "diagnostic exposure".to_owned(),
            portfolio_id: format!(
                "policy v{} sha256:{}",
                body.policy.version,
                &body.policy.sha256[..12]
            ),
        },
        assessed_at_ms: body.assessed_at_ms,
        evidence_as_of_ms: body.evidence_as_of_ms,
        detail: format!(
            "{} covered products: {} measured, {unknown} unknown. Gross {}. {}{} wallets outside",
            lines.len(),
            lines.len() - unknown,
            if whole { "measured" } else { "unknown" },
            match value.as_deref() {
                Some(ValueState::Measured { .. }) => "Value measured. ",
                Some(ValueState::Unknown(_)) => "Value unknown. ",
                None => "",
            },
            outside.len()
        ),
        lines,
        gross_limit,
        gross,
        value,
        outside,
    })
}

/// USD text with exactly two decimals.
fn money(text: &str) -> Option<Amount> {
    let (_, fraction) = text.split_once('.')?;
    if fraction.len() != 2 {
        return None;
    }
    Amount::new(Decimal::parse(text)?.atoms_at(2)?, 2)
}

/// A quantity or a price, with the decimals riskrt recorded.
fn exact(text: &str) -> Option<Amount> {
    let decimal = Decimal::parse(text)?;
    Amount::new(decimal.atoms, decimal.scale)
}

/// Whether `a` is at most `b`, compared exactly.
fn at_most(a: &str, b: &str) -> Option<bool> {
    let (a, b) = (Decimal::parse(a)?, Decimal::parse(b)?);
    let scale = a.scale.max(b.scale);
    Some(a.atoms_at(scale)? <= b.atoms_at(scale)?)
}

/// A product is BASE-USD, with an upper-case base of at most 16 characters.
fn is_product(text: &str) -> bool {
    text.strip_suffix(QUOTE)
        .and_then(|rest| rest.strip_suffix('-'))
        .is_some_and(is_currency)
}

/// A limit line is breached exactly when it records an excess, and then
/// it has no headroom left.
fn limit_is_consistent(headroom: Amount, excess: Amount, breached: bool) -> bool {
    breached != excess.is_zero() && (excess.is_zero() || headroom.is_zero())
}

fn line(asset: &AssetLine) -> Option<Line> {
    match asset {
        AssetLine::Measured {
            product,
            total,
            available,
            bid,
            ask,
            price_scale,
            as_of_ms,
            marked_usd,
            limit_usd,
            utilization_bps,
            headroom_usd,
            excess_usd,
            breached,
            concentration_bps,
            ..
        } => {
            // A line states a tick of its own only when it is finer than
            // the file's.
            if price_scale
                .is_some_and(|scale| !(PRICE_SCALE + 1..=MAX_PRICE_SCALE).contains(&scale.into()))
            {
                return None;
            }
            let limit = money(limit_usd)?;
            let headroom = money(headroom_usd)?;
            let excess = money(excess_usd)?;
            let bid = exact(bid)?;
            if !is_product(product)
                || limit.is_zero()
                || bid.is_zero()
                || !at_most(&bid.to_string(), ask)?
                || !at_most(available, total)?
                || !limit_is_consistent(headroom, excess, *breached)
            {
                return None;
            }
            let measure = ExposureMeasure {
                quantity: exact(total)?,
                mark: exact(ask)?,
                value: money(marked_usd)?,
                utilization_bps: *utilization_bps,
                headroom,
                excess,
                breached: *breached,
                concentration_bps: *concentration_bps,
                as_of: UNIX_EPOCH.checked_add(Duration::from_millis(*as_of_ms)),
            };
            Some(Line {
                product: product.clone(),
                limit,
                state: Ok((measure, *as_of_ms)),
            })
        }
        AssetLine::Unknown {
            product,
            limit_usd,
            reason,
        } => {
            let limit = money(limit_usd)?;
            let reason = shown(reason, 200);
            if !is_product(product) || limit.is_zero() || reason.is_empty() {
                return None;
            }
            Some(Line {
                product: product.clone(),
                limit,
                state: Err(reason),
            })
        }
    }
}

fn gross(line: &GrossLine) -> Option<(Amount, GrossState)> {
    match line {
        GrossLine::Measured {
            marked_usd,
            limit_usd,
            utilization_bps,
            headroom_usd,
            excess_usd,
            breached,
        } => {
            let limit = money(limit_usd)?;
            let headroom = money(headroom_usd)?;
            let excess = money(excess_usd)?;
            if limit.is_zero() || !limit_is_consistent(headroom, excess, *breached) {
                return None;
            }
            let state = GrossState::Measured {
                value: money(marked_usd)?,
                utilization_bps: *utilization_bps,
                headroom,
                excess,
                breached: *breached,
            };
            Some((limit, state))
        }
        GrossLine::Unknown { limit_usd, reason } => {
            let limit = money(limit_usd)?;
            let reason = shown(reason, 200);
            if limit.is_zero() || reason.is_empty() {
                return None;
            }
            Some((limit, GrossState::Unknown(reason)))
        }
    }
}

/// riskrt's value line. The desk adds nothing up: it requires only that
/// the line names the covered products in order, is priced at the bid,
/// names each wallet counted at par once and in order, counts the other
/// wallets outside, and states a value exactly when every product is
/// measured.
fn value(line: &PortfolioLine, lines: &[Line], outside: &[(String, String)]) -> Option<ValueState> {
    let whole = lines.iter().all(|line| line.state.is_ok());
    match line {
        PortfolioLine::Measured {
            valuation,
            cash,
            cash_usd,
            holdings,
            holdings_usd,
            par_cash,
            par_cash_usd,
            net_usd,
            unvalued_wallets,
        } => {
            // A wallet counted at par is still listed outside the limits
            // when it holds anything, and is then not among the unvalued.
            let at_par = |currency: &str| par_cash.iter().any(|entry| entry.currency == currency);
            let unvalued = outside
                .iter()
                .filter(|(currency, _)| !at_par(currency))
                .count();
            if !whole
                || valuation != VALUE_AT
                || exact(cash).is_none()
                || holdings.len() != lines.len()
                || usize::try_from(*unvalued_wallets) != Ok(unvalued)
                || par_cash.is_empty() != par_cash_usd.is_none()
                || par_cash.len() > MAX_PAR_CASH
            {
                return None;
            }
            let mut counted: Vec<(String, Amount)> = Vec::with_capacity(par_cash.len());
            for entry in par_cash {
                let ordered = counted
                    .last()
                    .is_none_or(|(last, _)| *last < entry.currency);
                if !is_currency(&entry.currency) || entry.currency == QUOTE || !ordered {
                    return None;
                }
                exact(&entry.total)?;
                counted.push((entry.currency.clone(), money(&entry.value_usd)?));
            }
            let par_cash_total = match par_cash_usd {
                Some(total) => Some(money(total)?),
                None => None,
            };
            let mut by_product = Vec::with_capacity(holdings.len());
            for (valued, line) in holdings.iter().zip(lines) {
                if valued.product != line.product {
                    return None;
                }
                by_product.push((valued.product.clone(), money(&valued.value_usd)?));
            }
            Some(ValueState::Measured {
                holdings: by_product,
                holdings_total: money(holdings_usd)?,
                cash: money(cash_usd)?,
                par_cash: counted,
                par_cash_total,
                net: money(net_usd)?,
                unvalued_wallets: *unvalued_wallets,
            })
        }
        PortfolioLine::Unknown { reason } => {
            let reason = shown(reason, 200);
            if reason.is_empty() {
                return None;
            }
            Some(ValueState::Unknown(reason))
        }
    }
}

fn at(ms: u64) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_millis(ms))
}

/// Add a validated exposure file to the frame, or refuse it when it
/// belongs to the other environment.
pub(crate) fn apply(
    exposure: Exposure,
    source: usize,
    mut report: SourceReport,
    frame: &mut LedgerFrame,
) {
    report.origin = exposure.origin;
    report.scope = Some(exposure.scope);
    report.journal_clock = Some(exposure.assessed_at_ms);
    // The summary is as old as the oldest evidence under it.
    report.modified = at(exposure.evidence_as_of_ms);
    report.detail = Some(exposure.detail);

    if exposure.environment != frame.environment {
        let recorded = match exposure.origin {
            Origin::RiskrtExposureFixture => "a fictional fixture",
            _ => exposure.environment.word(),
        };
        report.state = SourceState::Refused(format!(
            "exposure is {recorded}, the desk is showing {}",
            frame.environment.word()
        ));
        frame.sources.push(report);
        return;
    }

    frame
        .exposure
        .extend(exposure.lines.into_iter().map(|line| ExposureRow {
            source,
            product: line.product,
            limit: line.limit,
            state: match line.state {
                Ok((measure, _)) => ExposureState::Measured(Box::new(measure)),
                Err(reason) => ExposureState::Unknown(reason),
            },
        }));
    frame.exposure_gross.push(GrossRow {
        source,
        limit: exposure.gross_limit,
        state: exposure.gross,
        as_of: at(exposure.evidence_as_of_ms),
    });
    if let Some(state) = exposure.value {
        frame.exposure_value.push(ValueRow {
            source,
            state: *state,
            as_of: at(exposure.evidence_as_of_ms),
        });
    }
    frame
        .exposure_outside
        .extend(
            exposure
                .outside
                .into_iter()
                .map(|(currency, reason)| OutsideRow {
                    source,
                    currency,
                    reason,
                }),
        );
    frame.sources.push(report);
}
