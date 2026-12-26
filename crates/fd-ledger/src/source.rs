//! The seam between the UI and wherever recorded ledger state comes from.
//!
//! This is the sibling of `fd_engine::RiskSource`. That trait carries the
//! rates engine's curve, book and f64 risk. This one carries exact ledger
//! rows that another system recorded.

use crate::{Environment, LedgerFrame};
use std::time::SystemTime;

pub trait LedgerSource: Send {
    /// The one environment this source shows. Paper and live never mix.
    fn environment(&self) -> Environment;

    /// Short description for the status line.
    fn label(&self) -> String;

    /// Read everything again, with ages measured against `now`.
    ///
    /// Implementations never write and never fail. A problem is reported
    /// inside the frame so the UI can show it next to the data.
    fn read(&self, now: SystemTime) -> LedgerFrame;
}
