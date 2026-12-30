//! Read-only view of crypto ledger state.
//!
//! This crate displays what riskrt and pauli recorded. It never writes to
//! their files, never computes a position or a risk number of its own, and
//! never uses floating point. Amounts stay exact integers until they are
//! turned into text.
//!
//! Sources are read from a snapshot directory. It holds copies of riskrt
//! journals and the files pauli and riskrt publish for display. The desk
//! must not open files that pauli or riskrt are writing to, because their
//! readers take file locks that can make a writer fail.

#![forbid(unsafe_code)]

mod amount;
mod model;
mod pauli;
mod pauli_history;
mod pauli_marks;
mod riskrt;
mod riskrt_exposure;
mod snapshot;
mod source;

pub use amount::{Amount, MAX_SCALE};
pub use model::{
    Alert, BalanceRow, Environment, ExposureMeasure, ExposureRow, ExposureState, FillRow,
    Freshness, GrossRow, GrossState, HistoryCoverage, HoldRow, LedgerFrame, MarkRow,
    MissingHistory, MissingMark, OrderRow, Origin, OutsideRow, PositionRow, ProductAmount, Scope,
    Section, SourceReport, SourceState, ValueRow, ValueState, VenueFillRow, VenueOrderRow,
};
pub use snapshot::{SnapshotDir, MARKER_FILE, MARKER_PREFIX};
pub use source::LedgerSource;

/// Default age after which a snapshot is shown as stale.
pub const DEFAULT_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(120);
