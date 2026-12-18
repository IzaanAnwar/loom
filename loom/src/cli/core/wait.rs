//! `loom wait`: arm a wait and block until it fires (run it in the background: the harness says when it ends), or
//! `--detach` to end the turn and be woken. The blocking loop looks again itself, at no model cost; for a PR it
//! asks GitHub at most every `GITHUB_EVERY`.

use std::time::{Duration, Instant};

use clap::{Args, Subcommand};

use crate::cli::app::{App, Out};
use crate::cli::sync::sync_pr;
use crate::clock::parse_duration;
use crate::domain::model::{RunKind, Source};
use crate::domain::ops::wait::{self, Arm, ThisMachine, Trigger, Wait, WaitState};
use crate::error::{Error, Result};

/// How often the blocking loop reads loom's record again.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// How often it asks GitHub about a PR it waits on.
const GITHUB_EVERY: Duration = Duration::from_secs(30);

#[derive(Debug, Subcommand)]
pub enum WaitCmd {
    /// CI finishing on the PR's current head: `loom wait ci app#728`.
    Ci {
        pr: String,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// The PR's head changing, or the PR merging or closing.
    Head {
        pr: String,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// An answer to D-n, or its close.
    Ask {
        decision: String,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// A reply to M-n.
    Reply {
        message: String,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// A process exiting.
    Pid {
        pid: u32,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// Something listening on a local port.
    Port {
        port: u16,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// A span of time: `loom wait timer 10m`.
    Timer {
        after: String,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// This session's armed waits.
    List,
    /// One wait: what it waits for, how it ended, and what its waiter said it would do next.
    Show {
        id: String,
    },
    Cancel {
        id: String,
    },
}

#[derive(Debug, Args)]
pub struct ArmOpts {
    /// How long it may wait before it times out (at most 7d).
    #[arg(long = "for", default_value = "24h")]
    pub deadline: String,
    /// Return at once; the session's inbox checks the wait and its end wakes the session. Main agents only.
    #[arg(long)]
    pub detach: bool,
    /// What you will do once it fires, shown with the fire.
    #[arg(long)]
    pub then: Option<String>,
}

pub fn run(app: &mut App, cmd: WaitCmd) -> Result<Out> {
    let (trigger, opts) = match cmd {
        WaitCmd::List => {
            let waits = app.read(|r, ctx| wait::armed(r, ctx.now, ctx.session_id.as_deref()))?;
            let lines: Vec<String> = waits.iter().map(line).collect();
            return Out::new(&waits, if lines.is_empty() { "No armed waits.".into() } else { lines.join("\n") });
        }
        WaitCmd::Show { id } => {
            let w = app.read(|r, _| wait::get(r, &id))?;
            return Out::new(&w, shown(&w));
        }
        WaitCmd::Cancel { id } => {
            let w = app.write(Source::Cli, |tx, ctx| wait::cancel(tx, ctx, &id))?;
            return Out::new(&w, format!("{} cancelled", w.id));
        }
        WaitCmd::Ci { pr, opts } => (pr_trigger(app, &pr, true)?, opts),
        WaitCmd::Head { pr, opts } => (pr_trigger(app, &pr, false)?, opts),
        WaitCmd::Ask { decision, opts } => (Trigger::Ask { decision }, opts),
        WaitCmd::Reply { message, opts } => (Trigger::Reply { message }, opts),
        WaitCmd::Pid { pid, opts } => (Trigger::Process { pid }, opts),
        WaitCmd::Port { port, opts } => (Trigger::Port { port }, opts),
        WaitCmd::Timer { after, opts } => (Trigger::Timer { at: app.clock.now().plus(parse_duration(&after)?) }, opts),
    };
    if opts.detach {
        refuse_detached_subagent(app)?;
    }
    let a = Arm { trigger, deadline: parse_duration(&opts.deadline)?, detached: opts.detach, then: opts.then };
    let armed = app.write(Source::Cli, |tx, ctx| wait::arm(tx, ctx, a, &ThisMachine))?;
    let ended = match armed.detached {
        true => armed,
        false => block(app, armed)?,
    };
    Out::new(&ended, shown(&ended))
}

/// A CI or head trigger on the PR's head as GitHub has it now.
fn pr_trigger(app: &mut App, spec: &str, ci: bool) -> Result<Trigger> {
    let pr = app.cfg.gh.pr_url(spec)?;
    if let Err(e) = sync_pr(app, &pr) {
        eprintln!("loom wait: could not read {pr} from GitHub ({}); using loom's copy", e.message);
    }
    let head = app.read(|r, _| Ok(r.pr(&pr)?.and_then(|p| p.head_sha)))?;
    let head = head.ok_or_else(|| Error::not_found("PR head", &pr))?;
    Ok(if ci { Trigger::Ci { pr, head } } else { Trigger::Head { pr, head } })
}

/// A subagent's turn cannot be resumed once it ends, so its waits block (in the background).
fn refuse_detached_subagent(app: &mut App) -> Result<()> {
    let kind =
        app.read(|r, ctx| Ok(ctx.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().map(|run| run.kind)))?;
    match kind {
        Some(k) if k != RunKind::Session => Err(Error::usage(
            "a subagent can't be woken once it stops: run `loom wait` without --detach, in the background",
        )),
        _ => Ok(()),
    }
}

/// Looks again until the wait ends: loom's record every `LOOK_EVERY`, GitHub every `GITHUB_EVERY` for a PR.
fn block(app: &mut App, mut w: Wait) -> Result<Wait> {
    let pr = match &w.trigger {
        Trigger::Ci { pr, .. } | Trigger::Head { pr, .. } => Some(pr.clone()),
        _ => None,
    };
    let mut asked_github = Instant::now();
    while w.state == WaitState::Armed {
        std::thread::sleep(LOOK_EVERY);
        if let Some(pr) = pr.as_deref().filter(|_| asked_github.elapsed() >= GITHUB_EVERY) {
            asked_github = Instant::now();
            if let Err(e) = sync_pr(app, pr) {
                eprintln!("loom wait: GitHub: {}", e.message);
            }
        }
        w = app.write(Source::Cli, |tx, ctx| wait::settle(tx, ctx, &w.id, &ThisMachine))?;
    }
    Ok(w)
}

fn line(w: &Wait) -> String {
    let how = if w.detached { "detached" } else { "blocking" };
    format!("{} {how}, waits for {} until {}", w.id, w.trigger.describe(), w.deadline)
}

fn shown(w: &Wait) -> String {
    let state = match (&w.state, &w.found) {
        (WaitState::Fired, Some(f)) => format!("{} fired ({}): {}", w.id, f.outcome, f.detail),
        (WaitState::TimedOut, _) => {
            format!("{} timed out at {} before {} happened", w.id, w.deadline, w.trigger.describe())
        }
        (WaitState::Cancelled, _) => format!("{} was cancelled", w.id),
        _ => format!("{}; loom wakes this session when it ends", line(w)),
    };
    match &w.then {
        Some(then) if w.state != WaitState::Armed => format!("{state}\nNext, as you said: {then}"),
        _ => state,
    }
}
