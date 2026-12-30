//! Print a snapshot directory as text. Read-only.
//!
//! cargo run -p fd-ledger --example ledger_dump -- <snapshot-dir> --env paper|live
//!     [--max-age-secs N] [--counts-only]
//!
//! `--counts-only` prints sources, alerts and row counts but no amounts, so
//! the output can be shared without showing a balance.

use fd_ledger::{
    Environment, ExposureState, Freshness, GrossState, LedgerFrame, LedgerSource, Section,
    SnapshotDir, SourceState, ValueState, DEFAULT_MAX_AGE,
};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

const USAGE: &str =
    "usage: ledger_dump <snapshot-dir> --env paper|live [--max-age-secs N] [--counts-only]";

struct Cli {
    dir: String,
    environment: Environment,
    max_age: Duration,
    counts_only: bool,
}

fn parse() -> Result<Cli, String> {
    let mut dir = None;
    let mut environment = None;
    let mut max_age = DEFAULT_MAX_AGE;
    let mut counts_only = false;
    let mut args = std::env::args().skip(1);

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--env" => {
                let word = args.next().ok_or("--env needs paper or live")?;
                environment = Some(Environment::parse(&word).ok_or("--env needs paper or live")?);
            }
            "--max-age-secs" => {
                let text = args.next().ok_or("--max-age-secs needs a number")?;
                let secs: u64 = text.parse().map_err(|_| "--max-age-secs needs a number")?;
                max_age = Duration::from_secs(secs);
            }
            "--counts-only" => counts_only = true,
            flag if flag.starts_with('-') => return Err(format!("unknown flag {flag}")),
            _ if dir.is_none() => dir = Some(arg),
            _ => return Err("only one snapshot directory is accepted".to_owned()),
        }
    }

    Ok(Cli {
        dir: dir.ok_or("missing snapshot directory")?,
        environment: environment.ok_or("--env is required, there is no default")?,
        max_age,
        counts_only,
    })
}

fn age_text(age: Duration) -> String {
    let secs = age.as_secs();
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m {}s", secs / 60, secs % 60),
        3600..=86_399 => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d {}h", secs / 86_400, secs % 86_400 / 3600),
    }
}

fn print(frame: &LedgerFrame, root: &Path, max_age: Duration, counts_only: bool) {
    let rule = "=".repeat(64);
    println!("{rule}");
    println!("  {}   ferrumdesk ledger, read-only", frame.environment);
    println!("  snapshot {}", root.display());
    println!("{rule}");

    for problem in &frame.problems {
        println!("PROBLEM  {problem}");
    }

    println!("\nSOURCES");
    for (index, source) in frame.sources.iter().enumerate() {
        let shown = source.path.strip_prefix(root).unwrap_or(&source.path);
        let state = match &source.state {
            SourceState::Loaded => "loaded".to_owned(),
            SourceState::Refused(why) => format!("REFUSED: {why}"),
            SourceState::Unreadable(why) => format!("UNREADABLE: {why}"),
        };
        println!(
            "  #{index} {}  {}  {state}",
            source.origin.label(),
            shown.display()
        );
        if let Some(scope) = &source.scope {
            println!("     {scope}");
        }
        let word = source.origin.age_word();
        let age = match (
            source.age(frame.read_at),
            source.freshness(frame.read_at, max_age),
        ) {
            (Some(age), Freshness::Fresh) => format!("{word} {} ago", age_text(age)),
            (Some(age), _) => format!(
                "{word} {} ago, STALE (limit {})",
                age_text(age),
                age_text(max_age)
            ),
            (None, _) => "age unknown".to_owned(),
        };
        let sequence = source
            .sequence
            .map_or("-".to_owned(), |value| value.to_string());
        let clock = source
            .journal_clock
            .map_or("-".to_owned(), |value| value.to_string());
        println!("     sequence {sequence}, owner clock {clock}, {age}");
        if let Some(detail) = &source.detail {
            println!("     {detail}");
        }
    }
    if frame.sources.is_empty() {
        println!("  none");
    }

    for alert in &frame.alerts {
        println!("\nALERT  #{} {}", alert.source, alert.text);
    }

    if counts_only {
        println!(
            "\nROWS  {} balances, {} positions, {} holds, {} working orders, {} marks, \
             {} products without a price, {} exposure lines, {} wallets outside. \
             Amounts not printed.",
            frame.balances.len(),
            frame.positions.len(),
            frame.holds.len(),
            frame.orders.len(),
            frame.marks.len(),
            frame.missing_marks.len(),
            frame.exposure.len(),
            frame.exposure_outside.len()
        );
        println!(
            "HISTORY  {} products covered, {} open venue orders, {} venue fills listed, \
             {} products without history. Amounts not printed.",
            frame.history_coverage.len(),
            frame.venue_orders.len(),
            frame.venue_fills.len(),
            frame.missing_history.len()
        );
        return;
    }

    println!("\nBALANCES");
    for row in &frame.balances {
        println!(
            "  #{} {}  total {}  held {}  available {}",
            row.source,
            row.currency,
            row.total.to_decimal(2),
            row.held.to_decimal(2),
            row.available.to_decimal(2)
        );
    }
    if frame.balances.is_empty() {
        println!("  no data");
    }

    println!("\nPOSITIONS (base units, no valuation)");
    for row in &frame.positions {
        println!(
            "  #{} {}  total {}  held {}  available {}",
            row.source, row.product, row.total, row.held, row.available
        );
    }
    for row in &frame.not_ready {
        println!(
            "  #{} {}  total {}  held {}  available {}  NOT READY TO TRADE",
            row.source, row.product, row.total, row.held, row.available
        );
    }
    if frame.positions.is_empty() && frame.not_ready.is_empty() {
        println!("  no data");
    }

    println!("\nMARKS (public top of book, reference prices)");
    for row in &frame.marks {
        let age = match (
            row.age(frame.read_at),
            row.freshness(frame.read_at, max_age),
        ) {
            (Some(age), Freshness::Fresh) => format!("observed {} ago", age_text(age)),
            (Some(age), _) => format!("observed {} ago, STALE", age_text(age)),
            (None, _) => "age unknown".to_owned(),
        };
        println!(
            "  #{} {}  bid {}  ask {}  {age}",
            row.source, row.product, row.bid, row.ask
        );
    }
    for row in &frame.missing_marks {
        println!(
            "  #{} {}  no price: {}",
            row.source, row.product, row.reason
        );
    }
    if frame.marks.is_empty() && frame.missing_marks.is_empty() {
        println!("  not in this snapshot");
    }

    println!("\nEXPOSURE (measured by riskrt, diagnostic)");
    for row in &frame.exposure {
        match &row.state {
            ExposureState::Measured(measure) => println!(
                "  #{} {}  {} at {} = {} USD, {} bps of limit {}{}",
                row.source,
                row.product,
                measure.quantity,
                measure.mark,
                measure.value,
                measure.utilization_bps,
                row.limit,
                if measure.breached { ", BREACHED" } else { "" }
            ),
            ExposureState::Unknown(reason) => println!(
                "  #{} {}  UNKNOWN: {reason}. Limit {}",
                row.source, row.product, row.limit
            ),
        }
    }
    for row in &frame.exposure_gross {
        match &row.state {
            GrossState::Measured {
                value,
                utilization_bps,
                breached,
                ..
            } => println!(
                "  #{} gross  {value} USD, {utilization_bps} bps of limit {}{}",
                row.source,
                row.limit,
                if *breached { ", BREACHED" } else { "" }
            ),
            GrossState::Unknown(reason) => println!(
                "  #{} gross  UNKNOWN: {reason}. Limit {}",
                row.source, row.limit
            ),
        }
    }
    for row in &frame.exposure_value {
        match &row.state {
            ValueState::Measured {
                holdings_total,
                cash,
                par_cash_total,
                net,
                unvalued_wallets,
                ..
            } => {
                let at_par = match par_cash_total {
                    Some(total) => format!(", cash at par {total}"),
                    None => String::new(),
                };
                println!(
                    "  #{} worth  {net} USD at the bid: holdings {holdings_total}, cash {cash}\
                     {at_par}, {unvalued_wallets} wallets not valued",
                    row.source
                );
            }
            ValueState::Unknown(reason) => {
                println!("  #{} worth  UNKNOWN: {reason}", row.source);
            }
        }
    }
    for row in &frame.exposure_outside {
        println!(
            "  #{} outside  {}: {}",
            row.source, row.currency, row.reason
        );
    }
    if frame.exposure.is_empty() {
        println!("  not in this snapshot");
    }

    let totals_only: Vec<usize> = frame
        .sources
        .iter()
        .enumerate()
        .filter(|(_, source)| {
            source.is_loaded() && source.origin.is_ledger() && !source.origin.has_order_detail()
        })
        .map(|(index, _)| index)
        .collect();
    let orders_unknown =
        !totals_only.is_empty() && totals_only.len() == frame.loaded_ledger_sources();
    let no_orders = if orders_unknown {
        "  not available: the loaded sources carry wallet totals only"
    } else {
        "  none recorded"
    };

    println!("\nHOLDS AND RESERVATIONS");
    for row in &frame.holds {
        let base = row.held_base.as_ref().map_or(String::new(), |held| {
            format!("  held {} {}", held.product, held.amount)
        });
        println!(
            "  #{} order {}  remaining {} lots  held {} {}{base}",
            row.source,
            row.client_order_id,
            row.remaining_lots,
            row.quote_currency,
            row.held_quote.to_decimal(2)
        );
    }
    if frame.holds.is_empty() {
        println!("{no_orders}");
    }

    println!("\nWORKING ORDERS");
    for row in &frame.orders {
        println!(
            "  #{} order {}  remaining {} lots  {}",
            row.source, row.client_order_id, row.remaining_lots, row.status
        );
    }
    if frame.orders.is_empty() {
        println!("{no_orders}");
    }

    println!("\nFILLS");
    match &frame.fills {
        Section::Unavailable(why) => println!("  unavailable: {why}"),
        Section::Rows(rows) if rows.is_empty() => println!("  none recorded"),
        Section::Rows(rows) => {
            for row in rows {
                println!(
                    "  #{} {} {} {} base {} price {} gross {} fee {} {}",
                    row.source,
                    row.executed_at,
                    row.product,
                    row.side,
                    row.base,
                    row.price,
                    row.gross_quote,
                    row.fee,
                    row.fee_currency.as_deref().unwrap_or("currency unknown")
                );
            }
        }
    }

    println!("\nVENUE ORDERS AND FILLS (pauli view-only history, display aid)");
    for row in &frame.history_coverage {
        println!(
            "  #{} {}  {} orders seen, {} open. {} fills seen, {} listed",
            row.source,
            row.product,
            row.orders_seen,
            row.open_orders,
            row.fills_seen,
            row.fills_listed
        );
    }
    for row in &frame.venue_orders {
        println!(
            "  #{} open  {} {} {}  filled {}  order {}",
            row.source,
            row.product,
            row.side,
            row.status,
            row.filled,
            short(&row.order_hash)
        );
    }
    for row in &frame.venue_fills {
        println!(
            "  #{} fill  {}  {} {}  price {}  size {}{}  commission {}  order {}",
            row.source,
            row.trade_time,
            row.product,
            row.side,
            row.price,
            row.size,
            if row.size_in_quote { " in quote" } else { "" },
            row.commission,
            short(&row.order_hash)
        );
    }
    for row in &frame.missing_history {
        println!(
            "  #{} {}  no history: {}",
            row.source, row.product, row.reason
        );
    }
    if frame.history_coverage.is_empty() && frame.missing_history.is_empty() {
        println!("  not in this snapshot");
    }
}

/// The first twelve characters of a hash pauli published.
fn short(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}

fn main() -> ExitCode {
    let cli = match parse() {
        Ok(cli) => cli,
        Err(message) => {
            eprintln!("{message}\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let source = SnapshotDir::new(&cli.dir, cli.environment);
    let frame = source.read(SystemTime::now());
    print(&frame, source.root(), cli.max_age, cli.counts_only);

    if frame.problems.is_empty() && frame.loaded_sources() == frame.sources.len() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
