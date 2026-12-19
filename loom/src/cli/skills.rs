//! `loom skills`: `audit` reads every installed skill's history and prints the facts (read-only: it reads loom's
//! database before any `App`, through a connection that changes nothing on disk); `archive`, `restore`, `archived`
//! and `record` make, list and record the changes an audit led to. Only the transcripts of the folders the owner
//! chose (`[skills]` in loom.toml, or the flags) are read as his.

use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::cli::app::{App, Out};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::Source;
use crate::error::{Error, Result};
use crate::search::index::{account_dirs, expand_home};
use crate::skills::sources::{self, Places};
use crate::skills::{archive, installed, record};
use crate::store::{Db, Store, readonly};

#[derive(Debug, Subcommand)]
pub enum SkillsCmd {
    /// Facts about every installed skill: used, asked for and not used, mistakes with it loaded, overlaps, never
    /// triggered, cost, and candidates to ship in loom. Read-only.
    #[command(after_help = "Examples:\n  loom skills audit\n  loom skills audit --since 2026-11-01 --json\n  \
                            loom skills audit --db <snapshot> --claude-dir ~/.claude --codex-dir ~/.codex")]
    Audit(AuditArgs),
    /// Move one of your own skills, every install of it, into `skills-archive/<key>/` beside its skills folder, with
    /// a record of what moved and why; restorable, never deleted. Run `--dry-run` first: it prints the plan and its
    /// hash, and the archive moves only that plan (`--expect <hash>`).
    #[command(after_help = "Examples:\n  loom skills archive old-helper --why \"unused since March\" --dry-run\n  \
                            loom skills archive old-helper --why \"unused since March\" --expect 3f2a9c01d4e5b6a7")]
    Archive(ArchiveArgs),
    /// Move an archived skill back where it was, by the key `archive` and `archived` print; `--legacy` restores a
    /// folder you archived by hand (`skills-archive/<name>` beside `<name>.ARCHIVED.md`) to `skills/<name>`.
    Restore(RestoreArgs),
    /// The archived skills that `restore` can bring back, with their keys.
    Archived,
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
    /// One of your Claude config dirs to read (its projects, skills and plugins); repeatable. Default: `[skills]
    /// claude` in loom.toml; none when unset.
    #[arg(long = "claude-dir")]
    pub claude_dirs: Vec<PathBuf>,
    /// Your Codex dir (its sessions and skills). Default: `[skills] codex`; none when unset.
    #[arg(long)]
    pub codex_dir: Option<PathBuf>,
    /// One of your project folders, whose `.claude/skills` and `.agents/skills` are read; repeatable. Default:
    /// `[skills] projects`.
    #[arg(long = "project-dir")]
    pub project_dirs: Vec<PathBuf>,
}

#[derive(Debug, Args)]
pub struct ArchiveArgs {
    /// The skill's id as the audit prints it.
    pub skill: String,
    /// Why, in a sentence: the evidence the audit showed.
    #[arg(long)]
    pub why: String,
    /// Show every folder that would move, the key and the plan's hash, and move nothing.
    #[arg(long, conflicts_with = "expect")]
    pub dry_run: bool,
    /// The hash the dry run printed: the archive moves that plan only, and refuses one that has changed since.
    #[arg(long, required_unless_present = "dry_run")]
    pub expect: Option<String>,
}

#[derive(Debug, Args)]
pub struct RestoreArgs {
    /// The archive key (`loom skills archived` lists them).
    pub key: String,
    /// Why, in a sentence.
    #[arg(long)]
    pub why: String,
    /// Restore a hand-made archive entry (`legacy` in `loom skills archived`).
    #[arg(long)]
    pub legacy: bool,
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
    let places = Places {
        claude_dirs: claude_dirs(&args.claude_dirs, cfg.as_ref()),
        codex_dir: codex_dir(args.codex_dir, cfg.as_ref()),
        home: home(),
        projects: project_dirs(&args.project_dirs, cfg.as_ref()),
        project_names: cfg.as_ref().map(repo_names).unwrap_or_default(),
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
        // The name as given: a journal or log beside a link's own name refuses the read (`linked_file`).
        let path = readonly::linked_file(&path)?;
        let was_live = readonly::live(&path);
        let mut db = Db::open_untouched(&path)?;
        let inputs = db.read(|reader| sources::gather(&places, Some(reader), args.since, private))?;
        // Read as unchanging, a database a loom opened meanwhile may have changed under the read.
        if !was_live && readonly::live(&path) {
            return Err(Error::refused(format!(
                "{} was opened by a loom during the audit; run it again",
                path.display()
            )));
        }
        inputs
    };
    let report = crate::skills::audit(&inputs);
    Out::new(&report, crate::skills::text::render(&report))
}

/// The Claude account folders the owner chose: the flags, else `[skills] claude` (folders or globs).
fn claude_dirs(given: &[PathBuf], cfg: Option<&Config>) -> Vec<PathBuf> {
    if !given.is_empty() {
        return given.to_vec();
    }
    let chosen = cfg.map(|c| c.skills.claude.as_slice()).unwrap_or_default();
    let mut out: Vec<PathBuf> = chosen
        .iter()
        .flat_map(|p| if p.contains('*') { account_dirs(p) } else { vec![expand_home(p)] })
        .filter(|d| d.is_dir())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The project folders the owner chose: the flags, else `[skills] projects`.
fn project_dirs(given: &[PathBuf], cfg: Option<&Config>) -> Vec<PathBuf> {
    if !given.is_empty() {
        return given.to_vec();
    }
    let chosen = cfg.map(|c| c.skills.projects.as_slice()).unwrap_or_default();
    chosen.iter().map(|p| expand_home(p)).filter(|d| d.is_dir()).collect()
}

/// The folder names of the owner's `[gh]` repos, which the report may name a project by.
fn repo_names(cfg: &Config) -> Vec<String> {
    cfg.gh.repos.values().map(|full| full.rsplit('/').next().unwrap_or(full).to_string()).collect()
}

/// The Codex folder the owner chose: the flag, else `[skills] codex`.
fn codex_dir(given: Option<PathBuf>, cfg: Option<&Config>) -> Option<PathBuf> {
    given.or_else(|| cfg.and_then(|c| c.skills.codex.as_deref()).map(expand_home)).filter(|d| d.is_dir())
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
    out.extend(repo_names(cfg));
    // loom's own name, and its item ids' placeholders (`ITEM-123`), say nothing private.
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
        SkillsCmd::Archived => {
            let home = home();
            let entries = archive::list(&roots(app));
            let mut text = format!("Archived skills ({})", entries.len());
            for e in &entries {
                let account = crate::skills::tilde(&e.account, &home);
                let what = match (e.legacy, e.incomplete) {
                    (true, _) => "archived by hand; restore with --legacy".to_string(),
                    (false, true) => format!("{}, incomplete: restore finishes it", e.skill),
                    (false, false) => e.skill.clone(),
                };
                text.push_str(&format!("\n  {} ({what}) in {account}: {}", e.key, e.why));
            }
            Out::new(&serde_json::json!({"archived": entries}), text)
        }
        SkillsCmd::Record(a) => {
            app.write(Source::Cli, |tx, ctx| record::record_change(tx, ctx, &a.skill, &a.change, &a.why, &a.files))?;
            let v = serde_json::json!({"skill": a.skill, "change": a.change});
            Out::new(&v, format!("recorded: {} {}", a.change, a.skill))
        }
    }
}

/// The skill folders of the owner's chosen accounts, Codex and projects.
fn roots(app: &App) -> Vec<installed::Root> {
    let cfg = Some(&app.cfg);
    let places = Places {
        claude_dirs: claude_dirs(&[], cfg),
        codex_dir: codex_dir(None, cfg),
        home: home(),
        projects: project_dirs(&[], cfg),
        project_names: Vec::new(),
    };
    places.roots()
}

fn archive(app: &mut App, a: ArchiveArgs) -> Result<Out> {
    let roots = roots(app);
    let skills = installed::discover(&roots);
    let skill = skills
        .iter()
        .find(|s| s.id == a.skill)
        .ok_or_else(|| Error::usage(format!("no installed skill {} in your chosen folders", a.skill)))?;
    let used = app.read(|r, _| record::changes(r)).map(|c| archive::recorded_keys(&c))?;
    let plan = archive::plan(skill, &roots, &used)?;
    let moves = plan.moves();
    if let Some(expected) = &a.expect {
        if *expected != plan.hash {
            return Err(Error::refused(format!(
                "the plan changed since the dry run (now {}): run `loom skills archive {} --why \"…\" --dry-run` \
                 again and review it",
                plan.hash, skill.id
            )));
        }
        archive::apply(&plan, &a.why, app.clock.now())?;
        record_moves(app, &skill.id, "archive", &a.why, &moves)?;
    }
    let verb = if a.dry_run { "would archive" } else { "archived" };
    let mut text = format!("{verb} {} as {} (plan {})", skill.id, plan.key, plan.hash);
    for m in &moves {
        text.push_str(&format!("\n  {} -> {}", m.from.display(), m.to.display()));
    }
    if a.dry_run {
        text.push_str(&format!(
            "\napply with: loom skills archive {} --why \"<why>\" --expect {}",
            skill.id, plan.hash
        ));
    } else {
        text.push_str(&format!("\nrestore with: loom skills restore {} --why \"<why>\"", plan.key));
    }
    let v = serde_json::json!({"skill": skill.id, "key": plan.key, "hash": plan.hash, "dry_run": a.dry_run, "moved": moves});
    Out::new(&v, text)
}

fn restore(app: &mut App, a: RestoreArgs) -> Result<Out> {
    let roots = roots(app);
    let (skill, moved, kept) = if a.legacy {
        let moved = archive::restore_legacy(&a.key, &roots)?;
        let skill =
            moved.iter().find_map(|m| installed::own_id(&m.to.join("SKILL.md"))).unwrap_or_else(|| a.key.clone());
        (skill, moved, Vec::new())
    } else {
        let r = archive::restore(&a.key, &roots)?;
        (r.skill, r.moved, r.kept)
    };
    if !moved.is_empty() {
        record_moves(app, &skill, "restore", &a.why, &moved)?;
    }
    let to: Vec<String> = moved.iter().map(|m| m.to.display().to_string()).collect();
    let mut text = format!("restored {skill} to {}", to.join(", "));
    for k in &kept {
        text.push_str(&format!("\nkept {} with its record: other files are still in it", k.display()));
    }
    Out::new(&serde_json::json!({"skill": skill, "key": a.key, "moved": moved, "kept": kept}), text)
}

/// The change, with each move's (from, to) as its files.
fn record_moves(app: &mut App, skill: &str, change: &str, why: &str, moved: &[archive::Moved]) -> Result<()> {
    let files: Vec<String> =
        moved.iter().flat_map(|m| [m.from.display().to_string(), m.to.display().to_string()]).collect();
    app.write(Source::Cli, |tx, ctx| record::record_change(tx, ctx, skill, change, why, &files))
}
