//! Reads riskrt's exposure summary through a snapshot directory.
//!
//! The paper fixture is riskrt's own fictional file, byte for byte. Other
//! cases are built here from its fictional values and sealed the way
//! riskrt seals them. Nothing here checks riskrt's arithmetic: the desk
//! shows what riskrt recorded and computes none of it.

use fd_ledger::{
    Environment, ExposureState, Freshness, GrossState, LedgerFrame, LedgerSource, Origin,
    SnapshotDir, SourceState, ValueState, MARKER_FILE,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const EXPOSURE: &str = "riskrt/crypto-exposure.json";
const BALANCES: &str = "pauli/coinbase-accounts.json";
const SCHEMA: &str = "riskrt.desk-exposure.v1";
/// The oldest evidence under the fixture summary.
const EVIDENCE_MS: u64 = 1_798_300_800_000;
const LIMIT: Duration = Duration::from_secs(120);

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/snapshot-observation")
}

fn fixture_text(relative: &str) -> String {
    fs::read_to_string(fixture().join(relative)).unwrap()
}

fn body() -> Value {
    serde_json::from_str::<Value>(&fixture_text(EXPOSURE)).unwrap()["body"].clone()
}

fn live_body() -> Value {
    let mut body = body();
    body["environment"] = json!("live");
    body
}

/// The seal riskrt and pauli share: SHA-256 of the body as compact JSON
/// with sorted keys.
fn seal(schema: &str, body: &Value) -> String {
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(body).unwrap()));
    let document = json!({"schema": schema, "body_sha256": digest, "body": body});
    serde_json::to_string_pretty(&document).unwrap()
}

/// A fresh snapshot directory holding the given files.
fn snapshot(name: &str, marker: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(MARKER_FILE),
        format!("ferrumdesk-snapshot-v1 {marker}\n"),
    )
    .unwrap();
    for (relative, text) in files {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    dir
}

fn at(seconds_after_evidence: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(EVIDENCE_MS) + Duration::from_secs(seconds_after_evidence)
}

fn read(root: &Path, environment: Environment) -> LedgerFrame {
    SnapshotDir::new(root, environment).read(at(10))
}

/// Read a live snapshot holding only this exposure body.
fn read_live(name: &str, body: &Value) -> LedgerFrame {
    let text = seal(SCHEMA, body);
    read(
        &snapshot(name, "live", &[(EXPOSURE, text.as_str())]),
        Environment::Live,
    )
}

fn unreadable(name: &str, edit: impl FnOnce(&mut Value)) -> String {
    let mut body = live_body();
    edit(&mut body);
    let frame = read_live(name, &body);
    assert!(frame.exposure.is_empty(), "{name} shows a number");
    assert!(frame.exposure_gross.is_empty(), "{name} shows a total");
    assert!(frame.exposure_value.is_empty(), "{name} shows a worth");
    match &frame.sources[0].state {
        SourceState::Unreadable(reason) => reason.clone(),
        other => panic!("{name}: expected an unreadable source, got {other:?}"),
    }
}

#[test]
fn riskrt_fixture_is_shown_as_fictional_paper_exposure() {
    let frame = read(&fixture(), Environment::Paper);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    // Balances, history, marks and riskrt's exposure summary.
    assert_eq!(frame.loaded_sources(), 4);
    assert_eq!(frame.loaded_ledger_sources(), 1);
    let index = frame
        .sources
        .iter()
        .position(|source| source.path.ends_with(EXPOSURE))
        .expect("an exposure source");
    let source = &frame.sources[index];
    assert_eq!(source.state, SourceState::Loaded);
    assert_eq!(source.origin, Origin::RiskrtExposureFixture);
    assert!(source.origin.label().contains("fictional"));
    assert!(!source.origin.is_ledger());
    assert_eq!(
        source.scope.as_ref().unwrap().to_string(),
        "coinbase-spot / diagnostic exposure / policy v1 sha256:89e57a9432ef"
    );
    assert_eq!(
        source.detail.as_deref(),
        Some("3 covered products: 3 measured, 0 unknown. Gross measured. 0 wallets outside")
    );

    let products: Vec<&str> = frame
        .exposure
        .iter()
        .map(|row| {
            assert_eq!(row.source, index);
            row.product.as_str()
        })
        .collect();
    assert_eq!(products, ["BTC-USD", "ETH-USD", "SOL-USD"]);

    let btc = &frame.exposure[0];
    let measure = btc.measure().unwrap();
    assert_eq!(btc.limit.to_string(), "2000.00");
    assert_eq!(measure.quantity.to_string(), "0.015");
    assert_eq!(measure.mark.to_string(), "100000.01");
    assert_eq!(measure.value.to_string(), "1500.01");
    assert_eq!(measure.utilization_bps, 7_501);
    assert_eq!(measure.headroom.to_string(), "499.99");
    assert_eq!(measure.concentration_bps, Some(5_556));
    assert!(!measure.breached);

    let eth = frame.exposure[1].measure().unwrap();
    assert_eq!(eth.value.to_string(), "1200.01");
    assert_eq!(eth.excess.to_string(), "200.01");
    assert_eq!(eth.utilization_bps, 12_001);
    assert!(eth.breached);

    // An empty wallet is a measured zero, which is not the same as unknown.
    let sol = frame.exposure[2].measure().unwrap();
    assert_eq!(sol.quantity.to_string(), "0");
    assert_eq!(sol.value.to_string(), "0.00");

    assert_eq!(frame.exposure_gross.len(), 1);
    let gross = &frame.exposure_gross[0];
    assert_eq!(gross.limit.to_string(), "5000.00");
    match &gross.state {
        GrossState::Measured {
            value,
            utilization_bps,
            breached,
            ..
        } => {
            assert_eq!(value.to_string(), "2700.02");
            assert_eq!(*utilization_bps, 5_401);
            assert!(!breached);
        }
        other => panic!("expected a measured gross, got {other:?}"),
    }
    assert!(frame.exposure_outside.is_empty());
    // riskrt was not asked for a value here, so the file states none.
    assert!(frame.exposure_value.is_empty());

    // The summary adds no balance, position, hold, order or mark.
    assert_eq!(frame.balances.len(), 1);
    assert_eq!(frame.positions.len(), 2);
    assert_eq!(frame.marks.len(), 3);
    assert!(frame.holds.is_empty());
    assert!(frame.orders.is_empty());
}

#[test]
fn exposure_ages_from_the_oldest_evidence_under_it() {
    let frame = read(&fixture(), Environment::Paper);
    let btc = &frame.exposure[0];

    assert_eq!(btc.age(at(10)), Some(Duration::from_secs(10)));
    assert_eq!(btc.freshness(at(10), LIMIT), Freshness::Fresh);
    assert_eq!(btc.freshness(at(121), LIMIT), Freshness::Stale);
    assert_eq!(frame.exposure_gross[0].as_of, Some(at(0)));

    // The source is as old as its evidence, however lately riskrt assessed it.
    let source = frame
        .sources
        .iter()
        .find(|source| source.path.ends_with(EXPOSURE))
        .unwrap();
    assert_eq!(source.modified, Some(at(0)));
    assert_eq!(source.journal_clock, Some(1_798_300_801_150));
}

#[test]
fn live_exposure_is_shown_live_and_never_mixed_with_paper() {
    let frame = read_live("exposure-live", &live_body());
    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert_eq!(frame.sources[0].state, SourceState::Loaded);
    assert_eq!(frame.sources[0].origin, Origin::RiskrtExposure);
    assert_eq!(frame.exposure.len(), 3);
    assert_eq!(frame.loaded_ledger_sources(), 0);

    let fictional = fixture_text(EXPOSURE);
    let dir = snapshot(
        "exposure-fixture-in-live",
        "live",
        &[(EXPOSURE, fictional.as_str())],
    );
    let frame = read(&dir, Environment::Live);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused(
            "exposure is a fictional fixture, the desk is showing live".to_owned()
        )
    );
    assert!(frame.exposure.is_empty());
    assert!(frame.exposure_gross.is_empty());

    let live = seal(SCHEMA, &live_body());
    let dir = snapshot(
        "exposure-live-in-paper",
        "paper",
        &[(EXPOSURE, live.as_str())],
    );
    let frame = read(&dir, Environment::Paper);
    assert_eq!(
        frame.sources[0].state,
        SourceState::Refused("exposure is live, the desk is showing paper".to_owned())
    );
    assert!(frame.exposure.is_empty());
}

#[test]
fn an_unknown_product_is_shown_as_unknown_with_no_total() {
    let mut body = live_body();
    body["assets"][2] = json!({
        "status": "unknown",
        "product": "SOL-USD",
        "limit_usd": "500.00",
        "reason": "pauli has no SOL-USD price: public book request failed",
    });
    body["assets"][0]["concentration_bps"] = Value::Null;
    body["assets"][1]["concentration_bps"] = Value::Null;
    body["gross"] = json!({
        "status": "unknown",
        "limit_usd": "5000.00",
        "reason": "1 of 3 covered products could not be measured",
    });
    body["outside"] = json!([
        {"currency": "CLV", "reason": "wallet unreadable"},
        {"currency": "GRT", "reason": "not modelled by riskrt"},
    ]);

    let frame = read_live("exposure-unknown", &body);
    assert_eq!(frame.sources[0].state, SourceState::Loaded);
    assert_eq!(
        frame.sources[0].detail.as_deref(),
        Some("3 covered products: 2 measured, 1 unknown. Gross unknown. 2 wallets outside")
    );

    let sol = &frame.exposure[2];
    assert_eq!(sol.limit.to_string(), "500.00");
    assert_eq!(
        sol.state,
        ExposureState::Unknown("pauli has no SOL-USD price: public book request failed".to_owned())
    );
    assert_eq!(sol.measure(), None);
    assert_eq!(sol.freshness(at(10), LIMIT), Freshness::Unknown);

    // The measured lines stay, without a share.
    let btc = frame.exposure[0].measure().unwrap();
    assert_eq!(btc.value.to_string(), "1500.01");
    assert_eq!(btc.concentration_bps, None);

    assert_eq!(
        frame.exposure_gross[0].state,
        GrossState::Unknown("1 of 3 covered products could not be measured".to_owned())
    );
    let outside: Vec<(&str, &str)> = frame
        .exposure_outside
        .iter()
        .map(|row| (row.currency.as_str(), row.reason.as_str()))
        .collect();
    assert_eq!(
        outside,
        [
            ("CLV", "wallet unreadable"),
            ("GRT", "not modelled by riskrt")
        ]
    );
}

/// The fixture summary, live, with 1000.5 ADA added. The ADA line, the
/// shares and the gross are what riskrt's own code writes for it. riskrt
/// measures ADA in a tick of 0.000001 USD and says so on the line.
fn body_with_ada() -> Value {
    let mut body = live_body();
    body["assets"][0]["concentration_bps"] = json!(4868);
    body["assets"][1]["concentration_bps"] = json!(3895);
    body["assets"].as_array_mut().unwrap().push(json!({
        "status": "measured",
        "product": "ADA-USD",
        "total": "1000.5",
        "available": "1000.5",
        "position_lots": 100_050_000_000_u64,
        "bid": "0.3812",
        "ask": "0.38125",
        "mark_ticks": 381_250,
        "price_scale": 6,
        "as_of_ms": EVIDENCE_MS,
        "marked_usd": "381.45",
        "limit_usd": "500.00",
        "utilization_bps": 7629,
        "headroom_usd": "118.55",
        "excess_usd": "0.00",
        "breached": false,
        "concentration_bps": 1238,
    }));
    body["gross"] = json!({
        "status": "measured",
        "marked_usd": "3081.47",
        "limit_usd": "5000.00",
        "utilization_bps": 6163,
        "headroom_usd": "1918.53",
        "excess_usd": "0.00",
        "breached": false,
    });
    body
}

#[test]
fn a_line_measured_in_a_finer_tick_is_read_with_its_exact_price() {
    let frame = read_live("exposure-fine-tick", &body_with_ada());
    assert_eq!(frame.sources[0].state, SourceState::Loaded);
    assert_eq!(
        frame.sources[0].detail.as_deref(),
        Some("4 covered products: 4 measured, 0 unknown. Gross measured. 0 wallets outside")
    );

    // The desk shows riskrt's exact quantity, price and value. It does
    // not use the tick for anything.
    let ada = &frame.exposure[3];
    assert_eq!(ada.product, "ADA-USD");
    assert_eq!(ada.limit.to_string(), "500.00");
    let measure = ada.measure().unwrap();
    assert_eq!(measure.quantity.to_string(), "1000.5");
    assert_eq!(measure.mark.to_string(), "0.38125");
    assert_eq!(measure.value.to_string(), "381.45");
    assert_eq!(measure.utilization_bps, 7629);
    assert_eq!(measure.concentration_bps, Some(1238));
    assert!(!measure.breached);

    // The lines in a tick of one cent are read as before.
    let btc = frame.exposure[0].measure().unwrap();
    assert_eq!(btc.mark.to_string(), "100000.01");
    assert_eq!(btc.value.to_string(), "1500.01");
    match &frame.exposure_gross[0].state {
        GrossState::Measured { value, .. } => assert_eq!(value.to_string(), "3081.47"),
        other => panic!("expected a measured gross, got {other:?}"),
    }

    // A line may state a tick only when it is finer than the file's.
    for (name, scale) in [("cent", json!(2)), ("zero", json!(0)), ("deep", json!(19))] {
        let reason = unreadable(&format!("exposure-tick-{name}"), |body| {
            *body = body_with_ada();
            body["assets"][3]["price_scale"] = scale;
        });
        assert_eq!(reason, "inconsistent exposure line", "{name}");
    }
    for (name, scale) in [("text", json!("6")), ("huge", json!(300))] {
        let reason = unreadable(&format!("exposure-tick-{name}"), |body| {
            *body = body_with_ada();
            body["assets"][3]["price_scale"] = scale;
        });
        assert!(reason.contains("layout"), "{name}: {reason}");
    }

    // An unknown line has no price and so no tick.
    let reason = unreadable("exposure-tick-unknown", |body| {
        body["assets"][2] = json!({
            "status": "unknown",
            "product": "SOL-USD",
            "limit_usd": "500.00",
            "reason": "pauli published no SOL-USD mark",
            "price_scale": 6,
        });
    });
    assert!(reason.contains("layout"), "{reason}");
}

/// The section riskrt adds to the fixture summary when it is asked for
/// the portfolio value: its own output for the fixture evidence.
fn riskrt_value() -> Value {
    json!({
        "status": "measured",
        "valuation": "bid",
        "cash": "1275.75",
        "cash_usd": "1275.75",
        "holdings": [
            {"product": "BTC-USD", "value_usd": "1500.00"},
            {"product": "ETH-USD", "value_usd": "1200.00"},
            {"product": "SOL-USD", "value_usd": "0.00"},
        ],
        "holdings_usd": "2700.00",
        "net_usd": "3975.75",
        "unvalued_wallets": 0,
    })
}

#[test]
fn riskrts_value_is_read_as_riskrt_states_it() {
    let mut body = live_body();
    body["portfolio"] = riskrt_value();
    let frame = read_live("value-measured", &body);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    assert_eq!(frame.exposure_value.len(), 1);
    let row = &frame.exposure_value[0];
    assert_eq!(row.as_of, Some(at(0)));
    match &row.state {
        ValueState::Measured {
            holdings,
            holdings_total,
            cash,
            par_cash,
            par_cash_total,
            net,
            unvalued_wallets,
        } => {
            // The limits file names no cash at par here.
            assert!(par_cash.is_empty());
            assert_eq!(*par_cash_total, None);
            let named: Vec<(&str, String)> = holdings
                .iter()
                .map(|(product, value)| (product.as_str(), value.to_string()))
                .collect();
            assert_eq!(
                named,
                [
                    ("BTC-USD", "1500.00".to_owned()),
                    ("ETH-USD", "1200.00".to_owned()),
                    ("SOL-USD", "0.00".to_owned()),
                ]
            );
            assert_eq!(holdings_total.to_string(), "2700.00");
            assert_eq!(cash.to_string(), "1275.75");
            assert_eq!(net.to_string(), "3975.75");
            assert_eq!(*unvalued_wallets, 0);
        }
        other => panic!("expected a measured value, got {other:?}"),
    }
    // The worth is a second number beside the exposure, not in place of it.
    assert_eq!(frame.exposure.len(), 3);
    assert_eq!(frame.exposure_gross.len(), 1);
    assert_eq!(
        frame.sources[0].detail.as_deref(),
        Some(
            "3 covered products: 3 measured, 0 unknown. Gross measured. Value measured. \
             0 wallets outside"
        )
    );

    // riskrt states no value when it could not measure one, and says why.
    let mut body = live_body();
    body["portfolio"] = json!({"status": "unknown", "reason": "cash is held in EUR, not USD"});
    let frame = read_live("value-unknown", &body);
    assert_eq!(
        frame.exposure_value[0].state,
        ValueState::Unknown("cash is held in EUR, not USD".to_owned())
    );
    assert_eq!(frame.exposure_gross.len(), 1);
}

#[test]
fn a_value_that_does_not_match_its_summary_shows_no_number_at_all() {
    let reason = |name: &str, edit: fn(&mut Value)| {
        unreadable(name, |body| {
            body["portfolio"] = riskrt_value();
            edit(body);
        })
    };
    let mismatch = "portfolio value does not match the product lines";

    // Priced the way the exposure is, not the way a value is.
    assert_eq!(
        reason("value-at-ask", |body| body["portfolio"]["valuation"] =
            json!("ask")),
        mismatch
    );
    // Not one value per covered product, in the summary's order.
    assert_eq!(
        reason("value-missing-product", |body| {
            body["portfolio"]["holdings"].as_array_mut().unwrap().pop();
        }),
        mismatch
    );
    assert_eq!(
        reason("value-out-of-order", |body| {
            body["portfolio"]["holdings"]
                .as_array_mut()
                .unwrap()
                .swap(0, 1);
        }),
        mismatch
    );
    // Not the count of wallets the summary lists outside.
    assert_eq!(
        reason("value-wallet-count", |body| {
            body["portfolio"]["unvalued_wallets"] = json!(2);
        }),
        mismatch
    );
    // Money that is not cents, or an amount that is not a decimal.
    assert_eq!(
        reason("value-not-cents", |body| body["portfolio"]["net_usd"] =
            json!("3975.7")),
        mismatch
    );
    assert_eq!(
        reason("value-bad-cash", |body| body["portfolio"]["cash"] =
            json!("12,75")),
        mismatch
    );
    // A value beside a product riskrt could not measure.
    assert_eq!(
        reason("value-with-unknown-product", |body| {
            body["assets"][2] = json!({
                "status": "unknown",
                "product": "SOL-USD",
                "limit_usd": "500.00",
                "reason": "pauli published no SOL-USD mark",
            });
            body["assets"][0]["concentration_bps"] = Value::Null;
            body["assets"][1]["concentration_bps"] = Value::Null;
            body["gross"] = json!({
                "status": "unknown",
                "limit_usd": "5000.00",
                "reason": "1 of 3 covered products could not be measured",
            });
        }),
        mismatch
    );
    // An unknown value needs a reason, and no field riskrt does not write.
    assert_eq!(
        reason("value-no-reason", |body| {
            body["portfolio"] = json!({"status": "unknown", "reason": ""});
        }),
        mismatch
    );
    assert!(reason("value-extra-field", |body| {
        body["portfolio"]["pnl_usd"] = json!("1.00");
    })
    .contains("unexpected exposure layout"));
}

/// riskrt's value section when its limits file counts USDC as cash and
/// the account holds 350.019 USDC: its own output for that evidence.
fn riskrt_value_with_usdc() -> Value {
    let mut value = riskrt_value();
    value["par_cash"] = json!([
        {"currency": "USDC", "total": "350.019", "value_usd": "350.01"},
    ]);
    value["par_cash_usd"] = json!("350.01");
    value["net_usd"] = json!("4325.76");
    value
}

/// The wallet is still listed outside the limits, as riskrt lists it.
fn usdc_outside() -> Value {
    json!([{"currency": "USDC", "reason": "not modelled by riskrt"}])
}

#[test]
fn cash_at_par_is_read_as_riskrt_states_it() {
    let mut body = live_body();
    body["portfolio"] = riskrt_value_with_usdc();
    body["outside"] = usdc_outside();
    let frame = read_live("par-measured", &body);

    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    match &frame.exposure_value[0].state {
        ValueState::Measured {
            holdings_total,
            cash,
            par_cash,
            par_cash_total,
            net,
            unvalued_wallets,
            ..
        } => {
            let counted: Vec<(&str, String)> = par_cash
                .iter()
                .map(|(currency, value)| (currency.as_str(), value.to_string()))
                .collect();
            assert_eq!(counted, [("USDC", "350.01".to_owned())]);
            assert_eq!(
                par_cash_total.map(|total| total.to_string()),
                Some("350.01".to_owned())
            );
            assert_eq!(holdings_total.to_string(), "2700.00");
            assert_eq!(cash.to_string(), "1275.75");
            assert_eq!(net.to_string(), "4325.76");
            // USDC is outside the limits and counted at par, so it is
            // not among the wallets left out of the worth.
            assert_eq!(*unvalued_wallets, 0);
        }
        other => panic!("expected a measured value, got {other:?}"),
    }
    // It is no exposure: the lines and the wallet outside are as before.
    assert_eq!(frame.exposure.len(), 3);
    assert_eq!(frame.exposure_outside.len(), 1);
    assert_eq!(frame.exposure_outside[0].currency, "USDC");

    // A named wallet that holds nothing is not listed outside at all,
    // and another wallet outside is still counted as left out.
    let mut body = live_body();
    body["portfolio"] = riskrt_value_with_usdc();
    body["portfolio"]["par_cash"][0] =
        json!({"currency": "USDC", "total": "0", "value_usd": "0.00"});
    body["portfolio"]["par_cash_usd"] = json!("0.00");
    body["portfolio"]["net_usd"] = json!("3975.75");
    body["portfolio"]["unvalued_wallets"] = json!(1);
    body["outside"] = json!([{"currency": "DOGE", "reason": "not modelled by riskrt"}]);
    let frame = read_live("par-empty", &body);
    assert!(frame.problems.is_empty(), "{:?}", frame.problems);
    match &frame.exposure_value[0].state {
        ValueState::Measured {
            par_cash,
            unvalued_wallets,
            ..
        } => {
            assert_eq!(par_cash[0].1.to_string(), "0.00");
            assert_eq!(*unvalued_wallets, 1);
        }
        other => panic!("expected a measured value, got {other:?}"),
    }
}

#[test]
fn cash_at_par_that_does_not_match_its_summary_shows_no_number_at_all() {
    let reason = |name: &str, edit: fn(&mut Value)| {
        unreadable(name, |body| {
            body["portfolio"] = riskrt_value_with_usdc();
            body["outside"] = usdc_outside();
            edit(body);
        })
    };
    let mismatch = "portfolio value does not match the product lines";

    // The wallets and their sum come together or not at all.
    assert_eq!(
        reason("par-no-sum", |body| {
            body["portfolio"]
                .as_object_mut()
                .unwrap()
                .remove("par_cash_usd");
        }),
        mismatch
    );
    assert_eq!(
        reason("par-no-wallets", |body| {
            body["portfolio"]
                .as_object_mut()
                .unwrap()
                .remove("par_cash");
        }),
        mismatch
    );
    // A wallet counted at par cannot also be counted as left out.
    assert_eq!(
        reason("par-and-unvalued", |body| {
            body["portfolio"]["unvalued_wallets"] = json!(1);
        }),
        mismatch
    );
    // The dollar itself, a code that is no currency, a wallet named
    // twice, and more wallets than riskrt allows.
    assert_eq!(
        reason("par-usd", |body| {
            body["portfolio"]["par_cash"][0]["currency"] = json!("USD");
            body["portfolio"]["unvalued_wallets"] = json!(1);
        }),
        mismatch
    );
    assert_eq!(
        reason("par-lowercase", |body| {
            body["portfolio"]["par_cash"][0]["currency"] = json!("usdc");
            body["portfolio"]["unvalued_wallets"] = json!(1);
        }),
        mismatch
    );
    assert_eq!(
        reason("par-twice", |body| {
            let again = body["portfolio"]["par_cash"][0].clone();
            body["portfolio"]["par_cash"]
                .as_array_mut()
                .unwrap()
                .push(again);
        }),
        mismatch
    );
    assert_eq!(
        reason("par-too-many", |body| {
            body["portfolio"]["par_cash"] = json!([
                {"currency": "DAI", "total": "0", "value_usd": "0.00"},
                {"currency": "PYUSD", "total": "0", "value_usd": "0.00"},
                {"currency": "USDC", "total": "350.019", "value_usd": "350.01"},
                {"currency": "USDS", "total": "0", "value_usd": "0.00"},
                {"currency": "USDT", "total": "0", "value_usd": "0.00"},
            ]);
        }),
        mismatch
    );
    // Dollars that are not cents, and a total that is not a decimal.
    assert_eq!(
        reason("par-not-cents", |body| {
            body["portfolio"]["par_cash"][0]["value_usd"] = json!("350.019");
        }),
        mismatch
    );
    assert_eq!(
        reason("par-bad-total", |body| {
            body["portfolio"]["par_cash"][0]["total"] = json!("350,019");
        }),
        mismatch
    );
    assert!(reason("par-extra-field", |body| {
        body["portfolio"]["par_cash"][0]["bid"] = json!("1.00");
    })
    .contains("unexpected exposure layout"));
}

#[test]
fn a_file_that_claims_more_than_a_summary_is_refused_whole() {
    for flag in [
        "complete_and_idle",
        "accounting_posted",
        "trading_authorized",
    ] {
        assert_eq!(
            unreadable(&format!("exposure-{flag}"), |body| body[flag] = json!(true)),
            "exposure claims authority the desk does not accept"
        );
    }
    assert_eq!(
        unreadable("exposure-mid", |body| body["valuation"] = json!("mid")),
        "unknown venue, basis, quote currency or valuation"
    );
    assert_eq!(
        unreadable("exposure-basis", |body| body["basis"] = json!("ledger")),
        "unknown venue, basis, quote currency or valuation"
    );
    assert_eq!(
        unreadable("exposure-units", |body| body["units"]["price_scale"] =
            json!(4)),
        "unknown exposure units"
    );
    assert_eq!(
        unreadable("exposure-environment", |body| body["environment"] =
            json!("paper")),
        "unknown exposure environment"
    );
    assert!(
        unreadable("exposure-extra", |body| body["assets"][0]["pnl_usd"] =
            json!("1.00"))
        .contains("unexpected exposure layout")
    );
    assert!(
        unreadable("exposure-number", |body| body["gross"]["marked_usd"] =
            json!(2700))
        .contains("unexpected exposure layout")
    );
}

#[test]
fn inconsistent_lines_show_no_number_at_all() {
    let line = "inconsistent exposure line";
    assert_eq!(
        unreadable("exposure-cents", |body| body["assets"][0]["marked_usd"] =
            json!("1500.012")),
        line
    );
    assert_eq!(
        unreadable("exposure-breach", |body| body["assets"][1]["breached"] =
            json!(false)),
        line
    );
    assert_eq!(
        unreadable("exposure-crossed", |body| body["assets"][0]["bid"] =
            json!("100000.02")),
        line
    );
    assert_eq!(
        unreadable("exposure-available", |body| body["assets"][1]
            ["available"] =
            json!("0.31")),
        line
    );
    assert_eq!(
        unreadable("exposure-clock", |body| body["assets"][0]["as_of_ms"] =
            json!(EVIDENCE_MS - 1)),
        line
    );
    assert_eq!(
        unreadable("exposure-product", |body| body["assets"][0]["product"] =
            json!("BTC-EUR")),
        line
    );
    assert_eq!(
        unreadable("exposure-twice", |body| {
            let first = body["assets"][0].clone();
            body["assets"][1] = first;
        }),
        "repeated exposure product"
    );
    assert_eq!(
        unreadable("exposure-gross-limit", |body| body["gross"]["limit_usd"] =
            json!("0.00")),
        "inconsistent gross line"
    );

    // A total beside an unknown product is not something riskrt writes.
    assert_eq!(
        unreadable("exposure-total-beside-unknown", |body| {
            body["assets"][2] = json!({
                "status": "unknown",
                "product": "SOL-USD",
                "limit_usd": "500.00",
                "reason": "pauli published no SOL-USD mark",
            });
        }),
        "gross line does not match the product lines"
    );

    // Without a new seal an edit is caught by the checksum.
    let edited = seal(SCHEMA, &live_body()).replace("1500.01", "15.01");
    let dir = snapshot("exposure-edited", "live", &[(EXPOSURE, edited.as_str())]);
    let frame = read(&dir, Environment::Live);
    match &frame.sources[0].state {
        SourceState::Unreadable(reason) => assert!(reason.contains("checksum"), "{reason}"),
        other => panic!("expected an unreadable source, got {other:?}"),
    }
    assert!(frame.exposure.is_empty());
}

#[test]
fn a_bad_exposure_file_does_not_hide_good_balances() {
    let mut balances =
        serde_json::from_str::<Value>(&fixture_text(BALANCES)).unwrap()["body"].clone();
    balances["environment"] = json!("live");
    let balances = seal("pauli.desk-observation.v1", &balances);
    let exposure = seal(SCHEMA, &live_body());
    let dir = snapshot(
        "exposure-bad-beside-balances",
        "live",
        &[
            (EXPOSURE, &exposure[..exposure.len() / 2]),
            (BALANCES, balances.as_str()),
        ],
    );
    let frame = read(&dir, Environment::Live);

    assert_eq!(frame.sources.len(), 2);
    assert_eq!(frame.loaded_sources(), 1);
    assert!(frame.exposure.is_empty());
    assert_eq!(frame.balances.len(), 1);
    assert_eq!(frame.positions.len(), 2);
}
