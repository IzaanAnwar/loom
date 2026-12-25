use clap::Args;

use crate::cli::app::{App, Out};
use crate::domain::model::{Doctor, Source};
use crate::domain::ops::{capacity, rebuild, run, status as st};
use crate::error::Result;
use crate::store::{SCHEMA_VERSION, Store};

#[derive(Debug, Args)]
pub struct StatusArgs {
    /// One line for the status line.
    #[arg(long)]
    pub line: bool,
    /// The progress table: one emoji row per live session (what it is on, doing, waiting on, ETA, tokens).
    #[arg(long)]
    pub table: bool,
}

pub fn status(app: &mut App, args: StatusArgs) -> Result<Out> {
    if args.table {
        let cards = app.read(crate::domain::ops::cards::cards)?;
        let text = crate::domain::ops::cards::table(&cards);
        return Out::new(&cards, text);
    }
    let seen = super::run::transcripts(app)?;
    let s = app.write(Source::Cli, |tx, ctx| {
        run::sweep_seen(tx, ctx, &seen)?;
        st::status(&*tx, ctx)
    })?;
    let text = match (&s.sync_stalled, args.line) {
        (_, true) => s.line.clone(),
        (Some(w), false) => format!("loom: {}\n{w}", s.line),
        (None, false) => format!("loom: {}", s.line),
    };
    Out::new(&s, text)
}

#[derive(Debug, clap::Args)]
pub struct CapacityArgs {
    #[command(subcommand)]
    pub cmd: Option<CapacityCmd>,
}

#[derive(Debug, clap::Subcommand)]
pub enum CapacityCmd {
    /// Load against every limit (the default).
    Show,
    /// The owner sets a limit, in force at once: `builders` or an exclusive domain's holders (`heavy`).
    Set {
        what: String,
        n: u32,
        #[arg(long)]
        why: Option<String>,
    },
    /// The owner drops a limit he set: `builders`, so the builder count follows the machine's measured room again.
    Unset {
        what: String,
        #[arg(long)]
        why: Option<String>,
    },
    /// Builder pools for sessions on another account.
    #[command(subcommand)]
    Pool(PoolCmd),
}

#[derive(Debug, clap::Subcommand)]
pub enum PoolCmd {
    /// Add or replace a pool: its sessions (a name, a session id, or account:<config dir> such as
    /// account:.claude-acstuff) count against its own builder limit.
    Set {
        name: String,
        #[arg(long, value_delimiter = ',', required = true)]
        sessions: Vec<String>,
        #[arg(long)]
        builders: u32,
        /// Sessions in the pool never queued nor counted.
        #[arg(long, value_delimiter = ',')]
        exempt: Vec<String>,
        #[arg(long)]
        why: Option<String>,
    },
    Rm {
        name: String,
        #[arg(long)]
        why: Option<String>,
    },
}

pub fn capacity(app: &mut App, a: CapacityArgs) -> Result<Out> {
    use crate::domain::ops::capacity::{Change, PoolConfig};
    let change = match a.cmd {
        None | Some(CapacityCmd::Show) => None,
        Some(CapacityCmd::Set { what, n, why }) => {
            Some((if what == "builders" { Change::Builders(n) } else { Change::Holders(what, n) }, why))
        }
        Some(CapacityCmd::Unset { what, why }) => {
            if what != "builders" {
                return Err(crate::error::Error::usage(format!("only builders can be unset, not {what}")));
            }
            Some((Change::ClearBuilders, why))
        }
        Some(CapacityCmd::Pool(PoolCmd::Set { name, sessions, builders, exempt, why })) => {
            Some((Change::Pool(name, PoolConfig { sessions, builders, exempt }), why))
        }
        Some(CapacityCmd::Pool(PoolCmd::Rm { name, why })) => Some((Change::RemovePool(name), why)),
    };
    if let Some((change, why)) = change {
        app.write(Source::Cli, |tx, ctx| capacity::set(tx, ctx, change, why.as_deref()))?;
    }
    if let Err(e) = super::heavy::measure_room(app) {
        crate::errln!("loom: could not measure the machine for builders: {e}");
    }
    let c = app.write(Source::Cli, |tx, ctx| {
        run::sweep(tx, ctx)?;
        capacity::compute(&*tx, ctx)
    })?;
    let mut line = c.line.clone();
    for u in &c.accounts {
        let who = if u.account.is_empty() { "unknown account" } else { u.account.as_str() };
        let state = match (u.fresh, u.stopped) {
            (false, _) => "stale",
            (true, true) => "builders stop",
            (true, false) => "ok",
        };
        line.push_str(&format!("\n  {who}: {} {}% at {} ({state})", u.window, u.pct, u.at));
    }
    Out::new(&c, line)
}

pub fn rebuild(app: &mut App) -> Result<Out> {
    let r = app.write(Source::Cli, rebuild::rebuild)?;
    Out::new(&r, format!("Replayed {} events; {} rows corrected.", r.events, r.changed))
}

/// The caller's settings folder: CLAUDE_CONFIG_DIR, else its session's (the folder its transcript is in), else
/// the default; then the setup check against it.
fn setup_check(app: &mut App) -> Result<super::setup::Setup> {
    let env_dir = std::env::var("CLAUDE_CONFIG_DIR").ok().filter(|d| !d.trim().is_empty());
    let session = app.caller.session_id.clone().or_else(|| app.caller.agent_session.clone());
    let account = match &session {
        Some(s) => app.read(|r, _| Ok(r.session(s)?.and_then(|s| s.account)))?,
        None => None,
    };
    let (folder, from) = match (&env_dir, account) {
        (Some(d), _) => (super::setup::folder_name(Some(d), None), "from CLAUDE_CONFIG_DIR".to_string()),
        (None, Some(a)) => (a, "the folder this session's transcript is in".to_string()),
        (None, None) => (".claude".to_string(), "the default: no CLAUDE_CONFIG_DIR and no session seen".to_string()),
    };
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let path = std::env::var("PATH").unwrap_or_default();
    app.read(|r, ctx| super::setup::check(r, ctx.now, &folder, &from, &home, &path))
}

pub fn doctor(app: &mut App) -> Result<Out> {
    let integrity = app.db.integrity()?;
    let journal_mode = app.db.journal_mode()?;
    let events = app.read(|r, _| r.last_seq())?;
    let mut problems = Vec::new();
    if integrity != "ok" {
        problems.push(format!("integrity check: {integrity}"));
    }
    if journal_mode != "wal" {
        problems.push(format!("journal mode is {journal_mode}, not wal"));
    }
    let _ = app.db.data_version()?;
    for o in super::config::other_dbs(app.db.path()) {
        problems.push(format!(
            "another loom database is at {}, not the one in use ({}): set `[store] path`, and give terminals, `loom serve` and sessions the same HOME and XDG_CONFIG_HOME",
            o.display(),
            app.db.path().display()
        ));
    }
    for d in super::plugin::status(&app.cfg.plugin.legacy).into_iter().filter(|d| d.stale) {
        problems.push(match d.version {
            Some(v) => format!("{} runs plugin {v}, {}: `loom plugin update`", d.dir, super::plugin::why_stale(&v)),
            None => format!("{} has the plugin only under its old name: `loom plugin update`", d.dir),
        });
    }
    let setup = setup_check(app)?;
    problems.extend(setup.problems.iter().cloned());
    let aside = app.read(|r, _| crate::link::set_aside(r))?.len();
    if aside > 0 {
        problems.push(format!(
            "the team hub refused {aside} fact(s) from this laptop; they are set aside and the rest went: `loom link status` lists them with the hub's reason"
        ));
    }
    let d = Doctor {
        setup: Some(serde_json::to_value(&setup)?),
        db: app.db.path().display().to_string(),
        config: app.cfg.source.clone(),
        schema_version: SCHEMA_VERSION,
        journal_mode,
        integrity,
        events,
        problems,
    };
    let mut lines = vec![
        format!("database: {} ({} events)", d.db, d.events),
        format!("settings folder: {} ({})", setup.folder_path, setup.folder_from),
        format!("plugin there: {} (this binary: {})", setup.plugin.as_deref().unwrap_or("none"), setup.plugin_built),
        format!(
            "loom: this binary {}; on PATH: {}",
            setup.binary,
            setup.on_path.as_deref().unwrap_or("not found")
        ),
        "hooks (last run there):".to_string(),
    ];
    for h in &setup.hooks {
        let via = h.via.as_deref().map(|v| format!(", found loom via {v}")).unwrap_or_default();
        lines.push(format!("  {:<20} {}{via}", h.hook, h.last.map(|t| t.to_string()).unwrap_or_else(|| "never".into())));
    }
    if d.problems.is_empty() {
        lines.push("ok".into());
    } else {
        lines.push("problems:".into());
        lines.extend(d.problems.iter().map(|p| format!("- {p}")));
    }
    let text = lines.join("\n");
    Ok(Out::new(&d, text)?.exit(if d.problems.is_empty() { 0 } else { 3 }))
}
