//! Read-only ledger views.
//!
//! Every number shown here is text made from an exact amount that riskrt or
//! pauli recorded. Nothing in this file does arithmetic on money.
//!
//! Working orders and Fills each have two kinds of rows, kept in separate
//! tables: what riskrt's paper journals record, and what the venue itself
//! lists, from pauli's view-only history read.
//!
//! A cell shows a bounded number of decimals so it always fits. Digits past
//! that are cut, never rounded, the cut is marked, and hovering the cell
//! shows every digit.

use crate::theme::{DOWN, MUTED};
use crate::widgets::num_cell;
use egui::{Color32, RichText};
use egui_extras::{Column, TableBody, TableBuilder, TableRow};
use fd_ledger::{
    Amount, ExposureState, FillRow, Freshness, GrossState, HistoryCoverage, LedgerFrame, MarkRow,
    Section, SourceReport, SourceState, ValueRow, ValueState, VenueFillRow,
};
use std::path::Path;
use std::time::{Duration, SystemTime};

const ROW: f32 = 18.0;

/// Decimals a cash cell shows.
const CASH_PLACES: u32 = 2;
/// Most decimals a quantity cell shows.
const QUANTITY_PLACES: u32 = 8;
/// Marks an amount that has more digits than its cell shows.
const CUT: char = '\u{2026}';
/// Characters of a hash a cell shows.
const HASH_SHOWN: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerTab {
    Balances,
    Positions,
    Marks,
    Risk,
    Holds,
    Orders,
    Fills,
    Sources,
}

impl LedgerTab {
    pub const ALL: [LedgerTab; 8] = [
        LedgerTab::Balances,
        LedgerTab::Positions,
        LedgerTab::Marks,
        LedgerTab::Risk,
        LedgerTab::Holds,
        LedgerTab::Orders,
        LedgerTab::Fills,
        LedgerTab::Sources,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LedgerTab::Balances => "Balances",
            LedgerTab::Positions => "Positions",
            LedgerTab::Marks => "Marks",
            LedgerTab::Risk => "Risk",
            LedgerTab::Holds => "Holds",
            LedgerTab::Orders => "Working orders",
            LedgerTab::Fills => "Fills",
            LedgerTab::Sources => "Sources",
        }
    }
}

/// What every view needs: the frame, and the clock used for data age.
pub struct LedgerView<'a> {
    pub frame: &'a LedgerFrame,
    /// Snapshot root, used to shorten source paths.
    pub root: &'a Path,
    pub now: SystemTime,
    pub max_age: Duration,
}

/// Compact duration, for example `45s`, `3m 10s`, `2h 5m`, `4d 1h`.
pub fn age_text(age: Duration) -> String {
    let secs = age.as_secs();
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m {}s", secs / 60, secs % 60),
        3600..=86_399 => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d {}h", secs / 86_400, secs % 86_400 / 3600),
    }
}

/// Insert thousands separators into the whole part of a decimal string.
/// Digits are only regrouped, never changed.
pub fn grouped(decimal: &str) -> String {
    let (whole, fraction) = match decimal.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (decimal, None),
    };
    let mut out = String::with_capacity(decimal.len() + whole.len() / 3);
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if let Some(fraction) = fraction {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

/// Text cell on one line. Text that does not fit is cut with an ellipsis and
/// shown in full on hover, so rows never wrap into each other.
fn cell_colored(row: &mut TableRow, text: impl Into<String>, color: Option<Color32>) {
    row.col(|ui| {
        let mut rich = RichText::new(text.into()).monospace();
        if let Some(color) = color {
            rich = rich.color(color);
        }
        ui.add(egui::Label::new(rich).truncate());
    });
}

fn cell(row: &mut TableRow, text: impl Into<String>) {
    cell_colored(row, text, None);
}

/// An exact amount prepared for a cell of fixed width.
struct Shown {
    /// The amount with a fixed number of decimals. Further digits are cut,
    /// never rounded, and then the text ends with [`CUT`].
    text: String,
    /// Every digit, for the hover text.
    exact: String,
    cut: bool,
}

fn shown(amount: Amount, places: u32) -> Shown {
    // At least `places` decimals, and every further nonzero digit.
    let exact = amount.to_decimal(places);
    let (whole, fraction) = exact.split_once('.').unwrap_or((exact.as_str(), ""));
    let kept = &fraction[..fraction.len().min(places as usize)];
    let cut = fraction.len() > kept.len();

    let mut text = grouped(whole);
    if !kept.is_empty() {
        text.push('.');
        text.push_str(kept);
    }
    if cut {
        text.push(CUT);
    }
    Shown {
        text,
        exact: grouped(&exact),
        cut,
    }
}

/// Cash: two decimals.
fn cash(amount: Amount) -> Shown {
    shown(amount, CASH_PLACES)
}

/// Inventory: eight decimals, so quantities line up down a column.
fn quantity(amount: Amount) -> Shown {
    shown(amount, QUANTITY_PLACES)
}

/// A price: at least two decimals and at most eight.
fn price(amount: Amount) -> Shown {
    shown(amount, amount.scale().clamp(CASH_PLACES, QUANTITY_PLACES))
}

/// Right-aligned amount with optional text before and after it. An amount
/// that was cut shows every digit on hover. One that was not gets a blank
/// in place of the mark, so decimal points line up down a column.
fn amount_cell(
    row: &mut TableRow,
    before: &str,
    amount: &Shown,
    after: &str,
    color: Option<Color32>,
) {
    let pad = if amount.cut || !after.is_empty() {
        ""
    } else {
        " "
    };
    row.col(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut rich =
                RichText::new(format!("{before}{}{after}{pad}", amount.text)).monospace();
            if let Some(color) = color {
                rich = rich.color(color);
            }
            let response = ui.label(rich);
            if amount.cut {
                response.on_hover_text(format!("{before}{}{after}", amount.exact));
            }
        });
    });
}

/// Basis points as a percentage with two decimals. The digits riskrt
/// recorded are only regrouped: 7501 is 75.01%.
fn percent(bps: u64) -> String {
    format!("{}.{:02}%", grouped(&(bps / 100).to_string()), bps % 100)
}

/// Right-aligned text in a numeric column.
fn text_right(row: &mut TableRow, text: impl Into<String>, color: Option<Color32>) {
    row.col(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut rich = RichText::new(format!("{} ", text.into())).monospace();
            if let Some(color) = color {
                rich = rich.color(color);
            }
            ui.label(rich);
        });
    });
}

/// A hash pauli published, shortened to its first twelve characters.
/// Hovering the cell shows all of it.
fn hash_cell(row: &mut TableRow, hash: &str) {
    let short = hash.get(..HASH_SHOWN).unwrap_or(hash);
    row.col(|ui| {
        ui.add(egui::Label::new(RichText::new(short).monospace().color(MUTED)).truncate())
            .on_hover_text(hash);
    });
}

/// Explains the mark, on a view where at least one amount was cut.
fn cut_note(ui: &mut egui::Ui, any_cut: bool) {
    if any_cut {
        ui.colored_label(
            MUTED,
            format!(
                "{CUT} marks an amount with more digits than shown. \
                 Nothing is rounded. Hover the amount for every digit."
            ),
        );
    }
}

impl LedgerView<'_> {
    fn source(&self, index: usize) -> Option<&SourceReport> {
        self.frame.sources.get(index)
    }

    fn account(&self, index: usize) -> String {
        self.source(index)
            .and_then(|source| source.scope.as_ref())
            .map_or_else(|| "-".to_owned(), ToString::to_string)
    }

    fn source_label(&self, index: usize) -> String {
        match self.source(index) {
            Some(source) => {
                let shown = source.path.strip_prefix(self.root).unwrap_or(&source.path);
                format!("#{index} {} {}", source.origin.label(), shown.display())
            }
            None => format!("#{index} unknown source"),
        }
    }

    /// Data age and whether it is stale. A journal's age runs from when its
    /// snapshot copy was written, an observation's from when pauli finished
    /// reading the venue.
    fn copied(&self, index: usize) -> (String, Color32) {
        let Some(source) = self.source(index) else {
            return ("unknown".to_owned(), DOWN);
        };
        match (
            source.age(self.now),
            source.freshness(self.now, self.max_age),
        ) {
            (Some(age), Freshness::Fresh) => (age_text(age), MUTED),
            (Some(age), _) => (format!("{} STALE", age_text(age)), DOWN),
            (None, _) => ("unknown".to_owned(), DOWN),
        }
    }

    /// A mark's own age, and whether it is stale. Every mark carries its
    /// own clock, so one stale price never hides behind a fresh file.
    fn mark_age(&self, mark: &MarkRow) -> (String, Color32) {
        match (mark.age(self.now), mark.freshness(self.now, self.max_age)) {
            (Some(age), Freshness::Fresh) => (age_text(age), MUTED),
            (Some(age), _) => (format!("{} STALE", age_text(age)), DOWN),
            (None, _) => ("unknown".to_owned(), DOWN),
        }
    }

    /// The age of the oldest evidence under an exposure line, and whether
    /// it is stale.
    fn evidence_age(&self, as_of: Option<SystemTime>) -> (String, Color32) {
        match as_of.and_then(|as_of| self.now.duration_since(as_of).ok()) {
            Some(age) if age <= self.max_age => (age_text(age), MUTED),
            Some(age) => (format!("{} STALE", age_text(age)), DOWN),
            None => ("unknown".to_owned(), DOWN),
        }
    }

    /// The two trailing cells every data row carries: source and data age.
    fn provenance(&self, row: &mut TableRow, index: usize) {
        cell_colored(row, self.source_label(index), Some(MUTED));
        let (text, color) = self.copied(index);
        cell_colored(row, text, Some(color));
    }

    /// Names every loaded source that carries wallet totals only, because
    /// the absence of an order row from it says nothing about orders.
    /// Returns true when no loaded source records orders at all.
    fn order_coverage(&self, ui: &mut egui::Ui, what: &str) -> bool {
        let mut totals_only = 0;
        for (index, source) in self.frame.sources.iter().enumerate() {
            let origin = source.origin;
            if source.is_loaded() && origin.is_ledger() && !origin.has_order_detail() {
                totals_only += 1;
                ui.colored_label(
                    DOWN,
                    format!(
                        "{what} are not available from {}. It carries wallet totals only. \
                         Wallet-level held amounts are on Balances and Positions.",
                        self.source_label(index)
                    ),
                );
            }
        }
        totals_only > 0 && totals_only == self.frame.loaded_ledger_sources()
    }

    /// True when pauli's order and fill history is in the snapshot, even
    /// if it names only products pauli could not read.
    fn has_history(&self) -> bool {
        !self.frame.history_coverage.is_empty() || !self.frame.missing_history.is_empty()
    }

    /// One line for each history source naming the products it covers, with
    /// `counts` saying what was found for a product. Then every product
    /// pauli was asked for and could not read. Nothing outside these
    /// products is covered, and the line says so.
    fn history_coverage(
        &self,
        ui: &mut egui::Ui,
        what: &str,
        counts: impl Fn(&HistoryCoverage) -> String,
    ) {
        let frame = self.frame;
        for index in 0..frame.sources.len() {
            let products: Vec<String> = frame
                .history_coverage
                .iter()
                .filter(|row| row.source == index)
                .map(|row| format!("{} ({})", row.product, counts(row)))
                .collect();
            if !products.is_empty() {
                ui.colored_label(
                    MUTED,
                    format!(
                        "{} covers {}. {what} in other products are not covered.",
                        self.source_label(index),
                        products.join(", ")
                    ),
                );
            }
        }
        for missing in &frame.missing_history {
            ui.colored_label(
                DOWN,
                format!(
                    "No history for {}: {}. Asked for by {}.",
                    missing.product,
                    missing.reason,
                    self.source_label(missing.source)
                ),
            );
        }
    }

    /// How far back a history source lists fills, counted from its read.
    fn fill_window(&self, row: &HistoryCoverage) -> Option<Duration> {
        let read = self.source(row.source)?.modified?;
        read.duration_since(row.fills_from?).ok()
    }

    /// Said plainly when a view has nothing to show, and why.
    fn nothing(&self, ui: &mut egui::Ui, what: &str) {
        if self.frame.loaded_ledger_sources() == 0 {
            ui.colored_label(
                DOWN,
                format!("No data. No source is loaded, so {what} are unknown. See Sources."),
            );
        } else {
            ui.colored_label(MUTED, format!("No {what} recorded by the loaded sources."));
        }
    }
}

fn table(ui: &mut egui::Ui, columns: &[(&str, f32)], rows: impl FnOnce(TableBody<'_>)) {
    // Each table remembers its own column widths, under its column titles.
    // Without this every tab shares one set, and a tab opened later takes
    // the widths of the one opened first.
    let titles: Vec<&str> = columns.iter().map(|(title, _)| *title).collect();
    let mut builder = TableBuilder::new(ui)
        .id_salt(titles)
        .striped(true)
        .resizable(true);
    for (index, (_, width)) in columns.iter().enumerate() {
        builder = builder.column(if index + 1 == columns.len() {
            Column::remainder()
        } else {
            Column::initial(*width)
        });
    }
    builder
        .header(20.0, |mut header| {
            for (title, _) in columns {
                header.col(|ui| {
                    ui.strong(*title);
                });
            }
        })
        .body(rows);
}

pub fn balances(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    if view.frame.balances.is_empty() {
        return view.nothing(ui, "balances");
    }
    cut_note(
        ui,
        view.frame.balances.iter().any(|line| {
            [line.total, line.held, line.available]
                .iter()
                .any(|amount| cash(*amount).cut)
        }),
    );
    let columns = [
        ("Account", 390.0),
        ("Ccy", 45.0),
        ("Total", 120.0),
        ("Held", 120.0),
        ("Available", 120.0),
        ("Source", 410.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &view.frame.balances {
            body.row(ROW, |mut row| {
                cell(&mut row, view.account(line.source));
                cell(&mut row, line.currency.as_str());
                amount_cell(&mut row, "", &cash(line.total), "", None);
                amount_cell(&mut row, "", &cash(line.held), "", Some(MUTED));
                amount_cell(&mut row, "", &cash(line.available), "", None);
                view.provenance(&mut row, line.source);
            });
        }
    });
}

pub fn positions(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let frame = view.frame;
    if frame.positions.is_empty() && frame.not_ready.is_empty() {
        return view.nothing(ui, "positions");
    }
    ui.colored_label(
        MUTED,
        "Quantities in base units. No prices or values are shown here.",
    );
    if !frame.not_ready.is_empty() {
        let named: Vec<&str> = frame
            .not_ready
            .iter()
            .map(|line| line.product.as_str())
            .collect();
        ui.colored_label(
            DOWN,
            format!(
                "Not ready to trade at the venue: {}. The amounts are the venue's own, \
                 shown in red, and are part of no risk number.",
                named.join(", ")
            ),
        );
    }
    cut_note(
        ui,
        frame.positions.iter().chain(&frame.not_ready).any(|line| {
            [line.total, line.held, line.available]
                .iter()
                .any(|amount| quantity(*amount).cut)
        }),
    );
    let columns = [
        ("Account", 290.0),
        ("Product", 90.0),
        ("Total", 150.0),
        ("Held", 150.0),
        ("Available", 150.0),
        ("Source", 385.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &frame.positions {
            body.row(ROW, |mut row| {
                cell(&mut row, view.account(line.source));
                cell(&mut row, line.product.as_str());
                amount_cell(&mut row, "", &quantity(line.total), "", None);
                amount_cell(&mut row, "", &quantity(line.held), "", Some(MUTED));
                amount_cell(&mut row, "", &quantity(line.available), "", None);
                view.provenance(&mut row, line.source);
            });
        }
        for line in &frame.not_ready {
            body.row(ROW, |mut row| {
                cell(&mut row, view.account(line.source));
                cell_colored(&mut row, line.product.as_str(), Some(DOWN));
                amount_cell(&mut row, "", &quantity(line.total), "", Some(DOWN));
                amount_cell(&mut row, "", &quantity(line.held), "", Some(DOWN));
                amount_cell(&mut row, "", &quantity(line.available), "", Some(DOWN));
                view.provenance(&mut row, line.source);
            });
        }
    });
}

pub fn marks(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let frame = view.frame;
    if frame.marks.is_empty() && frame.missing_marks.is_empty() {
        ui.colored_label(
            DOWN,
            "No marks in this snapshot. pauli publishes them when its observation \
             is started with --marks.",
        );
        return;
    }
    ui.colored_label(
        MUTED,
        "Public top of book. Reference prices, not execution prices. \
         No value is computed from them here.",
    );
    for missing in &frame.missing_marks {
        ui.colored_label(
            DOWN,
            format!(
                "No price for {}: {}. Asked for by {}.",
                missing.product,
                missing.reason,
                view.source_label(missing.source)
            ),
        );
    }
    if frame.marks.is_empty() {
        return;
    }
    cut_note(
        ui,
        frame
            .marks
            .iter()
            .any(|line| price(line.bid).cut || price(line.ask).cut),
    );
    let columns = [
        ("Product", 110.0),
        ("Bid", 150.0),
        ("Ask", 150.0),
        ("Source", 410.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &frame.marks {
            body.row(ROW, |mut row| {
                cell(&mut row, line.product.as_str());
                amount_cell(&mut row, "", &price(line.bid), "", None);
                amount_cell(&mut row, "", &price(line.ask), "", None);
                cell_colored(&mut row, view.source_label(line.source), Some(MUTED));
                let (text, color) = view.mark_age(line);
                cell_colored(&mut row, text, Some(color));
            });
        }
    });
}

/// What riskrt says the covered holdings and the cash are worth, in
/// words. Every amount is riskrt's own and none is added up here.
fn worth(ui: &mut egui::Ui, view: &LedgerView<'_>, line: &ValueRow) {
    match &line.state {
        ValueState::Unknown(reason) => {
            ui.colored_label(DOWN, format!("No worth is stated: {reason}."));
        }
        ValueState::Measured {
            holdings,
            holdings_total,
            cash: cash_usd,
            par_cash,
            par_cash_total,
            net,
            unvalued_wallets,
        } => {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("Worth at the bid: {} USD", cash(*net).text)).strong(),
                );
                let (age, color) = view.evidence_age(line.as_of);
                ui.colored_label(color, format!("{}, {age}", view.source_label(line.source)));
            });
            let named: Vec<String> = holdings
                .iter()
                .map(|(product, value)| format!("{product} {}", cash(*value).text))
                .collect();
            let left_out = match unvalued_wallets {
                0 => String::new(),
                1 => " 1 wallet outside is in no amount.".to_owned(),
                count => format!(" {count} wallets outside are in no amount."),
            };
            // What the limits file counts as cash is said to be that: the
            // file's own price of one dollar, which no mark supports.
            let at_par = match par_cash_total {
                Some(total) => {
                    let wallets: Vec<String> = par_cash
                        .iter()
                        .map(|(currency, value)| format!("{currency} {}", cash(*value).text))
                        .collect();
                    format!(
                        ", cash at par {} USD ({}, counted at one dollar each by the limits \
                         file, with no price behind it)",
                        cash(*total).text,
                        wallets.join(", ")
                    )
                }
                None => String::new(),
            };
            ui.colored_label(
                MUTED,
                format!(
                    "Holdings {} USD ({}), cash {} USD{at_par}. riskrt prices the worth at \
                     the bid and rounds down, so it is below the exposure.{left_out}",
                    cash(*holdings_total).text,
                    named.join(", "),
                    cash(*cash_usd).text
                ),
            );
        }
    }
}

/// riskrt's exposure summary. Every number is riskrt's own. The desk only
/// lays it out, and says in words what a line means.
pub fn risk(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let frame = view.frame;
    if frame.exposure.is_empty() && frame.exposure_gross.is_empty() {
        ui.colored_label(
            DOWN,
            "No exposure summary in this snapshot. riskrt publishes it with its \
             desk_exposure tool.",
        );
        return;
    }
    ui.colored_label(
        MUTED,
        "Measured by riskrt from pauli's balances and marks, valued at the ask. \
         Diagnostic: not a complete or reconciled portfolio. The desk computes none of it.",
    );
    for line in &frame.exposure {
        match &line.state {
            ExposureState::Unknown(reason) => {
                ui.colored_label(
                    DOWN,
                    format!("{} is UNKNOWN, not zero: {reason}.", line.product),
                );
            }
            ExposureState::Measured(measure) if measure.breached => {
                ui.colored_label(
                    DOWN,
                    format!(
                        "LIMIT BREACHED: {} is {} USD over its limit of {} USD.",
                        line.product,
                        cash(measure.excess).text,
                        cash(line.limit).text
                    ),
                );
            }
            ExposureState::Measured(_) => {}
        }
    }
    for line in &frame.exposure_gross {
        match &line.state {
            GrossState::Unknown(reason) => {
                ui.colored_label(DOWN, format!("No total is stated: {reason}."));
            }
            GrossState::Measured {
                excess,
                breached: true,
                ..
            } => {
                ui.colored_label(
                    DOWN,
                    format!(
                        "LIMIT BREACHED: the gross is {} USD over its limit of {} USD.",
                        cash(*excess).text,
                        cash(line.limit).text
                    ),
                );
            }
            GrossState::Measured { .. } => {}
        }
    }
    for line in &frame.exposure_value {
        worth(ui, view, line);
    }
    if !frame.exposure_outside.is_empty() {
        let named: Vec<String> = frame
            .exposure_outside
            .iter()
            .map(|row| format!("{} ({})", row.currency, row.reason))
            .collect();
        ui.colored_label(
            MUTED,
            format!("Not part of any number below: {}.", named.join(", ")),
        );
    }
    cut_note(
        ui,
        frame
            .exposure
            .iter()
            .filter_map(|line| line.measure())
            .any(|measure| quantity(measure.quantity).cut || price(measure.mark).cut),
    );
    let columns = [
        ("Product", 90.0),
        ("Quantity", 150.0),
        ("Mark", 125.0),
        ("Value USD", 125.0),
        ("Limit USD", 125.0),
        ("Used", 90.0),
        ("Share", 90.0),
        ("Source", 370.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &frame.exposure {
            body.row(ROW, |mut row| {
                cell(&mut row, line.product.as_str());
                match line.measure() {
                    Some(measure) => {
                        let alarm = measure.breached.then_some(DOWN);
                        amount_cell(&mut row, "", &quantity(measure.quantity), "", None);
                        amount_cell(&mut row, "", &price(measure.mark), "", Some(MUTED));
                        amount_cell(&mut row, "", &cash(measure.value), "", alarm);
                        amount_cell(&mut row, "", &cash(line.limit), "", Some(MUTED));
                        text_right(&mut row, percent(measure.utilization_bps), alarm);
                        let share = measure
                            .concentration_bps
                            .map_or_else(|| "-".to_owned(), percent);
                        text_right(&mut row, share, None);
                        cell_colored(&mut row, view.source_label(line.source), Some(MUTED));
                        let (text, color) = view.evidence_age(measure.as_of);
                        cell_colored(&mut row, text, Some(color));
                    }
                    None => {
                        text_right(&mut row, "unknown", Some(DOWN));
                        text_right(&mut row, "unknown", Some(DOWN));
                        text_right(&mut row, "unknown", Some(DOWN));
                        amount_cell(&mut row, "", &cash(line.limit), "", Some(MUTED));
                        text_right(&mut row, "-", None);
                        text_right(&mut row, "-", None);
                        cell_colored(&mut row, view.source_label(line.source), Some(MUTED));
                        cell_colored(&mut row, "-", Some(MUTED));
                    }
                }
            });
        }
        for line in &frame.exposure_gross {
            body.row(ROW, |mut row| {
                cell(&mut row, "Gross");
                text_right(&mut row, "", None);
                text_right(&mut row, "", None);
                match &line.state {
                    GrossState::Measured {
                        value,
                        utilization_bps,
                        breached,
                        ..
                    } => {
                        let alarm = breached.then_some(DOWN);
                        amount_cell(&mut row, "", &cash(*value), "", alarm);
                        amount_cell(&mut row, "", &cash(line.limit), "", Some(MUTED));
                        text_right(&mut row, percent(*utilization_bps), alarm);
                    }
                    GrossState::Unknown(_) => {
                        text_right(&mut row, "unknown", Some(DOWN));
                        amount_cell(&mut row, "", &cash(line.limit), "", Some(MUTED));
                        text_right(&mut row, "-", None);
                    }
                }
                text_right(&mut row, "", None);
                cell_colored(&mut row, view.source_label(line.source), Some(MUTED));
                let (text, color) = view.evidence_age(line.as_of);
                cell_colored(&mut row, text, Some(color));
            });
        }
    });
}

pub fn holds(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let unknown = view.order_coverage(ui, "Per-order holds");
    if view.frame.holds.is_empty() {
        if !unknown {
            view.nothing(ui, "holds or reservations");
        }
        return;
    }
    cut_note(
        ui,
        view.frame.holds.iter().any(|line| {
            cash(line.held_quote).cut
                || line
                    .held_base
                    .as_ref()
                    .is_some_and(|held| quantity(held.amount).cut)
        }),
    );
    let columns = [
        ("Account", 270.0),
        ("Order", 140.0),
        ("Remaining lots", 110.0),
        ("Held cash", 120.0),
        ("Held inventory", 150.0),
        ("Source", 410.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &view.frame.holds {
            body.row(ROW, |mut row| {
                cell(&mut row, view.account(line.source));
                cell(&mut row, line.client_order_id.as_str());
                num_cell(
                    &mut row,
                    grouped(&line.remaining_lots.to_string()),
                    None,
                    None,
                );
                let currency = format!("{} ", line.quote_currency);
                amount_cell(&mut row, &currency, &cash(line.held_quote), "", None);
                match &line.held_base {
                    Some(held) => {
                        let product = format!("{} ", held.product);
                        amount_cell(&mut row, &product, &quantity(held.amount), "", None);
                    }
                    None => cell(&mut row, ""),
                }
                view.provenance(&mut row, line.source);
            });
        }
    });
}

pub fn orders(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    if view.has_history() {
        if !view.frame.orders.is_empty() {
            journal_orders(ui, view);
            ui.add_space(8.0);
        }
        return venue_orders(ui, view);
    }
    let unknown = view.order_coverage(ui, "Working orders");
    if view.frame.orders.is_empty() {
        if !unknown {
            view.nothing(ui, "working orders");
        }
        return;
    }
    journal_orders(ui, view);
}

/// Working orders as riskrt's paper journals record them.
fn journal_orders(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let columns = [
        ("Account", 270.0),
        ("Order", 140.0),
        ("Remaining lots", 110.0),
        ("Status", 300.0),
        ("Source", 410.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &view.frame.orders {
            body.row(ROW, |mut row| {
                cell(&mut row, view.account(line.source));
                cell(&mut row, line.client_order_id.as_str());
                num_cell(
                    &mut row,
                    grouped(&line.remaining_lots.to_string()),
                    None,
                    None,
                );
                cell(&mut row, line.status.as_str());
                view.provenance(&mut row, line.source);
            });
        }
    });
}

/// The orders the venue itself lists as open, from pauli's view-only
/// history read. pauli records the product, side, status and filled size
/// of an order, and no price, size or time.
fn venue_orders(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let frame = view.frame;
    ui.colored_label(
        MUTED,
        "Open orders at the venue, as pauli read them with a view-only key. \
         pauli records no price, size or time for an order yet.",
    );
    view.history_coverage(ui, "Orders", |row| {
        format!("{} open of {} orders", row.open_orders, row.orders_seen)
    });
    if frame.venue_orders.is_empty() {
        if !frame.history_coverage.is_empty() {
            ui.colored_label(
                MUTED,
                "No open orders at the venue in the products covered.",
            );
        }
        return;
    }
    cut_note(
        ui,
        frame
            .venue_orders
            .iter()
            .any(|line| quantity(line.filled).cut),
    );
    let columns = [
        ("Product", 110.0),
        ("Side", 60.0),
        ("Status", 150.0),
        ("Filled", 150.0),
        ("Order", 130.0),
        ("Client order", 130.0),
        ("Source", 410.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &frame.venue_orders {
            body.row(ROW, |mut row| {
                cell(&mut row, line.product.as_str());
                cell(&mut row, line.side.as_str());
                cell(&mut row, line.status.as_str());
                amount_cell(&mut row, "", &quantity(line.filled), "", None);
                hash_cell(&mut row, &line.order_hash);
                match &line.client_order_hash {
                    Some(hash) => hash_cell(&mut row, hash),
                    None => cell_colored(&mut row, "-", Some(MUTED)),
                }
                view.provenance(&mut row, line.source);
            });
        }
    });
}

pub fn fills(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    if view.has_history() {
        let lines = view.frame.fills.rows();
        if !lines.is_empty() {
            journal_fills(ui, view, lines);
            ui.add_space(8.0);
        }
        return venue_fills(ui, view);
    }
    match &view.frame.fills {
        Section::Unavailable(why) => {
            ui.colored_label(DOWN, format!("Fills are not available: {why}."));
        }
        Section::Rows(lines) if lines.is_empty() => view.nothing(ui, "fills"),
        Section::Rows(lines) => journal_fills(ui, view, lines),
    }
}

/// Fills as a journal records them.
fn journal_fills(ui: &mut egui::Ui, view: &LedgerView<'_>, lines: &[FillRow]) {
    cut_note(
        ui,
        lines.iter().any(|line| {
            quantity(line.base).cut
                || [line.price, line.gross_quote, line.fee]
                    .iter()
                    .any(|amount| cash(*amount).cut)
        }),
    );
    let columns = [
        ("Executed", 170.0),
        ("Product", 75.0),
        ("Side", 45.0),
        ("Quantity", 120.0),
        ("Price", 110.0),
        ("Gross", 110.0),
        ("Fee", 150.0),
        ("Order", 150.0),
        ("Source", 300.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in lines {
            body.row(ROW, |mut row| {
                cell(&mut row, line.executed_at.as_str());
                cell(&mut row, line.product.as_str());
                cell(&mut row, line.side.as_str());
                amount_cell(&mut row, "", &quantity(line.base), "", None);
                amount_cell(&mut row, "", &cash(line.price), "", None);
                amount_cell(&mut row, "", &cash(line.gross_quote), "", None);
                let currency = line.fee_currency.as_deref().unwrap_or("currency unknown");
                let currency = format!(" {currency}");
                amount_cell(&mut row, "", &cash(line.fee), &currency, Some(MUTED));
                cell(&mut row, line.client_order_id.as_str());
                view.provenance(&mut row, line.source);
            });
        }
    });
}

/// The two halves of a product such as BTC-USD: what a base size and what
/// a quote size is counted in. A product written any other way gets the
/// plain words.
fn size_unit(product: &str, in_quote: bool) -> &str {
    match (product.split_once('-'), in_quote) {
        (Some((base, quote)), false) if !base.is_empty() && !quote.contains('-') => base,
        (Some((base, quote)), true) if !base.is_empty() && !quote.contains('-') => quote,
        (_, false) => "base",
        (_, true) => "quote",
    }
}

/// A fill's size as the venue gave it: in base units to eight decimals, or
/// in quote currency when the venue sized the fill that way. The desk
/// converts neither into the other.
fn fill_size(line: &VenueFillRow) -> Shown {
    if line.size_in_quote {
        price(line.size)
    } else {
        quantity(line.size)
    }
}

/// Recent fills the venue reported, from pauli's view-only history read,
/// newest first. Every amount is the venue's own. The desk derives nothing
/// from a fill: no value, no position and no P&L.
fn venue_fills(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let frame = view.frame;
    ui.colored_label(
        MUTED,
        "Fills the venue reported, as pauli read them with a view-only key. \
         No value, position or P&L is computed from them here.",
    );
    view.history_coverage(ui, "Fills", |row| {
        format!("{} of {} fills listed", row.fills_listed, row.fills_seen)
    });
    if frame.history_coverage.is_empty() {
        return;
    }
    let window = frame
        .history_coverage
        .iter()
        .find_map(|row| view.fill_window(row))
        .map_or_else(
            || "recent fills only".to_owned(),
            |window| format!("the fills of the {} before its read", age_text(window)),
        );
    ui.colored_label(
        MUTED,
        format!(
            "pauli lists {window}, up to its limit for one product. \
             The others are counted, not listed."
        ),
    );
    if frame.venue_fills.is_empty() {
        ui.colored_label(MUTED, "No fills listed in the products covered.");
        return;
    }
    ui.colored_label(
        MUTED,
        "Ago is the time since the trade. Age is the time since pauli read the venue.",
    );
    cut_note(
        ui,
        frame
            .venue_fills
            .iter()
            .any(|line| fill_size(line).cut || price(line.price).cut || price(line.commission).cut),
    );
    let mut lines: Vec<&VenueFillRow> = frame.venue_fills.iter().collect();
    lines.sort_by_key(|line| std::cmp::Reverse(line.traded_at));
    let columns = [
        ("Traded", 228.0),
        ("Ago", 65.0),
        ("Product", 75.0),
        ("Side", 45.0),
        ("Size", 150.0),
        ("Price", 100.0),
        ("Commission", 100.0),
        ("Order", 105.0),
        ("Source", 300.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in lines {
            body.row(ROW, |mut row| {
                cell(&mut row, line.trade_time.as_str());
                let ago = line
                    .age(view.now)
                    .map_or_else(|| "unknown".to_owned(), age_text);
                cell_colored(&mut row, ago, Some(MUTED));
                cell(&mut row, line.product.as_str());
                cell(&mut row, line.side.as_str());
                let unit = format!("{} ", size_unit(&line.product, line.size_in_quote));
                amount_cell(&mut row, &unit, &fill_size(line), "", None);
                amount_cell(&mut row, "", &price(line.price), "", None);
                amount_cell(&mut row, "", &price(line.commission), "", Some(MUTED));
                hash_cell(&mut row, &line.order_hash);
                view.provenance(&mut row, line.source);
            });
        }
    });
}

pub fn sources(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    if view.frame.sources.is_empty() {
        ui.colored_label(DOWN, "No sources were found in this snapshot.");
        return;
    }
    let columns = [
        ("Source", 410.0),
        ("State", 220.0),
        ("Account", 390.0),
        ("Sequence", 80.0),
        ("Owner clock", 110.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for (index, source) in view.frame.sources.iter().enumerate() {
            body.row(ROW, |mut row| {
                cell(&mut row, view.source_label(index));
                match &source.state {
                    SourceState::Loaded => cell(&mut row, "loaded"),
                    SourceState::Refused(why) => {
                        cell_colored(&mut row, format!("REFUSED: {why}"), Some(DOWN))
                    }
                    SourceState::Unreadable(why) => {
                        cell_colored(&mut row, format!("UNREADABLE: {why}"), Some(DOWN))
                    }
                }
                cell(&mut row, view.account(index));
                let number = |value: Option<u64>| value.map_or("-".to_owned(), |v| v.to_string());
                num_cell(&mut row, number(source.sequence), None, None);
                num_cell(&mut row, number(source.journal_clock), None, Some(MUTED));
                let (text, color) = view.copied(index);
                cell_colored(&mut row, text, Some(color));
            });
        }
    });
    ui.add_space(6.0);
    for (index, source) in view.frame.sources.iter().enumerate() {
        if let Some(detail) = &source.detail {
            ui.label(format!("#{index} {detail}"));
        }
    }
    ui.colored_label(
        MUTED,
        "Age runs from when a journal copy was written, or from when pauli finished reading \
         the venue. Each mark on the Marks tab has its own age. Owner clock is the owner's \
         own time as recorded. A journal's can be synthetic in paper runs, pauli's is Unix \
         milliseconds.",
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouping_only_adds_separators_to_the_whole_part() {
        assert_eq!(grouped("0.00"), "0.00");
        assert_eq!(grouped("79.80"), "79.80");
        assert_eq!(grouped("999"), "999");
        assert_eq!(grouped("1000"), "1,000");
        assert_eq!(grouped("100000"), "100,000");
        assert_eq!(
            grouped("1234567.000000000000000001"),
            "1,234,567.000000000000000001"
        );
        assert_eq!(grouped("0.00004000"), "0.00004000");
        for text in ["12345678.90", "1000000", "0.5", "7"] {
            assert_eq!(grouped(text).replace(',', ""), text);
        }
    }

    fn amount(atoms: u128, scale: u32) -> Amount {
        Amount::new(atoms, scale).unwrap()
    }

    #[test]
    fn cash_shows_two_decimals_and_marks_what_it_cuts() {
        let plain = cash(amount(127_575, 2));
        assert_eq!((plain.text.as_str(), plain.cut), ("1,275.75", false));
        assert_eq!(plain.exact, "1,275.75");

        let whole = cash(amount(25, 0));
        assert_eq!((whole.text.as_str(), whole.cut), ("25.00", false));

        // Zero held at a venue's eighteen places is still just 0.00.
        let zero = cash(amount(0, 18));
        assert_eq!((zero.text.as_str(), zero.cut), ("0.00", false));

        let long = cash(amount(1_275_379_656_319_150_512, 15));
        assert_eq!(long.text, "1,275.37\u{2026}");
        assert!(long.cut);
        assert_eq!(long.exact, "1,275.379656319150512");
    }

    #[test]
    fn cut_digits_are_dropped_and_never_rounded_up() {
        let nearly = cash(amount(999, 3));
        assert_eq!(nearly.text, "0.99\u{2026}");
        assert_eq!(nearly.exact, "0.999");

        let one_atom = cash(amount(1, 18));
        assert_eq!(one_atom.text, "0.00\u{2026}");
        assert_eq!(one_atom.exact, "0.000000000000000001");

        let nearly = quantity(amount(999_999_999_999, 12));
        assert_eq!(nearly.text, "0.99999999\u{2026}");
        assert_eq!(nearly.exact, "0.999999999999");
    }

    #[test]
    fn quantities_show_eight_decimals() {
        let riskrt = quantity(amount(4_000, 8));
        assert_eq!((riskrt.text.as_str(), riskrt.cut), ("0.00004000", false));

        // Fewer recorded places are filled with zeros, so a column lines up.
        let short = quantity(amount(15, 3));
        assert_eq!((short.text.as_str(), short.cut), ("0.01500000", false));

        let units = quantity(amount(3_000, 0));
        assert_eq!((units.text.as_str(), units.cut), ("3,000.00000000", false));

        // Zeros past the eighth place are not a cut.
        let padded = quantity(amount(250_000_000_000_000_000, 18));
        assert_eq!((padded.text.as_str(), padded.cut), ("0.25000000", false));

        let fine = quantity(amount(123_456_789_012_345_678, 18));
        assert_eq!(fine.text, "0.12345678\u{2026}");
        assert!(fine.cut);
        assert_eq!(fine.exact, "0.123456789012345678");
    }

    #[test]
    fn basis_points_are_shown_as_a_percentage() {
        assert_eq!(percent(0), "0.00%");
        assert_eq!(percent(6), "0.06%");
        assert_eq!(percent(7_501), "75.01%");
        assert_eq!(percent(12_001), "120.01%");
        assert_eq!(percent(10_000_000), "100,000.00%");
    }

    #[test]
    fn prices_show_between_two_and_eight_decimals() {
        let whole = price(amount(60, 0));
        assert_eq!((whole.text.as_str(), whole.cut), ("60.00", false));

        let cents = price(amount(4_928_080, 2));
        assert_eq!((cents.text.as_str(), cents.cut), ("49,280.80", false));

        let small = price(amount(1_234, 8));
        assert_eq!((small.text.as_str(), small.cut), ("0.00001234", false));

        let fine = price(amount(123_456_789_012, 12));
        assert_eq!(fine.text, "0.12345678\u{2026}");
        assert_eq!(fine.exact, "0.123456789012");
    }

    #[test]
    fn shown_text_is_always_a_prefix_of_the_exact_text() {
        for (atoms, scale) in [
            (0, 0),
            (7, 0),
            (1, 18),
            (u128::MAX, 18),
            (u128::MAX, 38),
            (123_456_789, 4),
        ] {
            for prepared in [cash(amount(atoms, scale)), quantity(amount(atoms, scale))] {
                let kept = prepared.text.trim_end_matches(CUT);
                assert_eq!(prepared.cut, kept.len() < prepared.text.len());
                if prepared.cut {
                    assert!(prepared.exact.starts_with(kept), "{kept}");
                    assert!(prepared.exact.len() > kept.len());
                } else {
                    assert_eq!(prepared.exact, kept);
                }
            }
        }
    }

    #[test]
    fn a_fill_size_is_named_after_the_half_of_the_product_it_is_counted_in() {
        assert_eq!(size_unit("BTC-USD", false), "BTC");
        assert_eq!(size_unit("BTC-USD", true), "USD");
        // A product written any other way gets the plain words.
        for odd in ["BTCUSD", "-USD", "BTC-PERP-INTX", ""] {
            assert_eq!(size_unit(odd, false), "base", "{odd}");
            assert_eq!(size_unit(odd, true), "quote", "{odd}");
        }
    }

    #[test]
    fn ages_read_naturally() {
        assert_eq!(age_text(Duration::from_secs(0)), "0s");
        assert_eq!(age_text(Duration::from_secs(59)), "59s");
        assert_eq!(age_text(Duration::from_secs(190)), "3m 10s");
        assert_eq!(age_text(Duration::from_secs(7_500)), "2h 5m");
        assert_eq!(age_text(Duration::from_secs(349_200)), "4d 1h");
    }
}
