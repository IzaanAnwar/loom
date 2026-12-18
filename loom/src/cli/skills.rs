//! `loom skills`: `audit` reads every installed skill's history and prints the facts (read-only: it opens loom's
//! database with SQLite's read-only flags before any `App`, so it never creates, migrates or writes a record);
//! `archive`, `restore` and `record` make and record the changes an audit led to.

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};

use crate::cli::app::{App, Out};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::Source;
use crate::error::{Error, Result};
use crate::skills::sources::{self, Loom, Places};
use crate::skills::{archive, installed, record};
use crate::store::search::SearchDb;
use crate::store::{Db, Store};

/// Claude config dirs read when neither `--claude-dir` nor `[search] accounts` names them.
const DEFAULT_ACCOUNTS: &str = "~/.claude*";

#[derive(Debug, Subcommand)]
pub enum SkillsCmd {
    /// Facts about every installed skill: used, asked for and not used, what followed it, overlaps, never
    /// triggered, cost, and candidates to ship in loom. Read-only.
    #[command(after_help = "Examples:\n  loom skills audit\n  loom skills audit --since 2026-11-01 --json\n  \
                            loom skills audit --db <snapshot> --claude-dir ~/.claude")]
    Audit(AuditArgs),
    /// Move one of your own skills to `skills-archive/` beside it, with a note saying why; restorable, never deleted.
    Archive(ChangeArgs),
    /// Move an archived skill back where it was.
    Restore(ChangeArgs),
    /// Record a change made to a skill (update, merge, always_on, keep), so the next audit compares before and after.
    Record(RecordArgs),
}

#[derive(Debug, Args)]
pub struct AuditArgs {
    /// Only history from this date (midnight UTC) or RFC 3339 time on.
    #[arg(long, value_parser = parse_when)]
    pub since: Option<Ts>,
    /// A loom database file to read (a snapshot); default this laptop's. Opened read-only either way.
    #[arg(long)]
    pub db: Option<PathBuf>,
    /// Read without loom's records: transcripts and skill folders only.
    #[arg(long, conflicts_with = "db")]
    pub no_loom: bool,
    /// A Claude config dir to read (its projects, skills and plugins); repeatable. Default: `[search] accounts`, else
    /// every `~/.claude*` with a projects folder.
    #[arg(long = "claude-dir")]
    pub claude_dirs: Vec<PathBuf>,
    /// Codex's dir (its sessions and skills); default `$CODEX_HOME`, else `~/.codex`.
    #[arg(long)]
    pub codex_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ChangeArgs {
    /// The skill's id as the audit prints it (`name`, or `plugin:name`).
    pub skill: String,
    /// Why, in a sentence: the evidence the audit showed.
    #[arg(long)]
    pub why: String,
}

#[derive(Debug, Args)]
pub struct RecordArgs {
    pub skill: String,
    #[arg(long, value_parser = ["update", "merge", "always_on", "keep"])]
    pub change: String,
    #[arg(long)]
    pub why: String,
    /// A file the change touched; repeatable.
    #[arg(long = "file")]
    pub files: Vec<String>,
}

fn parse_when(s: &str) -> std::result::Result<Ts, String> {
    let full = if s.len() == 10 { format!("{s}T00:00:00Z") } else { s.to_string() };
    full.parse().map_err(|e: Error| e.message)
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// `audit` runs here, before any `App` opens the database.
pub fn audit(args: AuditArgs) -> Result<Out> {
    let cfg = Config::load().ok();
    let home = home();
    let places = Places {
        claude_dirs: claude_dirs(&args.claude_dirs, cfg.as_ref()),
        codex_dir: codex_dir(args.codex_dir, &home),
        home,
    };
    let private = cfg.as_ref().map(private_words).unwrap_or_default();
    let inputs = if args.no_loom {
        sources::gather(&places, None, args.since, private)?
    } else {
        let path = match &args.db {
            Some(p) => p.clone(),
            None => {
                cfg.as_ref().ok_or_else(|| Error::usage("no loom config; pass --db or --no-loom"))?.store.db_path()?
            }
        };
        if !path.is_file() {
            return Err(Error::usage(format!("{} is no file", path.display())));
        }
        let mut db = Db::open_read_only(&path)?;
        let search = SearchDb::open(&path, true).ok();
        db.read(|reader| sources::gather(&places, Some(Loom { reader, search: search.as_ref() }), args.since, private))?
    };
    let report = crate::skills::audit(&inputs);
    Out::new(&report, crate::skills::text::render(&report))
}

fn claude_dirs(given: &[PathBuf], cfg: Option<&Config>) -> Vec<PathBuf> {
    if !given.is_empty() {
        return given.to_vec();
    }
    let pattern = cfg.and_then(|c| c.search.accounts.clone()).filter(|a| !a.is_empty());
    crate::search::index::account_dirs(pattern.as_deref().unwrap_or(DEFAULT_ACCOUNTS))
}

fn codex_dir(given: Option<PathBuf>, home: &Path) -> Option<PathBuf> {
    given
        .or_else(|| std::env::var_os("CODEX_HOME").filter(|v| !v.is_empty()).map(PathBuf::from))
        .or_else(|| Some(home.join(".codex")))
        .filter(|d| d.is_dir())
}

/// The config's names that make a skill this owner's: people's ids, names and logins, the org and its repos.
fn private_words(cfg: &Config) -> Vec<String> {
    let mut out = Vec::new();
    for person in std::iter::once(&cfg.me).chain(&cfg.team.members) {
        out.push(person.id.clone());
        out.extend(person.name.iter().flat_map(|n| n.split_whitespace().map(str::to_string)));
        out.extend(person.logins());
    }
    out.push(cfg.gh.owner.clone());
    for full in cfg.gh.repos.values() {
        out.push(full.rsplit('/').next().unwrap_or(full).to_string());
    }
    // loom's own name, and its item ids' placeholders (`CER-123`), say nothing private.
    out.retain(|w| w.len() >= 3 && w != crate::skills::ship::LOOM_PLUGIN);
    out.sort();
    out.dedup();
    out
}

pub fn run(app: &mut App, cmd: SkillsCmd) -> Result<Out> {
    match cmd {
        SkillsCmd::Audit(_) => Err(Error::internal("this command runs before the database opens")),
        SkillsCmd::Archive(a) => archive(app, a),
        SkillsCmd::Restore(a) => restore(app, a),
        SkillsCmd::Record(a) => {
            app.write(Source::Cli, |tx, ctx| record::record_change(tx, ctx, &a.skill, &a.change, &a.why, &a.files))?;
            let v = serde_json::json!({"skill": a.skill, "change": a.change});
            Out::new(&v, format!("recorded: {} {}", a.change, a.skill))
        }
    }
}

/// The skill folders the audit reads, for this machine and the current project.
fn roots(app: &App) -> Vec<installed::Root> {
    let home = home();
    let mut roots: Vec<installed::Root> =
        claude_dirs(&[], Some(&app.cfg)).iter().flat_map(|d| installed::claude_roots(d)).collect();
    if let Some(dir) = codex_dir(None, &home) {
        roots.extend(installed::codex_roots(&dir, &home));
    }
    if let Ok(cwd) = std::env::current_dir() {
        roots.extend(installed::project_roots(&[cwd].into_iter().collect(), &home));
    }
    roots
}

fn archive(app: &mut App, a: ChangeArgs) -> Result<Out> {
    let skills = installed::discover(&roots(app));
    let skill = skills
        .iter()
        .find(|s| s.id == a.skill)
        .ok_or_else(|| Error::usage(format!("no installed skill {}", a.skill)))?;
    let moved = archive::archive(skill, &a.why)?;
    record_moves(app, &skill.id, "archive", &a.why, &moved)?;
    let mut text = format!("archived {}", skill.id);
    for m in &moved {
        text.push_str(&format!("\n  {} -> {}", m.from.display(), m.to.display()));
        if let Some(target) = &m.link_to {
            text.push_str(&format!(" (a link; {} is unchanged)", target.display()));
        }
    }
    Out::new(&serde_json::json!({"skill": skill.id, "moved": moved}), text)
}

fn restore(app: &mut App, a: ChangeArgs) -> Result<Out> {
    let name = crate::skills::catalog::short_name(&a.skill).to_string();
    let moved = archive::restore(&name, &roots(app))?;
    record_moves(app, &a.skill, "restore", &a.why, &moved)?;
    let to: Vec<String> = moved.iter().map(|m| m.to.display().to_string()).collect();
    Out::new(
        &serde_json::json!({"skill": a.skill, "moved": moved}),
        format!("restored {} to {}", a.skill, to.join(", ")),
    )
}

fn record_moves(app: &mut App, skill: &str, change: &str, why: &str, moved: &[archive::Moved]) -> Result<()> {
    let files: Vec<String> =
        moved.iter().flat_map(|m| [m.from.display().to_string(), m.to.display().to_string()]).collect();
    app.write(Source::Cli, |tx, ctx| record::record_change(tx, ctx, skill, change, why, &files))
}
