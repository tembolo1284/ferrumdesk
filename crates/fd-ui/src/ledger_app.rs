//! The read-only ledger window.
//!
//! A separate application from `DeskApp`. It has no book, no pricer and no
//! order entry. It shows one environment, paper or live, for its whole life.

use crate::theme::{self, DOWN, MUTED};
use crate::views::ledger::{self, age_text, LedgerTab, LedgerView};
use egui::{Color32, RichText};
use fd_ledger::{Environment, LedgerFrame, LedgerSource, DEFAULT_MAX_AGE};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

const PAPER_BANNER: Color32 = Color32::from_rgb(0x1f, 0x5f, 0xbf);
const LIVE_BANNER: Color32 = Color32::from_rgb(0xb3, 0x26, 0x1e);

#[derive(Debug, Clone, Copy)]
pub struct LedgerOptions {
    /// A source whose data is older than this is shown as stale.
    pub max_age: Duration,
    /// How often the source is read again.
    pub refresh: Duration,
}

impl Default for LedgerOptions {
    fn default() -> Self {
        Self {
            max_age: DEFAULT_MAX_AGE,
            refresh: Duration::from_secs(2),
        }
    }
}

type Latest = Arc<Mutex<Arc<LedgerFrame>>>;

pub struct LedgerApp {
    environment: Environment,
    label: String,
    root: PathBuf,
    options: LedgerOptions,
    tab: LedgerTab,
    latest: Latest,
    stop: Option<Sender<()>>,
    reader: Option<JoinHandle<()>>,
}

impl LedgerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        source: Box<dyn LedgerSource>,
        root: PathBuf,
        options: LedgerOptions,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        Self::start(cc.egui_ctx.clone(), source, root, options)
    }

    /// Read once now, then keep reading on a background thread so a slow
    /// disk never freezes the window.
    pub fn start(
        ctx: egui::Context,
        source: Box<dyn LedgerSource>,
        root: PathBuf,
        options: LedgerOptions,
    ) -> Self {
        let environment = source.environment();
        let label = source.label();
        let latest: Latest = Arc::new(Mutex::new(Arc::new(source.read(SystemTime::now()))));
        let (stop, stopped) = mpsc::channel::<()>();

        let shared = Arc::clone(&latest);
        let refresh = options.refresh.max(Duration::from_millis(250));
        let reader = std::thread::Builder::new()
            .name("fd-ledger-reader".into())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(refresh) {
                    let frame = Arc::new(source.read(SystemTime::now()));
                    *shared.lock().unwrap_or_else(PoisonError::into_inner) = frame;
                    ctx.request_repaint();
                }
            })
            .expect("spawn ledger reader thread");

        Self {
            environment,
            label,
            root,
            options,
            tab: LedgerTab::Balances,
            latest,
            stop: Some(stop),
            reader: Some(reader),
        }
    }

    /// The most recent frame the reader produced.
    pub fn frame(&self) -> Arc<LedgerFrame> {
        Arc::clone(&self.latest.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn select(&mut self, tab: LedgerTab) {
        self.tab = tab;
    }

    pub fn shutdown(&mut self) {
        // Dropping the sender wakes the reader at once.
        self.stop.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }

    pub fn draw(&mut self, ctx: &egui::Context) {
        let frame = self.frame();
        let now = SystemTime::now();

        let (banner, word) = match self.environment {
            Environment::Paper => (PAPER_BANNER, "PAPER"),
            Environment::Live => (LIVE_BANNER, "LIVE"),
        };
        egui::TopBottomPanel::top("ledger-banner")
            .frame(egui::Frame::none().fill(banner).inner_margin(6.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(word)
                            .size(20.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.label(
                        RichText::new("read-only ledger view. No orders can be sent from here.")
                            .color(Color32::WHITE),
                    );
                });
            });

        egui::TopBottomPanel::top("ledger-tabs").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.heading("ferrumdesk");
                ui.separator();
                for tab in LedgerTab::ALL {
                    ui.selectable_value(&mut self.tab, tab, tab.label());
                }
            });
            for problem in &frame.problems {
                ui.colored_label(DOWN, format!("PROBLEM: {problem}"));
            }
            for alert in &frame.alerts {
                ui.colored_label(DOWN, format!("ALERT #{}: {}", alert.source, alert.text));
            }
        });

        egui::TopBottomPanel::bottom("ledger-status").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(self.label.as_str());
                ui.separator();
                let loaded = frame.loaded_sources();
                let total = frame.sources.len();
                let color = if loaded == total && total > 0 {
                    MUTED
                } else {
                    DOWN
                };
                ui.colored_label(color, format!("{loaded} of {total} sources loaded"));
                ui.separator();
                match now.duration_since(frame.read_at) {
                    Ok(age) if age <= self.options.refresh * 3 + Duration::from_secs(2) => {
                        ui.colored_label(MUTED, format!("read {} ago", age_text(age)));
                    }
                    Ok(age) => {
                        ui.colored_label(
                            DOWN,
                            format!("last read {} ago, reader is behind", age_text(age)),
                        );
                    }
                    Err(_) => {
                        ui.colored_label(DOWN, "read time is in the future, check the clock");
                    }
                }
                ui.separator();
                ui.colored_label(
                    MUTED,
                    format!(
                        "re-read every {}, stale after {}",
                        age_text(self.options.refresh),
                        age_text(self.options.max_age)
                    ),
                );
            });
        });

        let view = LedgerView {
            frame: &frame,
            root: &self.root,
            now,
            max_age: self.options.max_age,
        };
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            LedgerTab::Balances => ledger::balances(ui, &view),
            LedgerTab::Positions => ledger::positions(ui, &view),
            LedgerTab::Marks => ledger::marks(ui, &view),
            LedgerTab::Risk => ledger::risk(ui, &view),
            LedgerTab::Holds => ledger::holds(ui, &view),
            LedgerTab::Orders => ledger::orders(ui, &view),
            LedgerTab::Fills => ledger::fills(ui, &view),
            LedgerTab::Sources => ledger::sources(ui, &view),
        });

        // Keep ages ticking between reads.
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

impl eframe::App for LedgerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.draw(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown();
    }
}

impl Drop for LedgerApp {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fd_ledger::SnapshotDir;
    use std::path::Path;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../fd-ledger/fixtures/snapshot-paper")
    }

    const DATA_TABS: [LedgerTab; 4] = [
        LedgerTab::Balances,
        LedgerTab::Positions,
        LedgerTab::Holds,
        LedgerTab::Orders,
    ];

    fn app_with(
        root: PathBuf,
        environment: Environment,
        max_age: Duration,
    ) -> (egui::Context, LedgerApp) {
        let ctx = egui::Context::default();
        let source = Box::new(SnapshotDir::new(root.clone(), environment));
        let options = LedgerOptions {
            max_age,
            ..LedgerOptions::default()
        };
        let app = LedgerApp::start(ctx.clone(), source, root, options);
        (ctx, app)
    }

    /// Ten years, so the age of the fixture files never matters.
    fn app(root: PathBuf, environment: Environment) -> (egui::Context, LedgerApp) {
        app_with(root, environment, Duration::from_secs(315_360_000))
    }

    fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, out)),
            _ => {}
        }
    }

    /// Draw one tab without a window and return every piece of text painted.
    fn painted(ctx: &egui::Context, app: &mut LedgerApp, tab: LedgerTab) -> Vec<String> {
        app.select(tab);
        let mut texts = Vec::new();
        // Two passes: tables settle their layout on the second.
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1700.0, 800.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| app.draw(ctx));
            texts.clear();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut texts);
            }
        }
        texts
    }

    /// Where each piece of text on a tab starts, from the left edge.
    fn painted_at(ctx: &egui::Context, app: &mut LedgerApp, tab: LedgerTab) -> Vec<(String, f32)> {
        fn collect(shape: &egui::Shape, out: &mut Vec<(String, f32)>) {
            match shape {
                egui::Shape::Text(text) => {
                    out.push((text.galley.text().to_owned(), text.pos.x));
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, out)),
                _ => {}
            }
        }

        app.select(tab);
        let mut texts = Vec::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1700.0, 800.0),
                )),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| app.draw(ctx));
            texts.clear();
            for clipped in &output.shapes {
                collect(&clipped.shape, &mut texts);
            }
        }
        texts
    }

    fn shows(texts: &[String], needle: &str) -> bool {
        texts.iter().any(|text| text.contains(needle))
    }

    #[test]
    fn every_tab_draws_the_paper_fixture_with_its_label_source_and_age() {
        let (ctx, mut app) = app(fixture(), Environment::Paper);

        for tab in LedgerTab::ALL {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "PAPER"), "{tab:?} lost the banner");
            assert!(!shows(&texts, "LIVE"), "{tab:?} shows a live label");
            assert!(shows(&texts, "3 of 3 sources loaded"), "{tab:?}");
            assert!(!shows(&texts, "PROBLEM"), "{tab:?}: {texts:?}");
        }

        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        for expected in ["6.40", "13.60", "79.80", "50.50", "29.30"] {
            assert!(shows(&balances, expected), "balances miss {expected}");
        }
        assert!(shows(&balances, "riskrt paper journal"));
        assert!(shows(&balances, "paper-bridge"));
        assert!(shows(&balances, "Age"));

        let positions = painted(&ctx, &mut app, LedgerTab::Positions);
        assert!(shows(&positions, "0.00004000"));
        assert!(shows(&positions, "0.00040000"));
        assert!(shows(&positions, "BTC-USD"));

        let holds = painted(&ctx, &mut app, LedgerTab::Holds);
        assert!(shows(&holds, "order-2"));
        assert!(shows(&holds, "100,000"));
        assert!(shows(&holds, "USD 50.50"));

        let orders = painted(&ctx, &mut app, LedgerTab::Orders);
        assert!(shows(&orders, "order-2"));
        assert!(shows(&orders, "reserved at riskrt"));

        let fills = painted(&ctx, &mut app, LedgerTab::Fills);
        assert!(shows(&fills, "Fills are not available"));

        let sources = painted(&ctx, &mut app, LedgerTab::Sources);
        assert!(shows(&sources, "loaded"));
        assert!(shows(&sources, "paper-account-001"));

        app.shutdown();
    }

    #[test]
    fn every_data_view_names_its_source_and_marks_old_copies_stale() {
        let (ctx, mut fresh) = app(fixture(), Environment::Paper);
        let (stale_ctx, mut stale) = app_with(fixture(), Environment::Paper, Duration::ZERO);

        for tab in DATA_TABS {
            let texts = painted(&ctx, &mut fresh, tab);
            assert!(
                shows(&texts, "riskrt paper journal"),
                "{tab:?} has no source"
            );
            assert!(shows(&texts, "Age"), "{tab:?} has no age column");
            assert!(!shows(&texts, "STALE"), "{tab:?} calls a fresh copy stale");

            let texts = painted(&stale_ctx, &mut stale, tab);
            assert!(shows(&texts, "STALE"), "{tab:?} hides a stale copy");
        }
        let texts = painted(&stale_ctx, &mut stale, LedgerTab::Sources);
        assert!(shows(&texts, "STALE"));

        fresh.shutdown();
        stale.shutdown();
    }

    #[test]
    fn live_window_on_a_paper_snapshot_shows_the_problem_and_no_numbers() {
        let (ctx, mut app) = app(fixture(), Environment::Live);

        for tab in LedgerTab::ALL {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "LIVE"), "{tab:?} lost the banner");
            assert!(!shows(&texts, "PAPER"), "{tab:?} shows a paper label");
            assert!(shows(&texts, "PROBLEM"), "{tab:?}");
            assert!(shows(&texts, "marked paper"), "{tab:?}");
            assert!(shows(&texts, "0 of 0 sources loaded"), "{tab:?}");
            for number in ["6.40", "13.60", "79.80", "0.00004000"] {
                assert!(!shows(&texts, number), "{tab:?} shows {number}");
            }
        }
        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        assert!(shows(&balances, "No data"));

        app.shutdown();
    }

    fn observation_fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../fd-ledger/fixtures/snapshot-observation")
    }

    /// A live snapshot holding the fixture's fictional wallets, observed
    /// `age` ago and sealed the way pauli seals an observation.
    fn live_snapshot(name: &str, age: Duration) -> PathBuf {
        live_snapshot_with(name, age, |_| {})
    }

    /// The same, after `edit` has changed the fictional body.
    fn live_snapshot_with(
        name: &str,
        age: Duration,
        edit: impl FnOnce(&mut serde_json::Value),
    ) -> PathBuf {
        use sha2::{Digest, Sha256};

        let text =
            std::fs::read_to_string(observation_fixture().join("pauli/coinbase-accounts.json"))
                .unwrap();
        let mut body = serde_json::from_str::<serde_json::Value>(&text).unwrap()["body"].clone();
        let end = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .saturating_sub(age)
            .as_millis() as u64;
        body["environment"] = "live".into();
        body["observed_start_ms"] = (end - 500).into();
        body["observed_end_ms"] = end.into();
        edit(&mut body);
        let document = serde_json::json!({
            "schema": "pauli.desk-observation.v1",
            "body_sha256": format!("{:x}", Sha256::digest(serde_json::to_vec(&body).unwrap())),
            "body": body,
        });

        let root = std::env::temp_dir().join(format!("fd-ui-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("pauli")).unwrap();
        std::fs::write(root.join("DESK_SNAPSHOT"), "ferrumdesk-snapshot-v1 live\n").unwrap();
        std::fs::write(
            root.join("pauli/coinbase-accounts.json"),
            serde_json::to_vec_pretty(&document).unwrap(),
        )
        .unwrap();
        root
    }

    #[test]
    fn live_observation_draws_under_the_live_banner_with_source_and_age() {
        let root = live_snapshot("live", Duration::from_secs(5));
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        for tab in LedgerTab::ALL {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "LIVE"), "{tab:?} lost the banner");
            assert!(!shows(&texts, "PAPER"), "{tab:?} shows a paper label");
            assert!(!shows(&texts, "fictional"), "{tab:?}");
            assert!(shows(&texts, "1 of 1 sources loaded"), "{tab:?}");
            assert!(!shows(&texts, "PROBLEM"), "{tab:?}: {texts:?}");
            assert!(!shows(&texts, "STALE"), "{tab:?}: {texts:?}");
        }

        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        for expected in ["USD", "1,275.75", "25.00", "1,250.75", "coinbase-spot"] {
            assert!(shows(&balances, expected), "balances miss {expected}");
        }
        assert!(shows(&balances, "pauli view-only observation"));
        assert!(shows(&balances, "Age"));

        let positions = painted(&ctx, &mut app, LedgerTab::Positions);
        for expected in ["BTC", "0.015", "0.000", "ETH", "0.30", "0.05", "0.25"] {
            assert!(shows(&positions, expected), "positions miss {expected}");
        }

        // An observation has no orders, and the views say so instead of
        // reporting that there are none.
        for tab in [LedgerTab::Holds, LedgerTab::Orders] {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "are not available from"), "{tab:?}");
            assert!(shows(&texts, "wallet totals only"), "{tab:?}");
            assert!(!shows(&texts, "recorded by the loaded sources"), "{tab:?}");
        }
        let fills = painted(&ctx, &mut app, LedgerTab::Fills);
        assert!(shows(&fills, "Fills are not available"));
        assert!(shows(&fills, "started with --history"), "{fills:?}");

        let sources = painted(&ctx, &mut app, LedgerTab::Sources);
        assert!(shows(&sources, "5 wallets observed"));
        assert!(shows(&sources, "sha256:11e594f48195"));

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Add live marks, read `age` ago, to a live snapshot. They are the
    /// fixture's fictional prices unless `edit` changes them.
    fn add_live_marks(root: &Path, age: Duration, edit: impl FnOnce(&mut serde_json::Value)) {
        use sha2::{Digest, Sha256};

        let text = std::fs::read_to_string(observation_fixture().join("pauli/coinbase-marks.json"))
            .unwrap();
        let mut body = serde_json::from_str::<serde_json::Value>(&text).unwrap()["body"].clone();
        let end = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .saturating_sub(age)
            .as_millis() as u64;
        body["environment"] = "live".into();
        body["observed_start_ms"] = (end - 300).into();
        body["observed_end_ms"] = end.into();
        for mark in body["marks"].as_array_mut().unwrap() {
            mark["venue_time_ms"] = (end - 250).into();
            mark["requested_at_ms"] = (end - 200).into();
            mark["received_at_ms"] = (end - 100).into();
        }
        edit(&mut body);
        let document = serde_json::json!({
            "schema": "pauli.desk-marks.v1",
            "body_sha256": format!("{:x}", Sha256::digest(serde_json::to_vec(&body).unwrap())),
            "body": body,
        });
        std::fs::write(
            root.join("pauli/coinbase-marks.json"),
            serde_json::to_vec_pretty(&document).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn live_marks_draw_on_their_own_tab_with_source_and_age() {
        let root = live_snapshot("marks", Duration::from_secs(5));
        add_live_marks(&root, Duration::from_secs(5), |body| {
            // Shapes from a real read: the venue drops trailing zeros.
            body["marks"][0]["bid"] = "49280.79".into();
            body["marks"][0]["ask"] = "49280.8".into();
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        for tab in LedgerTab::ALL {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "LIVE"), "{tab:?} lost the banner");
            assert!(shows(&texts, "2 of 2 sources loaded"), "{tab:?}");
            assert!(!shows(&texts, "PROBLEM"), "{tab:?}: {texts:?}");
            assert!(!shows(&texts, "STALE"), "{tab:?}: {texts:?}");
            assert!(!shows(&texts, "fictional"), "{tab:?}");
        }

        let marks = painted(&ctx, &mut app, LedgerTab::Marks);
        for expected in [
            "BTC-USD",
            "49,280.79",
            "49,280.80",
            "ETH-USD",
            "4,000.00",
            "4,000.01",
            "SOL-USD",
            "200.01",
            "pauli public marks",
            "Age",
            "Reference prices, not execution prices",
        ] {
            assert!(shows(&marks, expected), "marks miss {expected}: {marks:?}");
        }
        assert!(!shows(&marks, "No price for"));

        // Marks record no account. They add no row elsewhere, and the
        // order views do not blame them for the missing orders.
        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        assert!(!shows(&balances, "49,280"));
        for tab in [LedgerTab::Holds, LedgerTab::Orders] {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "are not available from #0"), "{tab:?}");
            assert!(!shows(&texts, "are not available from #1"), "{tab:?}");
        }
        let sources = painted(&ctx, &mut app, LedgerTab::Sources);
        assert!(shows(&sources, "3 products asked for"));
        assert!(shows(&sources, "public market data"));

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_and_missing_marks_are_stated_on_the_marks_tab() {
        let root = live_snapshot("marks-stale", Duration::from_secs(5));
        add_live_marks(&root, Duration::from_secs(600), |body| {
            body["marks"].as_array_mut().unwrap().remove(0);
            body["unavailable"] = serde_json::json!([
                {"product": "BTC-USD", "reason": "public book request failed"},
            ]);
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let marks = painted(&ctx, &mut app, LedgerTab::Marks);
        assert!(shows(&marks, "STALE"), "{marks:?}");
        assert!(shows(
            &marks,
            "No price for BTC-USD: public book request failed"
        ));
        assert!(shows(&marks, "ETH-USD"));
        assert!(!shows(&marks, "100,000"), "a missing price is shown");

        // Fresh balances are not called stale because the marks are.
        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        assert!(!shows(&balances, "STALE"), "{balances:?}");

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_snapshot_without_marks_says_so_and_fixture_marks_stay_paper() {
        let root = live_snapshot("marks-none", Duration::from_secs(5));
        let (ctx, mut bare) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));
        let marks = painted(&ctx, &mut bare, LedgerTab::Marks);
        assert!(shows(&marks, "No marks in this snapshot"));
        assert!(shows(&marks, "--marks"));
        bare.shutdown();
        std::fs::remove_dir_all(root).unwrap();

        let (ctx, mut paper) = app(observation_fixture(), Environment::Paper);
        let marks = painted(&ctx, &mut paper, LedgerTab::Marks);
        assert!(shows(&marks, "PAPER"));
        assert!(shows(&marks, "100,000.00"));
        assert!(shows(&marks, "100,000.01"));
        assert!(shows(&marks, "pauli fixture marks (fictional)"));
        paper.shutdown();

        let (ctx, mut live) = app(observation_fixture(), Environment::Live);
        let marks = painted(&ctx, &mut live, LedgerTab::Marks);
        assert!(shows(&marks, "PROBLEM"));
        assert!(!shows(&marks, "100,000"));
        live.shutdown();
    }

    #[test]
    fn long_venue_decimals_are_cut_with_a_mark_and_never_run_out_of_the_cell() {
        let root = live_snapshot_with("long-decimals", Duration::from_secs(5), |body| {
            let usd = &mut body["cash"][0];
            usd["available"] = "75.379656319150512".into();
            usd["held"] = "0.000000000000000000".into();
            usd["total"] = "75.379656319150512".into();
            let eth = &mut body["positions"][1];
            eth["available"] = "0.123456789012345678".into();
            eth["held"] = "0".into();
            eth["total"] = "0.123456789012345678".into();
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        assert!(!shows(&balances, "PROBLEM"), "{balances:?}");
        assert!(shows(&balances, "75.37\u{2026}"), "{balances:?}");
        assert!(shows(&balances, "0.00"));
        assert!(!shows(&balances, "75.379"), "a cell shows uncut digits");
        assert!(!shows(&balances, "0.000"), "zero held is padded out");
        assert!(shows(&balances, "more digits than shown"));

        let positions = painted(&ctx, &mut app, LedgerTab::Positions);
        assert!(shows(&positions, "0.12345678\u{2026}"), "{positions:?}");
        assert!(!shows(&positions, "0.123456789"));
        assert!(shows(&positions, "0.015"));
        assert!(shows(&positions, "more digits than shown"));

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn amounts_that_fit_carry_no_mark_and_no_note() {
        let (ctx, mut app) = app(observation_fixture(), Environment::Paper);
        for tab in [LedgerTab::Balances, LedgerTab::Positions] {
            let texts = painted(&ctx, &mut app, tab);
            assert!(!shows(&texts, "\u{2026}"), "{tab:?}: {texts:?}");
            assert!(!shows(&texts, "more digits than shown"), "{tab:?}");
        }
        app.shutdown();
    }

    #[test]
    fn an_old_live_observation_is_marked_stale_on_every_data_view() {
        let root = live_snapshot("stale", Duration::from_secs(600));
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        for tab in [
            LedgerTab::Balances,
            LedgerTab::Positions,
            LedgerTab::Sources,
        ] {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "STALE"), "{tab:?} hides a stale observation");
            assert!(shows(&texts, "10m"), "{tab:?}");
        }

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pauli_fixture_is_drawn_as_fictional_paper_data_and_never_as_live() {
        let (ctx, mut paper) = app(observation_fixture(), Environment::Paper);
        let balances = painted(&ctx, &mut paper, LedgerTab::Balances);
        assert!(shows(&balances, "PAPER"));
        assert!(shows(&balances, "1,275.75"));
        assert!(shows(&balances, "pauli fixture observation (fictional)"));
        paper.shutdown();

        let (ctx, mut live) = app(observation_fixture(), Environment::Live);
        for tab in LedgerTab::ALL {
            let texts = painted(&ctx, &mut live, tab);
            assert!(shows(&texts, "PROBLEM"), "{tab:?}");
            assert!(!shows(&texts, "1,275.75"), "{tab:?}");
        }
        live.shutdown();
    }

    #[test]
    fn missing_snapshot_is_stated_on_every_tab() {
        let root = fixture().join("no-such-snapshot");
        let (ctx, mut app) = app(root, Environment::Paper);

        for tab in LedgerTab::ALL {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "PROBLEM"), "{tab:?}");
            assert!(shows(&texts, "missing"), "{tab:?}");
        }

        app.shutdown();
    }

    /// Add a live exposure summary, assessed `age` ago, to a live snapshot.
    /// It holds riskrt's fictional fixture numbers unless `edit` changes
    /// them.
    fn add_live_exposure(root: &Path, age: Duration, edit: impl FnOnce(&mut serde_json::Value)) {
        use sha2::{Digest, Sha256};

        let text =
            std::fs::read_to_string(observation_fixture().join("riskrt/crypto-exposure.json"))
                .unwrap();
        let mut body = serde_json::from_str::<serde_json::Value>(&text).unwrap()["body"].clone();
        let end = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .saturating_sub(age)
            .as_millis() as u64;
        let evidence = end - 1_150;
        body["environment"] = "live".into();
        body["assessed_at_ms"] = end.into();
        body["evidence_as_of_ms"] = evidence.into();
        body["inputs"]["balances"]["observed_start_ms"] = evidence.into();
        body["inputs"]["balances"]["observed_end_ms"] = (evidence + 750).into();
        body["inputs"]["marks"]["observed_start_ms"] = (evidence + 850).into();
        body["inputs"]["marks"]["observed_end_ms"] = end.into();
        for asset in body["assets"].as_array_mut().unwrap() {
            asset["as_of_ms"] = evidence.into();
        }
        edit(&mut body);
        let document = serde_json::json!({
            "schema": "riskrt.desk-exposure.v1",
            "body_sha256": format!("{:x}", Sha256::digest(serde_json::to_vec(&body).unwrap())),
            "body": body,
        });
        std::fs::create_dir_all(root.join("riskrt")).unwrap();
        std::fs::write(
            root.join("riskrt/crypto-exposure.json"),
            serde_json::to_vec_pretty(&document).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn the_risk_tab_draws_riskrts_numbers_with_source_and_age() {
        let (ctx, mut paper) = app(observation_fixture(), Environment::Paper);
        let risk = painted(&ctx, &mut paper, LedgerTab::Risk);
        for expected in [
            "PAPER",
            "The desk computes none of it",
            "BTC-USD",
            "0.01500000",
            "100,000.01",
            "1,500.01",
            "2,000.00",
            "75.01%",
            "55.56%",
            "ETH-USD",
            "120.01%",
            "LIMIT BREACHED: ETH-USD is 200.01 USD over its limit of 1,000.00 USD.",
            "SOL-USD",
            "Gross",
            "2,700.02",
            "5,000.00",
            "54.01%",
            "riskrt fixture exposure (fictional)",
            "Age",
        ] {
            assert!(shows(&risk, expected), "risk misses {expected}: {risk:?}");
        }
        assert!(!shows(&risk, "UNKNOWN"));
        assert!(!shows(&risk, "Not part of any number"));

        // riskrt's numbers appear on the Risk tab only.
        let positions = painted(&ctx, &mut paper, LedgerTab::Positions);
        assert!(!shows(&positions, "1,500.01"));
        paper.shutdown();

        // Fictional exposure is never drawn in a live window.
        let (ctx, mut live) = app(observation_fixture(), Environment::Live);
        let risk = painted(&ctx, &mut live, LedgerTab::Risk);
        assert!(shows(&risk, "PROBLEM"));
        assert!(shows(&risk, "No exposure summary in this snapshot"));
        assert!(!shows(&risk, "1,500.01"));
        assert!(!shows(&risk, "2,700.02"));
        live.shutdown();
    }

    #[test]
    fn unknown_products_and_wallets_outside_are_stated_on_the_risk_tab() {
        let root = live_snapshot("risk-unknown", Duration::from_secs(5));
        add_live_exposure(&root, Duration::from_secs(5), |body| {
            body["assets"][2] = serde_json::json!({
                "status": "unknown",
                "product": "SOL-USD",
                "limit_usd": "500.00",
                "reason": "pauli has no SOL-USD price: public book request failed",
            });
            body["assets"][0]["concentration_bps"] = serde_json::Value::Null;
            body["assets"][1]["concentration_bps"] = serde_json::Value::Null;
            body["gross"] = serde_json::json!({
                "status": "unknown",
                "limit_usd": "5000.00",
                "reason": "1 of 3 covered products could not be measured",
            });
            body["outside"] = serde_json::json!([
                {"currency": "CLV", "reason": "wallet unreadable"},
                {"currency": "GRT", "reason": "not modelled by riskrt"},
            ]);
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let risk = painted(&ctx, &mut app, LedgerTab::Risk);
        for expected in [
            "LIVE",
            "SOL-USD is UNKNOWN, not zero: pauli has no SOL-USD price: public book request failed.",
            "No total is stated: 1 of 3 covered products could not be measured.",
            "Not part of any number below: CLV (wallet unreadable), GRT (not modelled by riskrt).",
            "unknown",
            "1,500.01",
            "500.00",
            "riskrt exposure summary",
        ] {
            assert!(shows(&risk, expected), "risk misses {expected}: {risk:?}");
        }
        // No share and no total beside an unknown product.
        assert!(!shows(&risk, "55.56%"));
        assert!(!shows(&risk, "2,700.02"));
        assert!(!shows(&risk, "STALE"), "{risk:?}");
        assert!(!shows(&risk, "fictional"));
        assert!(!shows(&risk, "PROBLEM"), "{risk:?}");

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_exposure_is_marked_stale_and_a_snapshot_without_one_says_so() {
        let root = live_snapshot("risk-stale", Duration::from_secs(5));
        add_live_exposure(&root, Duration::from_secs(600), |_| {});
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let risk = painted(&ctx, &mut app, LedgerTab::Risk);
        assert!(shows(&risk, "STALE"), "{risk:?}");
        assert!(shows(&risk, "1,500.01"));

        // Fresh balances are not called stale because the exposure is.
        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        assert!(!shows(&balances, "STALE"), "{balances:?}");
        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();

        let root = live_snapshot("risk-none", Duration::from_secs(5));
        let (ctx, mut bare) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));
        let risk = painted(&ctx, &mut bare, LedgerTab::Risk);
        assert!(shows(&risk, "No exposure summary in this snapshot"));
        assert!(shows(&risk, "desk_exposure"));
        bare.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_not_ready_wallet_with_amounts_is_a_flagged_row_and_not_an_alert() {
        let hash = "cd".repeat(32);
        let root = live_snapshot_with("not-ready", Duration::from_secs(5), |body| {
            body["unreadable_accounts"] = serde_json::json!([
                {
                    "currency": "CLV",
                    "account_hash": hash,
                    "reason": "account is not ready",
                    "available": "12.5",
                    "held": "0",
                    "total": "12.5",
                },
                {"currency": "DNT", "account_hash": hash, "reason": "account is not ready"},
            ]);
            let observed = body["accounts_observed"].as_u64().unwrap();
            body["accounts_observed"] = (observed + 2).into();
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let positions = painted(&ctx, &mut app, LedgerTab::Positions);
        for expected in [
            "LIVE",
            "Not ready to trade at the venue: CLV.",
            "CLV",
            "12.50000000",
            // The wallet without amounts is still an alert, on every tab.
            "pauli could not read the DNT wallet",
        ] {
            assert!(
                shows(&positions, expected),
                "positions misses {expected}: {positions:?}"
            );
        }
        // The one with amounts is shown, so nothing says it is hidden.
        assert!(!shows(&positions, "could not read the CLV wallet"));

        // It is a position only: no cash row and no risk line.
        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        assert!(!shows(&balances, "12.50"), "{balances:?}");
        assert!(!shows(&balances, "Not ready to trade"));

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_coin_riskrt_measures_in_a_finer_tick_draws_with_its_exact_price() {
        let root = live_snapshot("risk-fine-tick", Duration::from_secs(5));
        add_live_marks(&root, Duration::from_secs(5), |_| {});
        // riskrt's own line for 1000.5 ADA, with the shares and the gross
        // it writes beside it.
        add_live_exposure(&root, Duration::from_secs(5), |body| {
            let as_of = body["evidence_as_of_ms"].clone();
            body["assets"][0]["concentration_bps"] = 4868.into();
            body["assets"][1]["concentration_bps"] = 3895.into();
            body["assets"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "status": "measured",
                    "product": "ADA-USD",
                    "total": "1000.5",
                    "available": "1000.5",
                    "position_lots": 100_050_000_000_u64,
                    "bid": "0.3812",
                    "ask": "0.38125",
                    "mark_ticks": 381_250,
                    "price_scale": 6,
                    "as_of_ms": as_of,
                    "marked_usd": "381.45",
                    "limit_usd": "500.00",
                    "utilization_bps": 7629,
                    "headroom_usd": "118.55",
                    "excess_usd": "0.00",
                    "breached": false,
                    "concentration_bps": 1238,
                }));
            body["gross"] = serde_json::json!({
                "status": "measured",
                "marked_usd": "3081.47",
                "limit_usd": "5000.00",
                "utilization_bps": 6163,
                "headroom_usd": "1918.53",
                "excess_usd": "0.00",
                "breached": false,
            });
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let risk = painted(&ctx, &mut app, LedgerTab::Risk);
        for expected in [
            "LIVE",
            "3 of 3 sources loaded",
            "ADA-USD",
            "0.38125",
            "381.45",
            "76.29%",
            "12.38%",
            "3,081.47",
            "1,500.01",
        ] {
            assert!(shows(&risk, expected), "risk misses {expected}: {risk:?}");
        }
        for unwanted in ["PROBLEM", "STALE", "UNKNOWN"] {
            assert!(!shows(&risk, unwanted), "{risk:?}");
        }

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    /// The section riskrt adds to the fixture summary when it is asked for
    /// the portfolio value: its own output for the fixture evidence.
    fn riskrt_value() -> serde_json::Value {
        serde_json::json!({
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
    fn riskrts_worth_is_drawn_on_the_risk_tab_with_source_and_age() {
        let root = live_snapshot("risk-worth", Duration::from_secs(5));
        add_live_marks(&root, Duration::from_secs(5), |_| {});
        add_live_exposure(&root, Duration::from_secs(5), |body| {
            body["portfolio"] = riskrt_value();
        });
        let (ctx, mut live) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let risk = painted(&ctx, &mut live, LedgerTab::Risk);
        for expected in [
            "LIVE",
            "Worth at the bid: 3,975.75 USD",
            "riskrt/crypto-exposure.json",
            "Holdings 2,700.00 USD (BTC-USD 1,500.00, ETH-USD 1,200.00, SOL-USD 0.00), \
             cash 1,275.75 USD.",
            "so it is below the exposure.",
            // The exposure is still there, priced at the ask.
            "2,700.02",
            "1,500.01",
        ] {
            assert!(shows(&risk, expected), "risk misses {expected}: {risk:?}");
        }
        for unwanted in ["PROBLEM", "STALE", "No worth is stated", "in no amount"] {
            assert!(!shows(&risk, unwanted), "{risk:?}");
        }

        // riskrt's worth appears on the Risk tab only.
        for tab in [LedgerTab::Balances, LedgerTab::Positions] {
            let other = painted(&ctx, &mut live, tab);
            assert!(!shows(&other, "3,975.75"), "{other:?}");
            assert!(!shows(&other, "Worth"), "{other:?}");
        }
        live.shutdown();

        // A value riskrt could not state is said to be unknown, with its
        // reason, and wallets left out of a stated one are counted.
        add_live_exposure(&root, Duration::from_secs(5), |body| {
            body["portfolio"] = serde_json::json!({
                "status": "unknown",
                "reason": "cash is held in EUR, not USD",
            });
        });
        let (ctx, mut unknown) =
            app_with(root.clone(), Environment::Live, Duration::from_secs(120));
        let risk = painted(&ctx, &mut unknown, LedgerTab::Risk);
        assert!(
            shows(&risk, "No worth is stated: cash is held in EUR, not USD."),
            "{risk:?}"
        );
        assert!(!shows(&risk, "Worth at the bid"), "{risk:?}");
        assert!(shows(&risk, "2,700.02"));
        unknown.shutdown();

        add_live_exposure(&root, Duration::from_secs(5), |body| {
            body["portfolio"] = riskrt_value();
            body["portfolio"]["unvalued_wallets"] = 2.into();
            body["outside"] = serde_json::json!([
                {"currency": "DOGE", "reason": "not modelled by riskrt"},
                {"currency": "USDC", "reason": "not modelled by riskrt"},
            ]);
        });
        let (ctx, mut outside) =
            app_with(root.clone(), Environment::Live, Duration::from_secs(120));
        let risk = painted(&ctx, &mut outside, LedgerTab::Risk);
        assert!(
            shows(&risk, "2 wallets outside are in no amount."),
            "{risk:?}"
        );
        outside.shutdown();

        // An old summary's worth is marked stale like its rows.
        add_live_exposure(&root, Duration::from_secs(600), |body| {
            body["portfolio"] = riskrt_value();
        });
        let (ctx, mut old) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));
        let risk = painted(&ctx, &mut old, LedgerTab::Risk);
        let worth = risk
            .iter()
            .find(|text| text.contains("riskrt/crypto-exposure.json,"))
            .unwrap_or_else(|| panic!("no source beside the worth: {risk:?}"));
        assert!(worth.contains("STALE"), "{worth}");
        old.shutdown();
        std::fs::remove_dir_all(root).unwrap();

        // A summary that carries no value draws no worth line.
        let (ctx, mut paper) = app(observation_fixture(), Environment::Paper);
        let risk = painted(&ctx, &mut paper, LedgerTab::Risk);
        assert!(shows(&risk, "2,700.02"));
        assert!(!shows(&risk, "Worth"), "{risk:?}");
        paper.shutdown();
    }

    #[test]
    fn cash_at_par_is_drawn_as_the_limits_files_own_price() {
        // riskrt's output when its limits file counts USDC as cash and the
        // account holds 350.019 USDC beside one more wallet outside.
        let root = live_snapshot("risk-par", Duration::from_secs(5));
        add_live_marks(&root, Duration::from_secs(5), |_| {});
        add_live_exposure(&root, Duration::from_secs(5), |body| {
            body["portfolio"] = riskrt_value();
            body["portfolio"]["par_cash"] = serde_json::json!([
                {"currency": "USDC", "total": "350.019", "value_usd": "350.01"},
            ]);
            body["portfolio"]["par_cash_usd"] = "350.01".into();
            body["portfolio"]["net_usd"] = "4325.76".into();
            body["portfolio"]["unvalued_wallets"] = 1.into();
            body["outside"] = serde_json::json!([
                {"currency": "DOGE", "reason": "not modelled by riskrt"},
                {"currency": "USDC", "reason": "not modelled by riskrt"},
            ]);
        });
        let (ctx, mut live) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let risk = painted(&ctx, &mut live, LedgerTab::Risk);
        for expected in [
            "Worth at the bid: 4,325.76 USD",
            "Holdings 2,700.00 USD (BTC-USD 1,500.00, ETH-USD 1,200.00, SOL-USD 0.00), \
             cash 1,275.75 USD, cash at par 350.01 USD (USDC 350.01, counted at one dollar \
             each by the limits file, with no price behind it).",
            // Only the wallet that is not counted at par is left out.
            "1 wallet outside is in no amount.",
            // It is no exposure. USDC is still named as outside the table.
            "USDC (not modelled by riskrt)",
            "2,700.02",
        ] {
            assert!(shows(&risk, expected), "risk misses {expected}: {risk:?}");
        }
        for unwanted in ["PROBLEM", "STALE", "No worth is stated"] {
            assert!(!shows(&risk, unwanted), "{risk:?}");
        }
        live.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Add pauli's order and fill history, read `age` ago, to a live
    /// snapshot. The rows are the fixture's fictional ones, moved so they
    /// are as old at that read as they are in the fixture. The trade time
    /// text is left as written.
    fn add_live_history(root: &Path, age: Duration, edit: impl FnOnce(&mut serde_json::Value)) {
        use sha2::{Digest, Sha256};

        let text =
            std::fs::read_to_string(observation_fixture().join("pauli/coinbase-history.json"))
                .unwrap();
        let mut body = serde_json::from_str::<serde_json::Value>(&text).unwrap()["body"].clone();
        let end = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .saturating_sub(age)
            .as_millis() as u64;
        let was_end = body["observed_end_ms"].as_u64().unwrap();
        let moved = |value: &serde_json::Value| end - (was_end - value.as_u64().unwrap());
        body["environment"] = "live".into();
        for field in ["observed_start_ms", "observed_end_ms", "fills_from_ms"] {
            body[field] = moved(&body[field]).into();
        }
        for fill in body["fills"].as_array_mut().unwrap() {
            fill["trade_time_ms"] = moved(&fill["trade_time_ms"]).into();
        }
        edit(&mut body);
        let document = serde_json::json!({
            "schema": "pauli.desk-history.v1",
            "body_sha256": format!("{:x}", Sha256::digest(serde_json::to_vec(&body).unwrap())),
            "body": body,
        });
        std::fs::write(
            root.join("pauli/coinbase-history.json"),
            serde_json::to_vec_pretty(&document).unwrap(),
        )
        .unwrap();
    }

    /// Where a piece of text first appears among everything painted.
    fn first(texts: &[String], needle: &str) -> usize {
        texts
            .iter()
            .position(|text| text.contains(needle))
            .unwrap_or_else(|| panic!("{needle} is not shown: {texts:?}"))
    }

    #[test]
    fn live_venue_orders_and_fills_draw_on_their_tabs_with_source_and_age() {
        let root = live_snapshot("history", Duration::from_secs(5));
        add_live_history(&root, Duration::from_secs(5), |_| {});
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        for tab in LedgerTab::ALL {
            let texts = painted(&ctx, &mut app, tab);
            assert!(shows(&texts, "LIVE"), "{tab:?} lost the banner");
            assert!(!shows(&texts, "PAPER"), "{tab:?} shows a paper label");
            assert!(shows(&texts, "2 of 2 sources loaded"), "{tab:?}");
            for unwanted in ["PROBLEM", "ALERT", "STALE", "fictional"] {
                assert!(!shows(&texts, unwanted), "{tab:?}: {texts:?}");
            }
        }

        let orders = painted(&ctx, &mut app, LedgerTab::Orders);
        for expected in [
            "Open orders at the venue",
            "no price, size or time",
            "BTC-USD (1 open of 3 orders)",
            "SOL-USD (0 open of 0 orders)",
            "Orders in other products are not covered",
            "OPEN",
            "BUY",
            "0.00100000",
            "1335545dd08e",
            "1cdb76ed382d",
            "pauli venue history",
            "Age",
        ] {
            assert!(
                shows(&orders, expected),
                "orders miss {expected}: {orders:?}"
            );
        }
        // The venue's own list answers for working orders, so the tab no
        // longer says the balances carry none. Only the short hash shows.
        assert!(!shows(&orders, "are not available from"), "{orders:?}");
        assert!(!shows(&orders, "1335545dd08e7"), "{orders:?}");

        let fills = painted(&ctx, &mut app, LedgerTab::Fills);
        for expected in [
            "Fills the venue reported",
            "No value, position or P&L",
            "BTC-USD (2 of 3 fills listed)",
            "ETH-USD (1 of 1 fills listed)",
            "the fills of the 7d 0h before its read",
            "2026-12-26T15:58:00.125Z",
            "2026-12-25T12:00:00.123456Z",
            "BTC 0.00100000",
            "BTC 0.00050000",
            "USD 25.00",
            "99,950.00",
            "99,000.00",
            "4,000.00",
            "0.5997",
            "0.1500",
            "1d 4h",
            "2d 6h",
            "pauli venue history",
            "Ago is the time since the trade",
        ] {
            assert!(shows(&fills, expected), "fills miss {expected}: {fills:?}");
        }
        assert!(!shows(&fills, "Fills are not available"), "{fills:?}");
        // Newest first.
        assert!(first(&fills, "99,950.00") < first(&fills, "4,000.00"));
        assert!(first(&fills, "4,000.00") < first(&fills, "99,000.00"));

        // No source publishes per-order holds, and Holds still says so
        // about the balances, never about the history.
        let holds = painted(&ctx, &mut app, LedgerTab::Holds);
        assert!(shows(&holds, "are not available from #0"), "{holds:?}");
        assert!(!shows(&holds, "are not available from #1"), "{holds:?}");
        // A fill adds no balance, position or risk row.
        for tab in [LedgerTab::Balances, LedgerTab::Positions, LedgerTab::Risk] {
            let texts = painted(&ctx, &mut app, tab);
            assert!(!shows(&texts, "99,950"), "{tab:?}: {texts:?}");
        }
        let sources = painted(&ctx, &mut app, LedgerTab::Sources);
        assert!(shows(&sources, "Open orders: 1. Fills listed: 3 of 4 seen"));

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_history_and_products_pauli_could_not_read_are_stated_on_both_tabs() {
        let root = live_snapshot("history-stale", Duration::from_secs(5));
        add_live_history(&root, Duration::from_secs(600), |body| {
            body["products"].as_array_mut().unwrap().pop();
            body["unavailable"] = serde_json::json!([
                {"product": "SOL-USD", "reason": "history returned HTTP 503"},
            ]);
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        for tab in [LedgerTab::Orders, LedgerTab::Fills] {
            let texts = painted(&ctx, &mut app, tab);
            assert!(!shows(&texts, "PROBLEM"), "{tab:?}: {texts:?}");
            assert!(shows(&texts, "STALE"), "{tab:?} hides stale history");
            assert!(shows(&texts, "10m"), "{tab:?}: {texts:?}");
            assert!(
                shows(&texts, "No history for SOL-USD: history returned HTTP 503"),
                "{tab:?}: {texts:?}"
            );
            assert!(!shows(&texts, "SOL-USD ("), "{tab:?} calls SOL covered");
        }
        // Fresh balances are not called stale because the history is.
        let balances = painted(&ctx, &mut app, LedgerTab::Balances);
        assert!(!shows(&balances, "STALE"), "{balances:?}");

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn history_without_rows_says_none_for_the_products_covered() {
        let root = live_snapshot("history-empty", Duration::from_secs(5));
        add_live_history(&root, Duration::from_secs(5), |body| {
            body["open_orders"] = serde_json::json!([]);
            body["fills"] = serde_json::json!([]);
            for product in body["products"].as_array_mut().unwrap() {
                product["open_orders"] = 0.into();
                product["fills_listed"] = 0.into();
            }
        });
        let (ctx, mut app) = app_with(root.clone(), Environment::Live, Duration::from_secs(120));

        let orders = painted(&ctx, &mut app, LedgerTab::Orders);
        assert!(!shows(&orders, "PROBLEM"), "{orders:?}");
        assert!(shows(
            &orders,
            "No open orders at the venue in the products covered"
        ));
        assert!(shows(&orders, "BTC-USD (0 open of 3 orders)"), "{orders:?}");
        assert!(!shows(&orders, "are not available from"), "{orders:?}");

        let fills = painted(&ctx, &mut app, LedgerTab::Fills);
        assert!(shows(&fills, "No fills listed in the products covered"));
        assert!(shows(&fills, "BTC-USD (0 of 3 fills listed)"), "{fills:?}");
        assert!(shows(&fills, "counted, not listed"), "{fills:?}");

        app.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fixture_history_is_drawn_as_fictional_paper_rows_and_never_as_live() {
        let (ctx, mut paper) = app(observation_fixture(), Environment::Paper);
        let orders = painted(&ctx, &mut paper, LedgerTab::Orders);
        for expected in [
            "PAPER",
            "pauli fixture history (fictional)",
            "OPEN",
            "1335545dd08e",
        ] {
            assert!(
                shows(&orders, expected),
                "orders miss {expected}: {orders:?}"
            );
        }
        assert!(!shows(&orders, "LIVE"));
        let fills = painted(&ctx, &mut paper, LedgerTab::Fills);
        for expected in [
            "PAPER",
            "pauli fixture history (fictional)",
            "99,950.00",
            "USD 25.00",
        ] {
            assert!(shows(&fills, expected), "fills miss {expected}: {fills:?}");
        }
        paper.shutdown();

        let (ctx, mut live) = app(observation_fixture(), Environment::Live);
        for tab in [LedgerTab::Orders, LedgerTab::Fills] {
            let texts = painted(&ctx, &mut live, tab);
            assert!(shows(&texts, "PROBLEM"), "{tab:?}");
            for hidden in ["99,950", "1335545dd08e", "OPEN"] {
                assert!(!shows(&texts, hidden), "{tab:?} shows {hidden}");
            }
        }
        live.shutdown();
    }

    #[test]
    fn a_tab_keeps_its_own_column_widths_whatever_was_opened_first() {
        let left = |texts: &[(String, f32)], header: &str| {
            texts
                .iter()
                .find(|(text, _)| text == header)
                .map(|(_, x)| *x)
                .unwrap_or_else(|| panic!("no {header} header: {texts:?}"))
        };

        // Positions opened first lays its columns out as written.
        let (ctx, mut first) = app(observation_fixture(), Environment::Paper);
        let alone = painted_at(&ctx, &mut first, LedgerTab::Positions);
        first.shutdown();

        // Opened after Balances, which has as many columns but other
        // widths, it must look the same.
        let (ctx, mut second) = app(observation_fixture(), Environment::Paper);
        let balances = painted_at(&ctx, &mut second, LedgerTab::Balances);
        let after = painted_at(&ctx, &mut second, LedgerTab::Positions);
        second.shutdown();

        for header in ["Product", "Total", "Held", "Available", "Source", "Age"] {
            assert_eq!(left(&alone, header), left(&after, header), "{header}");
        }
        // The two tabs really do differ, so the check above means something.
        assert_ne!(left(&balances, "Total"), left(&alone, "Total"));
    }
}
