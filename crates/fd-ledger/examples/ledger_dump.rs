//! Print a snapshot directory as text. Read-only.
//!
//! cargo run -p fd-ledger --example ledger_dump -- <snapshot-dir> --env paper|live [--max-age-secs N]

use fd_ledger::{
    Environment, Freshness, LedgerFrame, LedgerSource, Section, SnapshotDir, SourceState,
    DEFAULT_MAX_AGE,
};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

const USAGE: &str = "usage: ledger_dump <snapshot-dir> --env paper|live [--max-age-secs N]";

struct Cli {
    dir: String,
    environment: Environment,
    max_age: Duration,
}

fn parse() -> Result<Cli, String> {
    let mut dir = None;
    let mut environment = None;
    let mut max_age = DEFAULT_MAX_AGE;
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
            flag if flag.starts_with('-') => return Err(format!("unknown flag {flag}")),
            _ if dir.is_none() => dir = Some(arg),
            _ => return Err("only one snapshot directory is accepted".to_owned()),
        }
    }

    Ok(Cli {
        dir: dir.ok_or("missing snapshot directory")?,
        environment: environment.ok_or("--env is required, there is no default")?,
        max_age,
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

fn print(frame: &LedgerFrame, root: &Path, max_age: Duration) {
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
        let age = match (
            source.age(frame.read_at),
            source.freshness(frame.read_at, max_age),
        ) {
            (Some(age), Freshness::Fresh) => format!("copied {} ago", age_text(age)),
            (Some(age), _) => format!(
                "copied {} ago, STALE (limit {})",
                age_text(age),
                age_text(max_age)
            ),
            (None, _) => "copy time unknown".to_owned(),
        };
        let sequence = source
            .sequence
            .map_or("-".to_owned(), |value| value.to_string());
        let clock = source
            .journal_clock
            .map_or("-".to_owned(), |value| value.to_string());
        println!("     sequence {sequence}, journal clock {clock}, {age}");
    }
    if frame.sources.is_empty() {
        println!("  none");
    }

    for alert in &frame.alerts {
        println!("\nALERT  #{} {}", alert.source, alert.text);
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
    if frame.positions.is_empty() {
        println!("  no data");
    }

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
        println!("  none recorded");
    }

    println!("\nWORKING ORDERS");
    for row in &frame.orders {
        println!(
            "  #{} order {}  remaining {} lots  {}",
            row.source, row.client_order_id, row.remaining_lots, row.status
        );
    }
    if frame.orders.is_empty() {
        println!("  none recorded");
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
    print(&frame, source.root(), cli.max_age);

    if frame.problems.is_empty() && frame.loaded_sources() == frame.sources.len() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
