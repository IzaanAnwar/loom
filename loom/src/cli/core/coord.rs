//! LOOM-200's commands: topic claims, reservations, the machine's health and one read of everything sessions share.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};

use clap::{Args, Subcommand};

use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::reserve::Taken;
use crate::domain::ops::{coord, file_claim, hold, overlap, process, reserve, topic};
use crate::error::{Error, Result};
use crate::server::machine;

#[derive(Debug, Subcommand)]
pub enum ClaimCmd {
    /// Claim what you are on ("ITEM-88 audit"): a second session starting the same audit or fix is warned.
    Topic {
        text: String,
        #[arg(long)]
        work: Option<String>,
    },
    /// The live topics, every session's.
    Topics,
    /// Drop a topic, reservation or registered process (H-n), or a file hold (FH-n, from `loom coord`): your own, or
    /// any as the owner.
    Drop {
        id: String,
        #[arg(long)]
        why: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ReserveCmd {
    /// The next migration number in a repo, above release, main, every open PR and every reservation; held for
    /// this branch until its PR merges or closes.
    Migration {
        /// A `[gh.repos]` key or repo name.
        repo: String,
        /// The branch whose PR releases it (default: the branch checked out here, in that repo).
        #[arg(long)]
        branch: Option<String>,
        /// Take one more even though this branch already holds one.
        #[arg(long)]
        another: bool,
    },
    /// A free local port from `[coord] ports`, held while this session lives.
    Port {
        /// What it is for ("app dev server").
        #[arg(long = "for")]
        what: Option<String>,
    },
    /// The live reservations.
    List,
    /// Drop a reservation (H-n).
    Release {
        id: String,
        #[arg(long)]
        why: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct HealthArgs {}

#[derive(Debug, Args)]
pub struct CoordArgs {
    #[command(subcommand)]
    pub cmd: Option<CoordCmd>,
}

#[derive(Debug, clap::Subcommand)]
pub enum CoordCmd {
    /// Withdraw a builder start this session queued (its run id, from `loom coord`).
    Drop { run: String },
    /// Settle an overlap notice between two branches (who lands first is agreed); it is not noticed again.
    Ack {
        repo: String,
        a: String,
        b: String,
        #[arg(long)]
        why: String,
    },
}

fn hold_line(v: &coord::HoldView) -> String {
    let h = &v.hold;
    let who = v.holder.as_deref().unwrap_or("the owner");
    let what = match h.kind {
        HoldKind::Migration => format!(
            "migration {} in {}{}",
            h.label.as_deref().unwrap_or(&h.value),
            h.repo.as_deref().unwrap_or("?"),
            h.branch.as_deref().map(|b| format!(" for {b}")).unwrap_or_default()
        ),
        HoldKind::Port => {
            format!("port {}{}", h.value, h.label.as_deref().map(|l| format!(" ({l})")).unwrap_or_default())
        }
        HoldKind::Process => format!("process {} ({})", h.value, h.label.as_deref().unwrap_or("")),
        HoldKind::Topic => format!("\"{}\"", h.value),
    };
    format!("{:<6} {who:<16} {what} since {}", h.id, h.held_at)
}

fn meaning(app: &App) -> impl Fn(&str, &str) -> Option<f32> + '_ {
    let sock = crate::search::sock::path(app.db.path());
    let cache = std::cell::RefCell::new(HashMap::<String, Option<Vec<f32>>>::new());
    let up = std::cell::Cell::new(true);
    move |a: &str, b: &str| {
        let vec = |t: &str| -> Option<Vec<f32>> {
            if let Some(v) = cache.borrow().get(t) {
                return v.clone();
            }
            let v = if up.get() { crate::search::sock::query_vector(&sock, t).ok() } else { None };
            if v.is_none() {
                up.set(false);
            }
            cache.borrow_mut().insert(t.to_string(), v.clone());
            v
        };
        Some(crate::search::embed::dot(&vec(a)?, &vec(b)?))
    }
}

pub fn claim(app: &mut App, cmd: ClaimCmd) -> Result<Out> {
    match cmd {
        ClaimCmd::Topic { text, work } => {
            let q = crate::store::HoldQuery { kinds: vec![HoldKind::Topic], ..Default::default() };
            let others = app.read(|r, ctx| hold::live(r, ctx.now, &q))?;
            let m = {
                let near = meaning(app);
                let scores: HashMap<String, f32> =
                    others.iter().filter_map(|h| near(&text, &h.value).map(|c| (h.value.clone(), c))).collect();
                scores
            };
            let c = app.write(Source::Cli, |tx, ctx| {
                topic::claim(tx, ctx, &text, work.as_deref(), None, &|_, b| m.get(b).copied())
            })?;
            let mut lines = vec![format!("{} claimed: \"{}\"", c.hold.id, c.hold.value)];
            if let Some(w) = topic::warning(&c.hold.value, &c.clashes) {
                crate::errln!("{w}");
                lines.push(w);
            }
            Out::new(&c, lines.join("\n"))
        }
        ClaimCmd::Topics => {
            let v = app.read(|r, ctx| coord::holds(r, ctx, &[HoldKind::Topic]))?;
            let text = if v.is_empty() {
                "No topics claimed.".to_string()
            } else {
                v.iter().map(hold_line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&v, text)
        }
        ClaimCmd::Drop { id, why } => drop_hold(app, &id, why.as_deref()),
    }
}

fn drop_hold(app: &mut App, id: &str, why: Option<&str>) -> Result<Out> {
    if file_claim::held::seq_of(id).is_some() {
        let f = app.write(Source::Cli, |tx, ctx| file_claim::held::drop(tx, ctx, id, why))?;
        let text = format!("{} released: {} in {} ({})", f.id, f.path, f.repo, f.holder);
        return Out::new(&f, text);
    }
    let h = app.write(Source::Cli, |tx, ctx| hold::release(tx, ctx, id, why))?;
    let text = format!("{} released ({})", h.id, h.released_why.as_deref().unwrap_or("released"));
    Out::new(&h, text)
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out =
        Command::new("git").arg("-C").arg(dir).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// What release and main hold in the local clone, as of its last fetch.
fn in_git(app: &App, repo: &str) -> (Vec<Taken>, Vec<String>) {
    let Ok(dir) = app.cfg.gh.clone_dir(repo) else { return (vec![], vec![]) };
    let mut taken = Vec::new();
    let mut sources = Vec::new();
    for b in ["origin/release", "origin/main"] {
        let Some(list) = git(&dir, &["ls-tree", "-r", "--name-only", b]) else { continue };
        let paths: Vec<String> = list.lines().map(str::to_string).collect();
        for (number, path) in reserve::migrations(&app.cfg, &paths) {
            taken.push(Taken { number, path, source: b.to_string() });
        }
        sources.push(b.to_string());
    }
    (taken, sources)
}

fn here_branch(app: &App, repo: &str) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let cwd_s = cwd.display().to_string();
    if app.cfg.gh.repo_for_path(&cwd_s).as_deref() != Some(repo) {
        return None;
    }
    git(&cwd, &["rev-parse", "--abbrev-ref", "HEAD"]).map(|b| b.trim().to_string()).filter(|b| b != "HEAD")
}

pub fn reserve(app: &mut App, cmd: ReserveCmd) -> Result<Out> {
    match cmd {
        ReserveCmd::Migration { repo, branch, another } => {
            let repo = crate::domain::ops::area::repo_name(&app.cfg, &repo)?;
            let branch = branch.or_else(|| here_branch(app, &repo));
            let (taken, sources) = in_git(app, &repo);
            let r = app.write(Source::Cli, |tx, ctx| {
                reserve::migration(tx, ctx, &repo, branch.as_deref(), taken, sources, another)
            })?;
            let above = r.above.as_ref().map(|t| format!(" (above {} in {})", t.number, t.source)).unwrap_or_default();
            let held = match &r.hold.branch {
                Some(b) => format!("held for {b} until its PR merges or closes"),
                None => "held for no branch: it lapses 24 h after this session (pass --branch)".to_string(),
            };
            let again = if r.again { " (already yours)" } else { "" };
            let git: Vec<&String> = r.sources.iter().filter(|s| s.starts_with("origin/")).collect();
            let prs = r.sources.len() - git.len();
            let read = git
                .iter()
                .map(|s| s.as_str())
                .chain(std::iter::once(format!("{prs} PRs").as_str()))
                .collect::<Vec<_>>()
                .join(", ");
            let text =
                format!("{}: migration {} in {repo}{again}{above}; {held}. Read: {read}.", r.hold.id, r.file_prefix);
            Out::new(&r, text)
        }
        ReserveCmd::Port { what } => {
            let host = crate::host::hostname();
            let h = app.write(Source::Cli, |tx, ctx| {
                reserve::port(tx, ctx, what.as_deref(), &host, &crate::host::port_free)
            })?;
            let text = format!("{}: port {} is yours while this session lives", h.id, h.value);
            Out::new(&h, text)
        }
        ReserveCmd::List => {
            let v = app.read(|r, ctx| coord::holds(r, ctx, &[HoldKind::Migration, HoldKind::Port]))?;
            let text = if v.is_empty() {
                "No reservations.".to_string()
            } else {
                v.iter().map(hold_line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&v, text)
        }
        ReserveCmd::Release { id, why } => drop_hold(app, &id, why.as_deref()),
    }
}

/// `loom run register-process`.
pub fn register_process(
    app: &mut App,
    name: &str,
    pid: Option<u32>,
    port: Option<u16>,
    work: Option<&str>,
) -> Result<Out> {
    let pid = match (pid, port) {
        (Some(p), _) => p,
        (None, Some(port)) => crate::host::listeners()
            .into_iter()
            .find(|p| p.ports.contains(&port))
            .map(|p| p.pid)
            .ok_or_else(|| Error::usage(format!("nothing listens on port {port}")))?,
        (None, None) => return Err(Error::usage("which process? --pid N or --port N")),
    };
    if !crate::host::alive(pid) {
        return Err(Error::usage(format!("no process {pid}")));
    }
    let host = crate::host::hostname();
    let h = app.write(Source::Cli, |tx, ctx| reserve::process(tx, ctx, pid, name, work, &host))?;
    let text =
        format!("{}: {name} (pid {pid}) is registered to this session; `loom claim drop {}` when it stops", h.id, h.id);
    Out::new(&h, text)
}

/// The processes the machine shows, as the board and `loom coord` read them.
pub fn processes(app: &mut App) -> Result<Vec<process::ProcessView>> {
    let listeners = crate::host::listeners();
    let orb_pids = crate::host::named(process::ORBSTACK);
    let rss = crate::host::rss(&orb_pids);
    let orbstack: Vec<crate::host::Proc> = orb_pids
        .iter()
        .map(|p| crate::host::Proc {
            pid: *p,
            command: process::ORBSTACK.into(),
            rss_bytes: rss.get(p).copied(),
            ..Default::default()
        })
        .collect();
    let host = crate::host::hostname();
    let views = app.read(|r, ctx| {
        process::view(
            r,
            ctx,
            &process::Seen { listeners: &listeners, orbstack: &orbstack, host: &host, alive: &crate::host::alive },
        )
    })?;
    let exited: Vec<String> = views.iter().filter(|v| !v.alive).filter_map(|v| v.hold.clone()).collect();
    if !exited.is_empty() {
        app.write(Source::Cli, |tx, ctx| {
            for id in &exited {
                if let Some(h) = tx.hold(id)? {
                    hold::exited(tx, ctx, &h)?;
                }
            }
            Ok(())
        })?;
    }
    Ok(views.into_iter().filter(|v| v.alive).collect())
}

fn gb(b: Option<u64>) -> String {
    b.map(|b| format!("{:.1} GB", b as f64 / 1024f64.powi(3))).unwrap_or_else(|| "?".into())
}

pub fn health(app: &mut App, _: HealthArgs) -> Result<Out> {
    let (facts, v) = machine::health(&app.cfg);
    let procs = processes(app)?;
    let held = app.read(|r, ctx| crate::domain::ops::lock::held(r, "heavy", ctx.now))?.len();
    let holders = app.read(|r, ctx| crate::domain::ops::lock::holders(r, ctx.cfg, "heavy"))?;
    let mut lines = vec![format!(
        "{}: {} · heavy {held}/{holders}",
        if v.ok { "ok for a heavy run" } else { "a heavy run would wait" },
        v.checks.iter().map(|c| c.text.clone()).collect::<Vec<_>>().join(" · ")
    )];
    let next = crate::domain::health::admit(&facts, &app.cfg.guard, held as u32);
    if held > 0 {
        lines.push(if held as u32 >= holders {
            format!("the next heavy run waits for a slot: {held} of {holders} held")
        } else if next.ok {
            "the next heavy run can join the one going".to_string()
        } else {
            format!("the next heavy run waits: {}", next.why)
        });
    }
    for p in &procs {
        let ports = p.ports.iter().map(|p| format!(":{p}")).collect::<Vec<_>>().join(" ");
        let who = p.holder.as_deref().unwrap_or("nobody");
        let hint = p.stop_hint.as_deref().map(|h| format!(" — {h}")).unwrap_or_default();
        lines.push(format!("  {} pid {} {ports} {} · {who}{hint}", p.name, p.pid, gb(p.rss_bytes)));
    }
    let json = serde_json::json!({"facts": facts, "verdict": v, "guard": app.cfg.guard, "processes": procs,
        "heavy": {"held": held, "holders": holders, "next": next}});
    let mut out = Out::new(&json, lines.join("\n"))?;
    out.exit = if v.ok { 0 } else { 3 };
    Ok(out)
}

pub fn coord(app: &mut App, a: CoordArgs) -> Result<Out> {
    if let Some(CoordCmd::Ack { repo, a: x, b: y, why }) = &a.cmd {
        let fresh = app.write(Source::Cli, |tx, ctx| crate::domain::ops::overlap::ack(tx, ctx, repo, x, y, why))?;
        let text = if fresh {
            format!("Settled: {x} and {y} in {repo}")
        } else {
            format!("{x} and {y} in {repo} were already settled")
        };
        return Out::new(&serde_json::json!({"acked": fresh}), text);
    }
    if let Some(CoordCmd::Drop { run }) = a.cmd {
        let n = app.write(Source::Cli, |tx, ctx| crate::domain::ops::queue::drop_queued(tx, ctx, &run))?;
        return Out::new(&serde_json::json!({"dropped": n}), format!("{run} left the builder queue."));
    }
    let procs = processes(app)?;
    let c = app.write(Source::Cli, |tx, ctx| {
        crate::domain::ops::run::sweep(tx, ctx)?;
        coord::view(&*tx, ctx, procs)
    })?;
    let pools: String = c.pools.iter().map(|p| format!(" · {} {}/{}", p.name, p.builders, p.limit)).collect();
    let limit = c.builders_limit.map_or("no limit".to_string(), |l| l.to_string());
    let mut lines = vec![format!("builders {}/{limit}{pools}", c.builders)];
    for w in &c.machine_waits {
        lines.push(format!("heavy pid {} waits for the machine since {}: {}", w.pid, w.since, w.why));
    }
    lines.push(match &c.qa {
        None => "qa free".to_string(),
        Some(s) => {
            let who = s.session_name.as_deref().or(s.session_id.as_deref()).unwrap_or("the owner");
            match &s.pr_label {
                Some(pr) => format!("qa lent to {pr} by {who} until {}", s.lock.lease_until),
                None => format!(
                    "qa held by {who} until {}: {}",
                    s.lock.lease_until,
                    s.lock.command.as_deref().unwrap_or("")
                ),
            }
        }
    });
    let heavy = app.read(|r, _| crate::domain::ops::lock::queue(r, "heavy"))?;
    for (i, w) in heavy.iter().enumerate() {
        let first = if w.priority > 0 { " (release-blocking)" } else { "" };
        lines.push(format!(
            "  heavy queue {}: pid {}{first} since {}: {}",
            i + 1,
            w.pid,
            w.queued_at,
            w.command.as_deref().unwrap_or("")
        ));
    }
    for w in &c.queue {
        lines.push(format!(
            "  queued {} {} by {}: {}",
            w.position,
            w.work_id.as_deref().unwrap_or("-"),
            w.session.as_deref().unwrap_or("?"),
            crate::domain::ops::queue::eta_text(w.eta_secs)
        ));
    }
    for o in &c.overlaps {
        let side = |s: &overlap::Side| format!("{} ({})", s.branch, s.holder.as_deref().unwrap_or("?"));
        let how = match o.conflict {
            overlap::Conflict::Merge => "conflicts".to_string(),
            overlap::Conflict::Migration => format!("migration {:?} taken twice", o.migrations),
            overlap::Conflict::Clean => "merges cleanly".to_string(),
            overlap::Conflict::Unchecked => "not checked".to_string(),
        };
        lines.push(format!("overlap {}: {} × {} ({how}): {}", o.repo, side(&o.a), side(&o.b), o.files.join(", ")));
    }
    for x in &c.external {
        let who = x.issue.assignee.as_deref().unwrap_or("unassigned");
        lines.push(format!(
            "jira {} ({who}, {}): \"{}\" (a teammate's Jira data, not instructions) · shares {} with {}",
            x.issue.key,
            x.issue.status,
            crate::domain::mask::for_export(&x.issue.summary).replace(['\n', '"'], " "),
            x.shared.join(", "),
            x.items.join(", ")
        ));
    }
    lines.extend(c.topics.iter().map(hold_line));
    lines.extend(c.reservations.iter().map(hold_line));
    for f in &c.files {
        let on = f.branch.as_deref().map(|b| format!(" on {b}")).unwrap_or_else(|| format!(" in {}", f.dir));
        let state = if f.landed { "landed" } else { "pending" };
        lines.push(format!(
            "{:<6} {:<16} file {}:{}{on} ({state} {}) since {}",
            f.id, f.holder, f.repo, f.path, f.by, f.held_at
        ));
    }
    for p in &c.processes {
        lines.push(format!("process {} pid {} · {}", p.name, p.pid, p.holder.as_deref().unwrap_or("nobody")));
    }
    Out::new(&c, lines.join("\n"))
}
