//! riskrt paper journal, read with riskrt's own read-only inspection.
//!
//! Every number here is copied from riskrt's `PaperStatus`. Nothing is
//! added, subtracted or converted.

use crate::model::{
    Alert, BalanceRow, Environment, HoldRow, LedgerFrame, OrderRow, Origin, PositionRow,
    ProductAmount, Scope, SourceReport, SourceState,
};
use crate::Amount;
use riskrt_crypto::ledger::durable::paper::{inspect_paper, PaperStatus, PAPER_JOURNAL_MAGIC};
use riskrt_crypto::{LedgerEnvironment, USD_SCALE};
use std::path::Path;
use std::time::SystemTime;

pub(crate) const MAGIC: &[u8; 8] = PAPER_JOURNAL_MAGIC;

const QUOTE: &str = "USD";

/// Rows staged for one journal. They reach the frame only when every
/// amount converted, so a journal is shown completely or not at all.
#[derive(Default)]
struct Staged {
    alerts: Vec<Alert>,
    balances: Vec<BalanceRow>,
    positions: Vec<PositionRow>,
    holds: Vec<HoldRow>,
    orders: Vec<OrderRow>,
}

/// Inspect one snapshot copy of a paper journal and add it to the frame.
pub(crate) fn load(path: &Path, modified: Option<SystemTime>, frame: &mut LedgerFrame) {
    let source = frame.sources.len();
    let mut report = SourceReport {
        origin: Origin::RiskrtPaperJournal,
        path: path.to_path_buf(),
        state: SourceState::Loaded,
        scope: None,
        sequence: None,
        journal_clock: None,
        modified,
        detail: None,
    };

    let status = match inspect_paper(path) {
        Ok(status) => status,
        Err(error) => {
            report.state = SourceState::Unreadable(format!("riskrt rejected the journal: {error}"));
            frame.sources.push(report);
            return;
        }
    };

    let scope = &status.ledger.scope;
    report.scope = Some(Scope {
        venue: scope.venue.clone(),
        account_id: scope.account_id.clone(),
        portfolio_id: scope.portfolio_id.clone(),
    });
    report.sequence = Some(status.last_sequence);
    report.journal_clock = Some(status.last_event_at);

    let recorded = match scope.environment {
        LedgerEnvironment::Paper => Environment::Paper,
        LedgerEnvironment::Live => Environment::Live,
    };
    if recorded != frame.environment {
        report.state = SourceState::Refused(format!(
            "journal is {}, the desk is showing {}",
            recorded.word(),
            frame.environment.word()
        ));
        frame.sources.push(report);
        return;
    }

    match stage(source, &status) {
        Some(staged) => {
            frame.alerts.extend(staged.alerts);
            frame.balances.extend(staged.balances);
            frame.positions.extend(staged.positions);
            frame.holds.extend(staged.holds);
            frame.orders.extend(staged.orders);
        }
        None => {
            report.state =
                SourceState::Unreadable("journal uses an unsupported decimal scale".to_owned());
        }
    }
    frame.sources.push(report);
}

fn stage(source: usize, status: &PaperStatus) -> Option<Staged> {
    let view = &status.ledger;
    let mut staged = Staged::default();

    if let Some(reason) = status.halt_reason {
        staged.alerts.push(Alert {
            source,
            text: format!("riskrt halted this ledger: {reason:?}. Reconciliation is required."),
        });
    } else if view.reconciliation_required {
        staged.alerts.push(Alert {
            source,
            text: "riskrt requires reconciliation of this ledger".to_owned(),
        });
    }

    staged.balances.push(BalanceRow {
        source,
        currency: QUOTE.to_owned(),
        total: Amount::new(view.cash_usd_atoms, USD_SCALE)?,
        held: Amount::new(view.held_usd_atoms, USD_SCALE)?,
        available: Amount::new(view.available_usd_atoms, USD_SCALE)?,
    });

    let mut held_base = None;
    for (asset, position) in &view.assets {
        let scale = position.units.quantity_scale;
        let held = Amount::new(position.held_atoms, scale)?;
        if !held.is_zero() {
            held_base = Some(ProductAmount {
                product: asset.product().to_owned(),
                amount: held,
            });
        }
        staged.positions.push(PositionRow {
            source,
            product: asset.product().to_owned(),
            total: Amount::new(position.position_atoms, scale)?,
            held,
            available: Amount::new(position.available_atoms, scale)?,
        });
    }

    if let (Some(order_id), Some(hold)) = (&view.active_order_id, view.active_hold) {
        staged.holds.push(HoldRow {
            source,
            client_order_id: order_id.clone(),
            remaining_lots: hold.remaining_lots,
            held_quote: Amount::new(hold.held_usd_atoms, USD_SCALE)?,
            quote_currency: QUOTE.to_owned(),
            held_base,
        });
        staged.orders.push(OrderRow {
            source,
            client_order_id: order_id.clone(),
            remaining_lots: hold.remaining_lots,
            status: "reserved at riskrt, venue state not shown".to_owned(),
        });
    }

    Some(staged)
}
