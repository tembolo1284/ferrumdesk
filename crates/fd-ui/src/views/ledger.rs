//! Read-only ledger views.
//!
//! Every number shown here is text made from an exact amount that riskrt or
//! pauli recorded. Nothing in this file does arithmetic on money.

use crate::theme::{DOWN, MUTED};
use crate::widgets::num_cell;
use egui::{Color32, RichText};
use egui_extras::{Column, TableBody, TableBuilder, TableRow};
use fd_ledger::{Amount, Freshness, LedgerFrame, Section, SourceReport, SourceState};
use std::path::Path;
use std::time::{Duration, SystemTime};

const ROW: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerTab {
    Balances,
    Positions,
    Holds,
    Orders,
    Fills,
    Sources,
}

impl LedgerTab {
    pub const ALL: [LedgerTab; 6] = [
        LedgerTab::Balances,
        LedgerTab::Positions,
        LedgerTab::Holds,
        LedgerTab::Orders,
        LedgerTab::Fills,
        LedgerTab::Sources,
    ];

    pub fn label(self) -> &'static str {
        match self {
            LedgerTab::Balances => "Balances",
            LedgerTab::Positions => "Positions",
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

/// Cash: at least two decimals, and every further nonzero digit.
fn cash(amount: Amount) -> String {
    grouped(&amount.to_decimal(2))
}

/// One row of cash amounts with the same number of decimals: at least two,
/// and as many as the amount with the most nonzero digits needs.
fn cash_row(amounts: [Amount; 3]) -> [String; 3] {
    let places = |amount: &Amount| {
        let text = amount.to_decimal(2);
        text.split_once('.')
            .map_or(0, |(_, fraction)| fraction.len() as u32)
    };
    let shared = amounts.iter().map(places).max().unwrap_or(2);
    amounts.map(|amount| grouped(&amount.to_decimal(shared)))
}

/// Inventory: every recorded decimal place.
fn quantity(amount: Amount) -> String {
    grouped(&amount.to_string())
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
            if source.is_loaded() && !source.origin.has_order_detail() {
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
        totals_only > 0 && totals_only == self.frame.loaded_sources()
    }

    /// Said plainly when a view has nothing to show, and why.
    fn nothing(&self, ui: &mut egui::Ui, what: &str) {
        if self.frame.loaded_sources() == 0 {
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
    let mut builder = TableBuilder::new(ui).striped(true).resizable(true);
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
                let [total, held, available] = cash_row([line.total, line.held, line.available]);
                num_cell(&mut row, total, None, None);
                num_cell(&mut row, held, None, Some(MUTED));
                num_cell(&mut row, available, None, None);
                view.provenance(&mut row, line.source);
            });
        }
    });
}

pub fn positions(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    if view.frame.positions.is_empty() {
        return view.nothing(ui, "positions");
    }
    ui.colored_label(
        MUTED,
        "Quantities in base units. No prices or values are shown here.",
    );
    let columns = [
        ("Account", 370.0),
        ("Product", 75.0),
        ("Total", 120.0),
        ("Held", 120.0),
        ("Available", 120.0),
        ("Source", 410.0),
        ("Age", 150.0),
    ];
    table(ui, &columns, |mut body| {
        for line in &view.frame.positions {
            body.row(ROW, |mut row| {
                cell(&mut row, view.account(line.source));
                cell(&mut row, line.product.as_str());
                num_cell(&mut row, quantity(line.total), None, None);
                num_cell(&mut row, quantity(line.held), None, Some(MUTED));
                num_cell(&mut row, quantity(line.available), None, None);
                view.provenance(&mut row, line.source);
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
                num_cell(
                    &mut row,
                    format!("{} {}", line.quote_currency, cash(line.held_quote)),
                    None,
                    None,
                );
                let inventory = line.held_base.as_ref().map_or_else(String::new, |held| {
                    format!("{} {}", held.product, quantity(held.amount))
                });
                num_cell(&mut row, inventory, None, None);
                view.provenance(&mut row, line.source);
            });
        }
    });
}

pub fn orders(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let unknown = view.order_coverage(ui, "Working orders");
    if view.frame.orders.is_empty() {
        if !unknown {
            view.nothing(ui, "working orders");
        }
        return;
    }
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

pub fn fills(ui: &mut egui::Ui, view: &LedgerView<'_>) {
    let lines = match &view.frame.fills {
        Section::Unavailable(why) => {
            ui.colored_label(DOWN, format!("Fills are not available: {why}."));
            return;
        }
        Section::Rows(lines) if lines.is_empty() => return view.nothing(ui, "fills"),
        Section::Rows(lines) => lines,
    };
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
                num_cell(&mut row, quantity(line.base), None, None);
                num_cell(&mut row, cash(line.price), None, None);
                num_cell(&mut row, cash(line.gross_quote), None, None);
                let currency = line.fee_currency.as_deref().unwrap_or("currency unknown");
                num_cell(
                    &mut row,
                    format!("{} {currency}", cash(line.fee)),
                    None,
                    Some(MUTED),
                );
                cell(&mut row, line.client_order_id.as_str());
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
         the venue. Owner clock is the owner's own time as recorded. A journal's can be \
         synthetic in paper runs, an observation's is Unix milliseconds.",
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

    #[test]
    fn cash_rows_share_their_decimals_without_losing_a_digit() {
        let amount = |atoms: u128, scale: u32| Amount::new(atoms, scale).unwrap();

        let plain = cash_row([amount(127_575, 2), amount(2_500, 2), amount(125_075, 2)]);
        assert_eq!(plain, ["1,275.75", "25.00", "1,250.75"]);

        let fine = cash_row([
            amount(209_322_654_312, 8),
            amount(25_000_000_000, 8),
            amount(184_322_654_312, 8),
        ]);
        assert_eq!(fine, ["2,093.22654312", "250.00000000", "1,843.22654312"]);

        let riskrt = cash_row([
            amount(79_800_000_000_000_000_000, 18),
            amount(50_500_000_000_000_000_000, 18),
            amount(29_300_000_000_000_000_001, 18),
        ]);
        assert_eq!(
            riskrt,
            [
                "79.800000000000000000",
                "50.500000000000000000",
                "29.300000000000000001"
            ]
        );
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
