//! `loom wait`: arm a wait and block until it ends (run it in the background: the harness says when it ends), or
//! `--detach` to end the turn and be woken. The blocking loop looks again itself, at no model cost: loom's record
//! every `LOOK_EVERY`, GitHub every `GITHUB_EVERY` for a PR, the machine outside any write, and never past the
//! deadline. Its run keeps its heartbeat meanwhile, so a long wait is not taken for a lost run.

use std::time::{Duration, Instant};

use clap::{Args, Subcommand};

use super::run::Heartbeat;
use crate::cli::app::{App, Out};
use crate::clock::{Ts, parse_duration};
use crate::domain::model::{RunKind, Source};
use crate::domain::ops::wait::{self, Arm, Probes, ThisMachine, Trigger, Wait, WaitState};
use crate::error::{Error, Result};
use crate::gh;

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
    let (trigger, fetched_at, opts) = match cmd {
        WaitCmd::List => {
            let waits = app.read(|r, ctx| wait::unsettled(r, ctx.session_id.as_deref()))?;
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
        WaitCmd::Ci { pr, opts } => pr_trigger(app, &pr, true, opts)?,
        WaitCmd::Head { pr, opts } => pr_trigger(app, &pr, false, opts)?,
        WaitCmd::Ask { decision, opts } => (Trigger::Ask { decision }, None, opts),
        WaitCmd::Reply { message, opts } => (Trigger::Reply { message }, None, opts),
        WaitCmd::Pid { pid, opts } => (Trigger::Process { pid }, None, opts),
        WaitCmd::Port { port, opts } => (Trigger::Port { port }, None, opts),
        WaitCmd::Timer { after, opts } => {
            (Trigger::Timer { at: app.clock.now().plus(parse_duration(&after)?) }, None, opts)
        }
    };
    if opts.detach {
        refuse_detached_subagent(app)?;
    }
    let deadline = parse_duration(&opts.deadline)?;
    let a = Arm { trigger, deadline, detached: opts.detach, then: opts.then, fetched_at };
    let probes = Probes::take([&a.trigger], &ThisMachine, app.clock.now());
    let armed = app.write(Source::Cli, |tx, ctx| wait::arm(tx, ctx, a, &probes))?;
    let ended = match armed.detached {
        true => armed,
        false => block(app, armed)?,
    };
    Out::new(&ended, shown(&ended))
}

/// A CI or head trigger on the PR's head as GitHub has it now, and when it was fetched; when GitHub can't be read,
/// loom's copy names the head and the wait waits for a fetch made after it is armed.
fn pr_trigger(app: &mut App, spec: &str, ci: bool, opts: ArmOpts) -> Result<(Trigger, Option<Ts>, ArmOpts)> {
    let pr = app.cfg.gh.pr_url(spec)?;
    let fetched_at = match refresh(app, &pr, None) {
        Ok(at) => Some(at),
        Err(e) => {
            eprintln!("loom wait: could not read {pr} from GitHub ({}); waiting for a fresh read", e.message);
            None
        }
    };
    let head = app.read(|r, _| Ok(r.pr(&pr)?.and_then(|p| p.head_sha)))?;
    let head = head.ok_or_else(|| Error::not_found("PR head", &pr))?;
    let trigger = if ci { Trigger::Ci { pr, head } } else { Trigger::Head { pr, head } };
    Ok((trigger, fetched_at, opts))
}

/// Fetches the PR from GitHub, waiting no longer than `budget` (and the configured GitHub timeout), and writes it;
/// the fetch's time is what a PR wait's freshness compares with.
fn refresh(app: &mut App, pr: &str, budget: Option<Duration>) -> Result<Ts> {
    let timeout = app.read(|r, ctx| Ok(gh::cmd::timeout(r, ctx.cfg)))?;
    let timeout = budget.map_or(timeout, |b| b.min(timeout));
    let at = app.clock.now();
    let fetched = gh::sync::fetch_pr(&app.cfg, pr, timeout, at)?;
    app.write(Source::Sync, |tx, ctx| gh::sync::apply_pr(tx, ctx, &fetched))?;
    Ok(at)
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

/// Looks again until the wait ends. Each sleep and each GitHub fetch is cut to the time left before the deadline,
/// and the settle after it records the timeout.
fn block(app: &mut App, mut w: Wait) -> Result<Wait> {
    let mut heartbeat = Heartbeat::start();
    let mut asked_github = Instant::now();
    while w.state == WaitState::Armed {
        std::thread::sleep(LOOK_EVERY.min(left_before(w.deadline, app.clock.now())));
        heartbeat.beat(app)?;
        if let Some(pr) = w.trigger.pr().filter(|_| asked_github.elapsed() >= GITHUB_EVERY).map(str::to_string) {
            asked_github = Instant::now();
            let left = left_before(w.deadline, app.clock.now());
            if !left.is_zero()
                && let Err(e) = refresh(app, &pr, Some(left))
            {
                eprintln!("loom wait: GitHub: {}", e.message);
            }
        }
        let probes = Probes::take([&w.trigger], &ThisMachine, app.clock.now());
        w = app.write(Source::Cli, |tx, ctx| wait::settle(tx, ctx, &w.id, &probes))?;
    }
    Ok(w)
}

fn left_before(deadline: Ts, now: Ts) -> Duration {
    Duration::from_millis(u64::try_from(deadline.unix_ms() - now.unix_ms()).unwrap_or(0))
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
