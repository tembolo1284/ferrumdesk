//! What a ledger source reports: where data came from and the recorded rows.

use crate::Amount;
use std::fmt;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

/// Paper and live data are never shown together. A frame has exactly one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Environment {
    Paper,
    Live,
}

impl Environment {
    /// Upper-case label for banners and titles.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Paper => "PAPER",
            Self::Live => "LIVE",
        }
    }

    /// Lower-case word used on the command line and in the snapshot marker.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Live => "live",
        }
    }

    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "paper" => Some(Self::Paper),
            "live" => Some(Self::Live),
            _ => None,
        }
    }
}

impl fmt::Display for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// The kind of artifact a source was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// riskrt's coordinated paper journal, read with riskrt's own
    /// read-only inspection.
    RiskrtPaperJournal,
    /// pauli's view-only account observation of a live venue.
    PauliObservation,
    /// pauli's fictional observation fixture. Never shown as live.
    PauliFixture,
    /// pauli's public top-of-book marks for a live venue.
    PauliMarks,
    /// pauli's fictional marks fixture. Never shown as live.
    PauliMarksFixture,
    /// riskrt's exposure summary for a live venue.
    RiskrtExposure,
    /// riskrt's fictional exposure fixture. Never shown as live.
    RiskrtExposureFixture,
    /// pauli's view-only read of a live venue's own orders and fills.
    PauliHistory,
    /// pauli's fictional history fixture. Never shown as live.
    PauliHistoryFixture,
}

impl Origin {
    pub const fn label(self) -> &'static str {
        match self {
            Self::RiskrtPaperJournal => "riskrt paper journal",
            Self::PauliObservation => "pauli view-only observation",
            Self::PauliFixture => "pauli fixture observation (fictional)",
            Self::PauliMarks => "pauli public marks",
            Self::PauliMarksFixture => "pauli fixture marks (fictional)",
            Self::RiskrtExposure => "riskrt exposure summary",
            Self::RiskrtExposureFixture => "riskrt fixture exposure (fictional)",
            Self::PauliHistory => "pauli venue history",
            Self::PauliHistoryFixture => "pauli fixture history (fictional)",
        }
    }

    /// What a source's age is measured from, as a past participle.
    pub const fn age_word(self) -> &'static str {
        match self {
            Self::RiskrtPaperJournal => "copied",
            Self::PauliObservation
            | Self::PauliFixture
            | Self::PauliMarks
            | Self::PauliMarksFixture
            | Self::RiskrtExposure
            | Self::RiskrtExposureFixture
            | Self::PauliHistory
            | Self::PauliHistoryFixture => "observed",
        }
    }

    /// Whether the source records an account: balances, positions, holds
    /// or orders. Marks are market data and an exposure summary is a
    /// measurement, so neither records an account. A venue history lists
    /// orders and fills for the products it was asked for and carries no
    /// balance, so it does not count as an account either.
    pub const fn is_ledger(self) -> bool {
        match self {
            Self::RiskrtPaperJournal | Self::PauliObservation | Self::PauliFixture => true,
            Self::PauliMarks
            | Self::PauliMarksFixture
            | Self::RiskrtExposure
            | Self::RiskrtExposureFixture
            | Self::PauliHistory
            | Self::PauliHistoryFixture => false,
        }
    }

    /// Whether the source records individual orders and their holds. An
    /// observation carries wallet totals only, so the absence of an order
    /// row from it says nothing about working orders. A venue history
    /// covers only the products it names and records no hold, so it does
    /// not answer for the account as a whole either.
    pub const fn has_order_detail(self) -> bool {
        match self {
            Self::RiskrtPaperJournal => true,
            Self::PauliObservation
            | Self::PauliFixture
            | Self::PauliMarks
            | Self::PauliMarksFixture
            | Self::RiskrtExposure
            | Self::RiskrtExposureFixture
            | Self::PauliHistory
            | Self::PauliHistoryFixture => false,
        }
    }
}

/// The account a source belongs to, exactly as its owner recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scope {
    pub venue: String,
    pub account_id: String,
    pub portfolio_id: String,
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} / {} / {}",
            self.venue, self.account_id, self.portfolio_id
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceState {
    /// Read and validated by its owner's reader. Its rows are in the frame.
    Loaded,
    /// Read correctly but not shown, for example a paper journal in live mode.
    Refused(String),
    /// Could not be read or failed its owner's validation. No rows are shown.
    Unreadable(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    Fresh,
    Stale,
    /// No usable modification time, or one that lies in the future.
    Unknown,
}

/// One artifact found in the snapshot, whether or not it could be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceReport {
    pub origin: Origin,
    pub path: PathBuf,
    pub state: SourceState,
    pub scope: Option<Scope>,
    /// Last journal sequence the owner recorded.
    pub sequence: Option<u64>,
    /// The owner's own clock, exactly as recorded. For a journal this is
    /// its last event time, which paper runs can make synthetic, so it is
    /// never used for age. For an observation it is the end of the venue
    /// read in Unix milliseconds.
    pub journal_clock: Option<u64>,
    /// The moment age is measured from. For a journal, when the snapshot
    /// copy was last written. For an observation, when its owner finished
    /// reading the venue.
    pub modified: Option<SystemTime>,
    /// One line the owner recorded about the source as a whole, such as
    /// how many wallets an observation covered.
    pub detail: Option<String>,
}

impl SourceReport {
    pub fn age(&self, now: SystemTime) -> Option<Duration> {
        now.duration_since(self.modified?).ok()
    }

    pub fn freshness(&self, now: SystemTime, max_age: Duration) -> Freshness {
        match self.age(now) {
            Some(age) if age <= max_age => Freshness::Fresh,
            Some(_) => Freshness::Stale,
            None => Freshness::Unknown,
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.state == SourceState::Loaded
    }
}

/// A condition the owner recorded that needs attention, such as a halt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub source: usize,
    pub text: String,
}

/// Cash in one currency. `available` is the owner's figure, not a
/// subtraction done here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BalanceRow {
    pub source: usize,
    pub currency: String,
    pub total: Amount,
    pub held: Amount,
    pub available: Amount,
}

/// Inventory of one product in base units. No price and no value: marking
/// a position is a risk calculation and belongs to riskrt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionRow {
    pub source: usize,
    pub product: String,
    pub total: Amount,
    pub held: Amount,
    pub available: Amount,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductAmount {
    pub product: String,
    pub amount: Amount,
}

/// Resources reserved for one order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoldRow {
    pub source: usize,
    pub client_order_id: String,
    /// Remaining quantity in lots, as recorded. The read-only view does not
    /// say which product a buy order is for, so this is not converted.
    pub remaining_lots: u64,
    pub held_quote: Amount,
    pub quote_currency: String,
    /// Inventory held for a sell order, when there is any.
    pub held_base: Option<ProductAmount>,
}

/// An order the owner still treats as open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderRow {
    pub source: usize,
    pub client_order_id: String,
    pub remaining_lots: u64,
    /// What "open" means for this source, in plain words.
    pub status: String,
}

/// One recorded execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillRow {
    pub source: usize,
    pub execution_id: String,
    pub client_order_id: String,
    pub product: String,
    pub side: String,
    pub base: Amount,
    pub price: Amount,
    pub gross_quote: Amount,
    pub fee: Amount,
    /// `None` when the owner did not establish the fee currency.
    pub fee_currency: Option<String>,
    /// Execution time exactly as recorded.
    pub executed_at: String,
}

/// An order the venue still lists as open, from pauli's view-only read of
/// the venue's own history. Identifiers are the hashes pauli published,
/// never the venue's own. The read carries no order price, size or time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenueOrderRow {
    pub source: usize,
    pub product: String,
    pub order_hash: String,
    /// Absent when the venue gave no client identifier.
    pub client_order_hash: Option<String>,
    pub side: String,
    /// The venue's status word, as recorded.
    pub status: String,
    pub filled: Amount,
}

/// One execution the venue reported, as pauli recorded it. Nothing is
/// derived here: no base amount for a quote-sized fill, no value and no
/// fee currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenueFillRow {
    pub source: usize,
    pub product: String,
    pub fill_hash: String,
    pub order_hash: String,
    pub side: String,
    pub price: Amount,
    pub size: Amount,
    /// True when `size` is in quote currency, not in base units.
    pub size_in_quote: bool,
    pub commission: Amount,
    /// The venue's trade time exactly as recorded.
    pub trade_time: String,
    /// The same moment, as pauli read it.
    pub traded_at: Option<SystemTime>,
}

impl VenueFillRow {
    pub fn age(&self, now: SystemTime) -> Option<Duration> {
        now.duration_since(self.traded_at?).ok()
    }
}

/// What pauli's history read covers for one product: how many orders and
/// fills the venue returned and how many of them are listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryCoverage {
    pub source: usize,
    pub product: String,
    pub orders_seen: u64,
    pub open_orders: u64,
    pub fills_seen: u64,
    pub fills_listed: u64,
    /// Fills older than this moment are counted, not listed.
    pub fills_from: Option<SystemTime>,
}

/// A product whose history the owner asked for and could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingHistory {
    pub source: usize,
    pub product: String,
    pub reason: String,
}

/// A reference price for one product, as its owner observed it. It is not
/// an execution price, and no value is computed from it here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkRow {
    pub source: usize,
    pub product: String,
    pub bid: Amount,
    pub ask: Amount,
    /// The moment the price is known to be from: the earlier of the
    /// venue's book time and the owner's request time. Each mark ages on
    /// its own, whatever the age of the file it came in.
    pub as_of: Option<SystemTime>,
}

impl MarkRow {
    pub fn age(&self, now: SystemTime) -> Option<Duration> {
        now.duration_since(self.as_of?).ok()
    }

    pub fn freshness(&self, now: SystemTime, max_age: Duration) -> Freshness {
        match self.age(now) {
            Some(age) if age <= max_age => Freshness::Fresh,
            Some(_) => Freshness::Stale,
            None => Freshness::Unknown,
        }
    }
}

/// A product whose price the owner asked for and could not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingMark {
    pub source: usize,
    pub product: String,
    pub reason: String,
}

/// One product riskrt measured against a limit, exactly as riskrt recorded
/// it. The desk computes none of these numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposureRow {
    pub source: usize,
    pub product: String,
    pub limit: Amount,
    pub state: ExposureState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExposureState {
    Measured(Box<ExposureMeasure>),
    /// riskrt could not measure the product. It is not zero.
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposureMeasure {
    pub quantity: Amount,
    /// The price riskrt valued the quantity at.
    pub mark: Amount,
    pub value: Amount,
    /// Value as a share of the limit, in basis points, rounded up.
    pub utilization_bps: u64,
    pub headroom: Amount,
    pub excess: Amount,
    pub breached: bool,
    /// Share of the measured gross. Absent when the gross is unknown.
    pub concentration_bps: Option<u64>,
    /// The oldest evidence the line rests on.
    pub as_of: Option<SystemTime>,
}

impl ExposureRow {
    pub fn measure(&self) -> Option<&ExposureMeasure> {
        match &self.state {
            ExposureState::Measured(measure) => Some(measure),
            ExposureState::Unknown(_) => None,
        }
    }

    pub fn age(&self, now: SystemTime) -> Option<Duration> {
        now.duration_since(self.measure()?.as_of?).ok()
    }

    pub fn freshness(&self, now: SystemTime, max_age: Duration) -> Freshness {
        match self.age(now) {
            Some(age) if age <= max_age => Freshness::Fresh,
            Some(_) => Freshness::Stale,
            None => Freshness::Unknown,
        }
    }
}

/// The covered products together, against the gross limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrossRow {
    pub source: usize,
    pub limit: Amount,
    pub state: GrossState,
    /// The oldest evidence any measured line rests on.
    pub as_of: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrossState {
    Measured {
        value: Amount,
        utilization_bps: u64,
        headroom: Amount,
        excess: Amount,
        breached: bool,
    },
    /// A covered product is unknown, so riskrt states no total.
    Unknown(String),
}

/// What riskrt says the covered holdings and the cash are worth. riskrt
/// states it only when asked, so a summary may carry none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueRow {
    pub source: usize,
    pub state: ValueState,
    /// The oldest evidence the summary rests on.
    pub as_of: Option<SystemTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueState {
    /// Priced at the bid and rounded down to cents by riskrt.
    Measured {
        /// Each covered product, in riskrt's order.
        holdings: Vec<(String, Amount)>,
        holdings_total: Amount,
        cash: Amount,
        /// Wallets the limits file counts as cash at one dollar a unit,
        /// with the dollars riskrt stated for each. No price supports
        /// them. Empty when the limits file names none.
        par_cash: Vec<(String, Amount)>,
        /// Their sum, when there is any.
        par_cash_total: Option<Amount>,
        /// The holdings, the cash and the cash at par.
        net: Amount,
        /// Wallets outside the limits that are not counted at par. No
        /// amount here includes them.
        unvalued_wallets: u64,
    },
    /// A covered product or the cash is unknown, so riskrt states no value.
    Unknown(String),
}

/// A wallet that no number in the exposure summary covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutsideRow {
    pub source: usize,
    pub currency: String,
    pub reason: String,
}

/// A view's contents, or a plain statement that no source provides them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section<T> {
    Rows(Vec<T>),
    Unavailable(String),
}

impl<T> Section<T> {
    pub fn rows(&self) -> &[T] {
        match self {
            Self::Rows(rows) => rows,
            Self::Unavailable(_) => &[],
        }
    }
}

/// Everything the ledger views render from, for one environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerFrame {
    pub environment: Environment,
    pub read_at: SystemTime,
    /// Reasons the snapshot as a whole could not be used or is incomplete.
    pub problems: Vec<String>,
    pub sources: Vec<SourceReport>,
    pub alerts: Vec<Alert>,
    pub balances: Vec<BalanceRow>,
    pub positions: Vec<PositionRow>,
    /// Wallets the venue reports as not ready to trade, with the amounts
    /// it reports for them. Kept apart from `positions`: they are shown
    /// flagged and are part of no other number.
    pub not_ready: Vec<PositionRow>,
    pub holds: Vec<HoldRow>,
    pub orders: Vec<OrderRow>,
    pub fills: Section<FillRow>,
    pub marks: Vec<MarkRow>,
    pub missing_marks: Vec<MissingMark>,
    pub exposure: Vec<ExposureRow>,
    pub exposure_gross: Vec<GrossRow>,
    /// Empty when riskrt was not asked to state a value.
    pub exposure_value: Vec<ValueRow>,
    pub exposure_outside: Vec<OutsideRow>,
    /// Orders the venue still lists as open, from pauli's history read.
    /// Kept apart from `orders`, which riskrt's paper journals record.
    pub venue_orders: Vec<VenueOrderRow>,
    /// Recent fills the venue reported, from pauli's history read.
    pub venue_fills: Vec<VenueFillRow>,
    pub history_coverage: Vec<HistoryCoverage>,
    pub missing_history: Vec<MissingHistory>,
}

impl LedgerFrame {
    pub fn empty(environment: Environment, read_at: SystemTime) -> Self {
        Self {
            environment,
            read_at,
            problems: Vec::new(),
            sources: Vec::new(),
            alerts: Vec::new(),
            balances: Vec::new(),
            positions: Vec::new(),
            not_ready: Vec::new(),
            holds: Vec::new(),
            orders: Vec::new(),
            fills: Section::Unavailable("no source provides fills yet".to_owned()),
            marks: Vec::new(),
            missing_marks: Vec::new(),
            exposure: Vec::new(),
            exposure_gross: Vec::new(),
            exposure_value: Vec::new(),
            exposure_outside: Vec::new(),
            venue_orders: Vec::new(),
            venue_fills: Vec::new(),
            history_coverage: Vec::new(),
            missing_history: Vec::new(),
        }
    }

    pub fn loaded_sources(&self) -> usize {
        self.sources.iter().filter(|s| s.is_loaded()).count()
    }

    /// Loaded sources that record an account. Marks do not count.
    pub fn loaded_ledger_sources(&self) -> usize {
        self.sources
            .iter()
            .filter(|s| s.is_loaded() && s.origin.is_ledger())
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn report(modified: Option<SystemTime>) -> SourceReport {
        SourceReport {
            origin: Origin::RiskrtPaperJournal,
            path: PathBuf::from("riskrt.paper"),
            state: SourceState::Loaded,
            scope: None,
            sequence: Some(1),
            journal_clock: Some(1004),
            modified,
            detail: None,
        }
    }

    #[test]
    fn age_is_measured_from_the_snapshot_copy_not_the_journal_clock() {
        let written = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let now = written + Duration::from_secs(90);
        let r = report(Some(written));
        assert_eq!(r.age(now), Some(Duration::from_secs(90)));
        assert_eq!(r.freshness(now, Duration::from_secs(120)), Freshness::Fresh);
        assert_eq!(r.freshness(now, Duration::from_secs(60)), Freshness::Stale);
    }

    #[test]
    fn missing_or_future_times_are_unknown_never_fresh() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let limit = Duration::from_secs(120);
        assert_eq!(report(None).freshness(now, limit), Freshness::Unknown);
        let future = report(Some(now + Duration::from_secs(5)));
        assert_eq!(future.age(now), None);
        assert_eq!(future.freshness(now, limit), Freshness::Unknown);
    }

    #[test]
    fn environment_words_round_trip() {
        for env in [Environment::Paper, Environment::Live] {
            assert_eq!(Environment::parse(env.word()), Some(env));
        }
        assert_eq!(Environment::parse("PAPER"), None);
        assert_eq!(Environment::parse(""), None);
    }
}
