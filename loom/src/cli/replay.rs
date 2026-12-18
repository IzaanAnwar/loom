//! `loom replay measure`: the Room and Brief measures over a window of a loom database. It runs before any `App`
//! opens: the database is opened read-only (`SqliteStore::open_read_only`), so a
//! measure never creates, migrates or writes a record.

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
    /// A loom database file to read (a snapshot); default this laptop's. Opened read-only either way.
    #[arg(long)]
    pub db: Option<PathBuf>,
}

fn parse_when(s: &str) -> std::result::Result<Ts, String> {
    let full = if s.len() == 10 { format!("{s}T00:00:00Z") } else { s.to_string() };
    full.parse().map_err(|e: Error| e.message)
}

pub fn run(cmd: ReplayCmd) -> Result<Out> {
    let ReplayCmd::Measure(args) = cmd;
    measure(args)
}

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

fn measure(args: MeasureArgs) -> Result<Out> {
    let mut db = open(args.db.as_deref())?;
    let Some(path) = args.check else {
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
    format!("{:<9} {:<45} {} {}{parts}; with rules: {rules}", m.id, m.measure, m.seen, m.unit.as_str())
}
