//! `loom replay measure`: the Room and Brief measures over a window of a loom database. It runs before any `App`
//! opens: the database is opened read-only (`SqliteStore::open_read_only`), so a measure never creates, migrates or
//! writes a record; a `--check` reads only a finalized snapshot, immutable (`SqliteStore::open_snapshot`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand};

use crate::cli::app::Out;
use crate::clock::{self, Ts};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::replay::{self, Report, Row, Window};
use crate::store::{Db, Store};

/// A window with no `--from` covers this long before its end.
const DEFAULT_SPAN: Duration = Duration::from_secs(7 * 86_400);

#[derive(Debug, Subcommand)]
pub enum ReplayCmd {
    /// M1 to M10 (but M3) over a window: what the log shows, and what loom's rules leave of it.
    #[command(after_help = "Examples:\n  loom replay measure --from 2026-11-04 --to 2026-12-18\n  \
                            loom replay measure --db <snapshot> --check fixtures/replay/report.json")]
    Measure(MeasureArgs),
    /// M9 for one arm of a controlled run: loom's overlap detector over the branches the arm left in a clone,
    /// whoever held them, so every arm is counted the same way.
    #[command(
        after_help = "Example:\n  loom replay conflicts --clone ~/runs/arm-a/repo --base main item-1-a item-2-b item-3-c"
    )]
    Conflicts(ConflictsArgs),
}

#[derive(Debug, Args)]
pub struct ConflictsArgs {
    /// The clone the arm's branches are in.
    #[arg(long)]
    pub clone: PathBuf,
    /// What each branch is compared against for the files it changes.
    #[arg(long, default_value = "main")]
    pub base: String,
    /// The arm's branches.
    #[arg(required = true, num_args = 2..)]
    pub branches: Vec<String>,
}

#[derive(Debug, Args)]
pub struct MeasureArgs {
    /// Start of the window: a date (midnight UTC) or an RFC 3339 time; default a week before --to.
    #[arg(long, value_parser = parse_when)]
    pub from: Option<Ts>,
    /// End of the window, not included; default now.
    #[arg(long, value_parser = parse_when)]
    pub to: Option<Ts>,
    /// Measure the window recorded in this report and fail on any difference from it, row by row.
    #[arg(long, requires = "db", conflicts_with_all = ["from", "to"])]
    pub check: Option<PathBuf>,
    /// A loom database file to read; default this laptop's, read-only. With --check, a finalized snapshot (no WAL, no
    /// sidecars), opened immutable.
    #[arg(long)]
    pub db: Option<PathBuf>,
}

fn parse_when(s: &str) -> std::result::Result<Ts, String> {
    let full = if s.len() == 10 { format!("{s}T00:00:00Z") } else { s.to_string() };
    full.parse().map_err(|e: Error| e.message)
}

pub fn run(cmd: ReplayCmd) -> Result<Out> {
    match cmd {
        ReplayCmd::Measure(args) => measure(args),
        ReplayCmd::Conflicts(args) => conflicts(args),
    }
}

fn conflicts(args: ConflictsArgs) -> Result<Out> {
    let arm = replay::overlaps::arm(&Config::load()?, &args.clone, &args.base, &args.branches)?;
    let lines: Vec<String> =
        arm.pairs.iter().map(|p| format!("{} and {}: {:?} in {}", p.a, p.b, p.conflict, p.files.join(", "))).collect();
    let head =
        format!("{} branches, {} pairs overlap, {} conflict (M9)", arm.branches, arm.pairs.len(), arm.conflicting);
    Out::new(&arm, std::iter::once(head).chain(lines).collect::<Vec<_>>().join("\n"))
}

/// The database a plain measure reads: the given file or this laptop's, read-only.
fn open(db: Option<&Path>) -> Result<Db> {
    let path = match db {
        Some(p) => p.to_path_buf(),
        None => Config::load()?.store.db_path()?,
    };
    if !path.is_file() {
        return Err(Error::usage(format!("{} is no file", path.display())));
    }
    Db::open_read_only(&path)
}

/// The snapshot a `--check` reads: a finalized copy opened immutable, never this laptop's live database (by any
/// name), so checking leaves every file as it was.
fn open_snapshot(db: &Path) -> Result<Db> {
    let live = Config::load().ok().and_then(|c| c.store.db_path().ok()).and_then(|p| std::fs::canonicalize(p).ok());
    if live.is_some() && live == std::fs::canonicalize(db).ok() {
        return Err(Error::usage(format!(
            "{} is loom's live database; --check reads a finalized snapshot (`loom db backup <file>`)",
            db.display()
        )));
    }
    if !db.is_file() {
        return Err(Error::usage(format!("{} is no file", db.display())));
    }
    Db::open_snapshot(db)
}

fn measure(args: MeasureArgs) -> Result<Out> {
    let Some(path) = args.check else {
        let mut db = open(args.db.as_deref())?;
        let to = match args.to {
            Some(t) => t,
            None => clock::from_env()?.now(),
        };
        let w = Window { from: args.from.unwrap_or_else(|| to.minus(DEFAULT_SPAN)), to };
        let report = db.read(|r| replay::measure(r, w))?;
        return Out::new(&report, text(&report));
    };
    let raw = std::fs::read_to_string(&path).map_err(|e| Error::usage(format!("{}: {e}", path.display())))?;
    let recorded: Report = serde_json::from_str(&raw).map_err(|e| Error::usage(format!("{}: {e}", path.display())))?;
    let mut db =
        open_snapshot(args.db.as_deref().ok_or_else(|| Error::usage("--check reads a snapshot: --db <file>"))?)?;
    let now = db.read(|r| replay::measure(r, Window { from: recorded.from, to: recorded.to }))?;
    let differences = replay::differences(&recorded, &now);
    if !differences.is_empty() {
        return Err(Error::refused(format!("{} differs from the log:\n{}", path.display(), differences.join("\n"))));
    }
    Out::new(&now, format!("{} matches the log.\n{}", path.display(), text(&now)))
}

fn text(r: &Report) -> String {
    let mut out = format!("From {} to {}\n", r.from, r.to);
    for m in &r.measures {
        out.push_str(&line(m));
        out.push('\n');
    }
    out.push_str("M3 (prompts that only ask for status) is counted from the owner's prompts, not this log.");
    out
}

fn line(m: &Row) -> String {
    let rules = match (m.with_rules, m.met()) {
        (Some(n), Some(true)) => format!("{n}, at target"),
        (Some(n), _) => format!("{n}, target {}", m.target),
        (None, _) => "no rule yet".into(),
    };
    let parts: Vec<String> = m.parts.iter().map(|(k, v)| format!("{k} {v}")).collect();
    let parts = if parts.is_empty() { String::new() } else { format!(" ({})", parts.join(", ")) };
    let seen = match m.seen_low {
        Some(low) => format!("{low}–{}", m.seen),
        None => m.seen.to_string(),
    };
    format!("{:<9} {:<45} {seen} {}{parts}; with rules: {rules}", m.id, m.measure, m.unit.as_str())
}
