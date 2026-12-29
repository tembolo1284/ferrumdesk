//! A snapshot directory: a copy of recorded state that is safe to read.
//!
//! riskrt's read-only inspection takes a shared file lock, and a writer that
//! finds any lock on its journal fails. Reading the files that pauli or
//! riskrt write to could therefore break a run. The desk only reads a
//! directory that carries a marker file saying it is a copy.
//!
//! The marker is one line: `ferrumdesk-snapshot-v1 paper` or
//! `ferrumdesk-snapshot-v1 live`. Its environment must match the mode the
//! desk was started in, and each artifact's own environment must match too.
//!
//! Two kinds of artifact are read. A file that starts with riskrt's paper
//! journal magic is a journal copy. A `.json` file is a sealed file from
//! pauli (an observation of balances, public marks, or the venue's open
//! orders and recent fills) or from riskrt (an exposure summary). Each is
//! published whole by renaming it into place.
//! Names that start with a dot are skipped, so a file still being staged is
//! never read.

use crate::model::{Environment, LedgerFrame, Section};
use crate::pauli;
use crate::pauli_history;
use crate::riskrt;
use crate::source::LedgerSource;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const MARKER_FILE: &str = "DESK_SNAPSHOT";
pub const MARKER_PREFIX: &str = "ferrumdesk-snapshot-v1";

const MAX_MARKER_BYTES: u64 = 256;
const MAX_DEPTH: usize = 4;
const MAX_ENTRIES: usize = 4096;
const MAX_SOURCES: usize = 64;
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct SnapshotDir {
    root: PathBuf,
    environment: Environment,
}

impl SnapshotDir {
    pub fn new(root: impl Into<PathBuf>, environment: Environment) -> Self {
        Self {
            root: root.into(),
            environment,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl LedgerSource for SnapshotDir {
    fn environment(&self) -> Environment {
        self.environment
    }

    fn label(&self) -> String {
        format!("snapshot {}", self.root.display())
    }

    fn read(&self, now: SystemTime) -> LedgerFrame {
        let mut frame = LedgerFrame::empty(self.environment, now);

        if let Err(problem) = check_marker(&self.root, self.environment) {
            frame.problems.push(problem);
            return frame;
        }

        let mut files = Vec::new();
        let mut visited = 0;
        if let Err(problem) = walk(&self.root, 0, &mut visited, &mut files) {
            frame.problems.push(problem);
        }
        files.sort();

        for path in files {
            let journal = probe(&path).filter(|(magic, _)| magic == riskrt::MAGIC);
            let observation = path
                .extension()
                .is_some_and(|extension| extension == pauli::EXTENSION);
            if journal.is_none() && !observation {
                continue;
            }
            if frame.sources.len() == MAX_SOURCES {
                frame.problems.push(format!(
                    "more than {MAX_SOURCES} ledger artifacts, the rest are not shown"
                ));
                break;
            }
            match journal {
                Some((_, modified)) => riskrt::load(&path, modified, &mut frame),
                None => pauli::load(&path, &mut frame),
            }
        }

        if frame.sources.is_empty() {
            frame
                .problems
                .push("no ledger artifacts in this snapshot".to_owned());
        }
        pauli_history::check_portfolios(&mut frame);

        frame.fills = Section::Unavailable(
            match self.environment {
                Environment::Paper => "riskrt does not expose paper fills to read-only inspection",
                Environment::Live => {
                    "this snapshot holds no order and fill history. \
                     pauli publishes it when its observation is started with --history"
                }
            }
            .to_owned(),
        );

        frame
    }
}

fn check_marker(root: &Path, expected: Environment) -> Result<(), String> {
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(format!("{} is not a directory", root.display())),
        Err(_) => return Err(format!("snapshot directory {} is missing", root.display())),
    }

    let path = root.join(MARKER_FILE);
    let is_file = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file());
    if !is_file {
        return Err(format!(
            "{} has no {MARKER_FILE} marker. The desk reads copies only, \
             never a directory that pauli or riskrt write to.",
            root.display()
        ));
    }

    let mut text = String::new();
    let read = File::open(&path).and_then(|file| {
        file.take(MAX_MARKER_BYTES + 1)
            .read_to_string(&mut text)
            .map(|_| ())
    });
    if read.is_err() || text.len() as u64 > MAX_MARKER_BYTES {
        return Err(format!("{MARKER_FILE} marker is unreadable"));
    }

    let mut words = text.split_whitespace();
    let recorded = match (words.next(), words.next(), words.next()) {
        (Some(MARKER_PREFIX), Some(word), None) => Environment::parse(word),
        _ => None,
    };
    match recorded {
        Some(recorded) if recorded == expected => Ok(()),
        Some(recorded) => Err(format!(
            "snapshot is marked {}, the desk is showing {}",
            recorded.word(),
            expected.word()
        )),
        None => Err(format!(
            "{MARKER_FILE} marker must be one line: {MARKER_PREFIX} paper|live"
        )),
    }
}

/// Collect regular files below `dir`. Symlinks are never followed, so a
/// link to a file that is being written cannot be read by accident.
fn walk(
    dir: &Path,
    depth: usize,
    visited: &mut usize,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let entries =
        fs::read_dir(dir).map_err(|error| format!("cannot list {}: {error}", dir.display()))?;

    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot list {}: {error}", dir.display()))?;
        *visited += 1;
        if *visited > MAX_ENTRIES {
            return Err(format!(
                "snapshot has more than {MAX_ENTRIES} entries, the rest are not read"
            ));
        }

        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, visited, files)?;
            }
        } else if meta.is_file() && meta.len() <= MAX_FILE_BYTES {
            files.push(path);
        }
    }
    Ok(())
}

/// First eight bytes and modification time of a file, if it has both.
fn probe(path: &Path) -> Option<([u8; 8], Option<SystemTime>)> {
    let mut file = File::open(path).ok()?;
    let mut magic = [0_u8; 8];
    file.read_exact(&mut magic).ok()?;
    let modified = file.metadata().ok().and_then(|meta| meta.modified().ok());
    Some((magic, modified))
}
