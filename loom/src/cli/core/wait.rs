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
use crate::domain::ops::wait::{self, Arm, Found, PinnedBy, Probes, ThisMachine, Trigger, Wait, WaitState};
use crate::error::{Error, ErrorCode, Result};
use crate::gh;

/// How often the blocking loop reads loom's record again.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// How often it asks GitHub about a PR it waits on.
const GITHUB_EVERY: Duration = Duration::from_secs(30);
/// How long a blocking timer's end may wait for the database: past it the timer still ends on time, and the next
/// settle (the inbox, `loom serve`'s sweep) records its fire at its due time.
const TIMER_END_GRACE: Duration = Duration::from_millis(100);

#[derive(Debug, Subcommand)]
pub enum WaitCmd {
    /// CI finishing on the PR's current head: `loom wait ci app#728`.
    Ci {
        pr: String,
        /// The commit to wait on; else this clone's push GitHub does not show yet, else GitHub's head.
        #[arg(long)]
        head: Option<String>,
        #[command(flatten)]
        opts: ArmOpts,
    },
    /// The PR's head moving from one commit, whoever moves it, or the PR merging or closing.
    Head {
        pr: String,
        /// The commit it moves from; else this clone's push GitHub does not show yet, else GitHub's head.
        #[arg(long)]
        head: Option<String>,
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
    /// How long it may wait before it times out.
    #[arg(long = "for", value_parser = Span::parse, default_value_t = Span(wait::DEADLINE_DEFAULT))]
    pub deadline: Span,
    /// Return at once; the session's inbox checks the wait and its end wakes the session. Main agents only.
    #[arg(long)]
    pub detach: bool,
    /// What you will do once it fires, shown with the fire.
    #[arg(long)]
    pub then: Option<String>,
}

/// A wait to arm, as the command gave it: a PR wait also with its fetch's time and where its commit came from.
struct Armed {
    trigger: Trigger,
    fetched_at: Option<Ts>,
    pinned_by: Option<PinnedBy>,
    opts: ArmOpts,
}

impl Armed {
    fn on(trigger: Trigger, opts: ArmOpts) -> Armed {
        Armed { trigger, fetched_at: None, pinned_by: None, opts }
    }
}

pub fn run(app: &mut App, cmd: WaitCmd) -> Result<Out> {
    let cmd = match cmd {
        WaitCmd::Timer { after, opts } if !opts.detach => return timer(app, parse_duration(&after)?, opts),
        other => other,
    };
    let Armed { trigger, fetched_at, pinned_by, opts } = match cmd {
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
        WaitCmd::Ci { pr, head, opts } => pr_trigger(app, &pr, true, head, opts)?,
        WaitCmd::Head { pr, head, opts } => pr_trigger(app, &pr, false, head, opts)?,
        WaitCmd::Ask { decision, opts } => Armed::on(Trigger::Ask { decision }, opts),
        WaitCmd::Reply { message, opts } => Armed::on(Trigger::Reply { message }, opts),
        WaitCmd::Pid { pid, opts } => Armed::on(Trigger::Process { pid }, opts),
        WaitCmd::Port { port, opts } => Armed::on(Trigger::Port { port }, opts),
        WaitCmd::Timer { after, opts } => {
            Armed::on(Trigger::Timer { at: app.clock.now().plus(parse_duration(&after)?) }, opts)
        }
    };
    if opts.detach {
        refuse_detached_subagent(app)?;
    }
    let a = Arm { trigger, deadline: opts.deadline.0, detached: opts.detach, then: opts.then, fetched_at, pinned_by };
    let probes = Probes::take([&a.trigger], &ThisMachine, app.clock.now());
    let armed = app.write(Source::Cli, |tx, ctx| wait::arm(tx, ctx, a, &probes))?;
    match armed.detached {
        true => Out::new(&armed, shown(&armed)),
        false => block(app, armed).and_then(|(ended, recorded)| ended_out(&ended, recorded)),
    }
}

/// A CI or head trigger on the PR, pinned on one commit (`wait::pin`): `head` when given, else this clone's push GitHub
/// does not show yet, else GitHub's head as fetched now. It is never armed on loom's stored row, which may name a head
/// the branch has left: when GitHub can't be read, nothing is armed.
fn pr_trigger(app: &mut App, spec: &str, ci: bool, head: Option<String>, opts: ArmOpts) -> Result<Armed> {
    let pr = app.cfg.gh.pr_url(spec)?;
    let is_sha = |h: &str| (7..=40).contains(&h.len()) && h.chars().all(|c| c.is_ascii_hexdigit());
    if let Some(h) = head.as_deref().filter(|h| !is_sha(h)) {
        return Err(Error::usage(format!("--head takes a commit sha (7 to 40 hex digits), not {h:?}")));
    }
    let fetched = refresh(app, &pr, None).map_err(|e| {
        Error::refused(format!(
            "could not read {pr} from GitHub ({}), so nothing is armed: arm it again, or wait on something else",
            e.message
        ))
    })?;
    let github = fetched.head().ok_or_else(|| Error::not_found("PR head", &pr))?;
    let pushed = match head {
        Some(_) => None,
        None => {
            std::env::current_dir().ok().and_then(|dir| gh::pushed::recent_push(&dir, &github.repo, &github.branch))
        }
    };
    let (head, pinned_by) = wait::pin(head.as_deref(), &github.sha, pushed.as_ref(), app.clock.now());
    let trigger = if ci { Trigger::Ci { pr, head } } else { Trigger::Head { pr, head } };
    Ok(Armed { trigger, fetched_at: Some(fetched.at()), pinned_by: Some(pinned_by), opts })
}

/// A wait's span as `--for` takes it ("90s", "15m", "24h", "7d"), shown in its largest whole unit.
#[derive(Clone, Copy, Debug)]
pub struct Span(Duration);

impl Span {
    fn parse(s: &str) -> std::result::Result<Span, String> {
        parse_duration(s).map(Span).map_err(|e| e.message)
    }
}

impl std::fmt::Display for Span {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let secs = self.0.as_secs();
        let unit =
            [(86_400, "d"), (3600, "h"), (60, "m")].into_iter().find(|(n, _)| secs > 0 && secs.is_multiple_of(*n));
        match unit {
            Some((n, u)) => write!(f, "{}{u}", secs / n),
            None => write!(f, "{secs}s"),
        }
    }
}

/// Fetches the PR from GitHub, waiting no longer than `budget` (and the configured GitHub timeout), and writes it;
/// the fetch's time is what a PR wait's freshness compares with.
fn refresh(app: &mut App, pr: &str, budget: Option<Duration>) -> Result<gh::sync::PrFetch> {
    let (timeout, have) = app.read(|r, ctx| Ok((gh::cmd::timeout(r, ctx.cfg), gh::required::Required::load(r)?)))?;
    let timeout = budget.map_or(timeout, |b| b.min(timeout));
    let fetched = gh::sync::fetch_pr(&app.cfg, pr, &have, timeout, app.clock.now())?;
    let _memo = gh::cmd::git_memo();
    // Only a speed-up: if this read fails, the write reads the clones itself.
    let _ = app.read(|r, ctx| gh::sync::warm(r, ctx.cfg, fetched.response(), ctx.now));
    app.write(Source::Sync, |tx, ctx| gh::sync::apply_pr(tx, ctx, &fetched))?;
    // What the write asked of GitHub's commits and couldn't fetch under the lock, kept for the next read.
    gh::heads::answer_pending(&app.cfg);
    if gh::heads::unsaved() {
        app.write(Source::Sync, |tx, _| gh::heads::save(tx))?;
    }
    Ok(fetched)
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
/// and the settle after it records the timeout. The database only records the wait: a beat, read, refresh or settle
/// that finds it busy is tried again at the next look, and no write waits past the deadline. A wait past its deadline
/// whose end can't be recorded ends unrecorded (false) as its probes showed it: fired when a process or port trigger
/// happened by the deadline, otherwise timed out.
fn block(app: &mut App, mut w: Wait) -> Result<(Wait, bool)> {
    let mut heartbeat = Heartbeat::start(app.clock.now());
    let mut asked_github = app.clock.now();
    let mut shown_hold = None;
    let mut said_busy = false;
    let mut seen = None;
    let ends = Instant::now() + left_before(w.deadline, app.clock.now());
    let by = ends + TIMER_END_GRACE;
    while w.state == WaitState::Armed {
        std::thread::sleep(LOOK_EVERY.min(left_before(w.deadline, app.clock.now())));
        busy_ok(bounded(app, by, |app| heartbeat.beat(app)), &mut said_busy)?;
        let now = app.clock.now();
        let row = match w.trigger.pr() {
            Some(pr) => busy_ok(app.read(|r, _| r.pr(pr)), &mut said_busy)?.flatten(),
            None => None,
        };
        let hold = row.as_ref().filter(|_| w.trigger.on() == "ci").and_then(|p| p.detail.ci_hold.clone());
        if hold.is_some() && hold != shown_hold {
            crate::errln!("loom wait: {}: {}", w.trigger.describe(), hold.as_deref().unwrap_or_default());
            shown_hold = hold;
        }
        let github_due = asks_github(asked_github, row.map(|p| p.synced_at), now);
        if let Some(pr) = w.trigger.pr().filter(|_| github_due).map(str::to_string) {
            asked_github = now;
            let left = left_before(w.deadline, app.clock.now());
            if !left.is_zero()
                && let Err(e) = bounded(app, by, |app| refresh(app, &pr, Some(left)))
            {
                crate::errln!("loom wait: GitHub: {}", e.message);
            }
        }
        let probes = Probes::take([&w.trigger], &ThisMachine, app.clock.now());
        let settled = bounded(app, by, |app| app.write(Source::Cli, |tx, ctx| wait::settle(tx, ctx, &w.id, &probes)));
        match busy_ok(settled, &mut said_busy)? {
            Some(settled) => w = settled,
            None => {
                seen = seen.or_else(|| wait::fired_unrecorded(&w, &probes));
                if Instant::now() >= ends {
                    return Ok((seen.unwrap_or_else(|| timed_out(w)), false));
                }
            }
        }
    }
    Ok((w, true))
}

fn timed_out(mut w: Wait) -> Wait {
    w.state = WaitState::TimedOut;
    w.ended_at = Some(w.deadline);
    w
}

/// A database step of a blocking wait: None when the database was busy (said once), or stayed busy up to the
/// wait's deadline, to be tried at the next look.
fn busy_ok<T>(step: Result<T>, said: &mut bool) -> Result<Option<T>> {
    match step {
        Err(e) if matches!(e.code, ErrorCode::Busy | ErrorCode::Timeout) => {
            if !*said {
                crate::errln!("loom wait: {}; the wait goes on and records at its next look", e.message);
                *said = true;
            }
            Ok(None)
        }
        other => other.map(Some),
    }
}

/// A wait as it ended; one whose end the database hasn't recorded yet says so (`recorded: false`).
fn ended_out(w: &Wait, recorded: bool) -> Result<Out> {
    if recorded {
        return Out::new(w, shown(w));
    }
    let mut json = serde_json::to_value(w).map_err(|e| Error::internal(e.to_string()))?;
    json["recorded"] = false.into();
    Out::new(&json, format!("{} (recorded at loom's next settle)", shown(w)))
}

/// A blocking timer keeps time on the monotonic clock; the database only records it. Its arm, beats and end are
/// written best-effort, each bounded by the time it has, so a busy database never fails it or makes it late. Any
/// other error, such as a bad `--for`, fails it as it fails every wait.
fn timer(app: &mut App, span: Duration, opts: ArmOpts) -> Result<Out> {
    wait::check_deadline(opts.deadline.0)?;
    let due = Instant::now() + span.min(opts.deadline.0);
    let fires = span <= opts.deadline.0;
    let trigger = Trigger::Timer { at: app.clock.now().plus(span) };
    let probes = Probes::take([&trigger], &ThisMachine, app.clock.now());
    let a = Arm {
        trigger: trigger.clone(),
        deadline: opts.deadline.0,
        detached: false,
        then: opts.then.clone(),
        fetched_at: None,
        pinned_by: None,
    };
    let armed = bounded(app, due, |app| app.write(Source::Cli, |tx, ctx| wait::arm(tx, ctx, a, &probes)));
    let mut w = match armed {
        Ok(w) => Some(w),
        Err(e) if matches!(e.code, ErrorCode::Busy | ErrorCode::Timeout) => {
            crate::errln!("loom wait: the timer runs unrecorded: {}", e.message);
            None
        }
        Err(e) => return Err(e),
    };
    let mut heartbeat = Heartbeat::start(app.clock.now());
    while w.as_ref().is_none_or(|w| w.state == WaitState::Armed)
        && let Some(left) = due.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())
    {
        std::thread::sleep(LOOK_EVERY.min(left));
        let _ = bounded(app, due, |app| heartbeat.beat(app));
    }
    if let Some(armed) = w.as_ref().filter(|w| w.state == WaitState::Armed) {
        let probes = Probes::take([&armed.trigger], &ThisMachine, app.clock.now());
        let id = armed.id.clone();
        let end = Instant::now() + TIMER_END_GRACE;
        if let Ok(settled) =
            bounded(app, end, |app| app.write(Source::Cli, |tx, ctx| wait::settle(tx, ctx, &id, &probes)))
        {
            w = Some(settled);
        }
    }
    match w {
        Some(w) if w.state != WaitState::Armed => Out::new(&w, shown(&w)),
        Some(w) => ended_out(&timer_end(w, fires), false),
        None => {
            let state = if fires { "fired" } else { "timed_out" };
            let mut text = format!("the timer ended ({state}); loom's database was busy, so it is not recorded");
            if let Some(then) = &opts.then {
                text.push_str(&format!("\nNext, as you said: {then}"));
            }
            Out::new(&serde_json::json!({"trigger": trigger, "state": state, "recorded": false}), text)
        }
    }
}

/// The timer's end as it happened, for a wait whose end the database has not recorded yet.
fn timer_end(mut w: Wait, fires: bool) -> Wait {
    let Trigger::Timer { at } = w.trigger.clone() else { return w };
    if fires {
        w.state = WaitState::Fired;
        w.found = Some(Found { outcome: "due".into(), detail: format!("{at} came") });
        w.ended_at = Some(at);
    } else {
        w.state = WaitState::TimedOut;
        w.ended_at = Some(w.deadline);
    }
    w
}

/// Runs `f` with no wait for the database lock past `by`.
fn bounded<T>(app: &mut App, by: Instant, f: impl FnOnce(&mut App) -> Result<T>) -> Result<T> {
    app.db.set_deadline(by)?;
    let out = f(app);
    app.db.clear_deadline()?;
    out
}

/// Whether a blocking wait reads its PR from GitHub now: `GITHUB_EVERY` after the latest read by anyone (this wait,
/// another wait, the sync), so every waiter on a PR shares one read.
fn asks_github(asked: Ts, synced: Option<Ts>, now: Ts) -> bool {
    let last = synced.map_or(asked, |s| s.max(asked));
    now.unix_ms() - last.unix_ms() >= github_every().as_millis() as i64
}

/// `GITHUB_EVERY`, or `LOOM_GITHUB_EVERY_MS` in a test build.
fn github_every() -> Duration {
    #[cfg(feature = "test-fault")]
    if let Some(ms) = std::env::var("LOOM_GITHUB_EVERY_MS").ok().and_then(|v| v.parse().ok()) {
        return Duration::from_millis(ms);
    }
    GITHUB_EVERY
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

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        cmd: WaitCmd,
    }

    fn deadline(args: &[&str]) -> Duration {
        match Cli::try_parse_from(args).unwrap().cmd {
            WaitCmd::Timer { opts, .. } => opts.deadline.0,
            _ => unreachable!(),
        }
    }

    /// A waiter skips its GitHub read when anyone read the PR within `GITHUB_EVERY`.
    #[test]
    fn a_waiter_asks_github_only_when_nobody_read_the_pr_lately() {
        let t0: Ts = "2026-12-22T18:00:00Z".parse().unwrap();
        let at = |secs: u64| t0.plus(Duration::from_secs(secs));
        assert!(asks_github(t0, None, at(30)), "nobody else read it: its own turn");
        assert!(!asks_github(t0, None, at(10)));
        assert!(!asks_github(t0, Some(at(20)), at(30)), "another poller read it 10 s ago");
        assert!(asks_github(t0, Some(at(20)), at(50)));
        assert!(asks_github(at(20), Some(t0), at(50)), "an older row is no fresher read");
    }

    /// Review S61: `--for` defaults to the domain's `DEADLINE_DEFAULT`, so the two cannot drift.
    #[test]
    fn a_wait_without_for_takes_the_domains_default() {
        assert_eq!(deadline(&["wait", "timer", "10m"]), wait::DEADLINE_DEFAULT);
        assert_eq!(deadline(&["wait", "timer", "10m", "--for", "90s"]), Duration::from_secs(90));
        for (secs, shown) in [(90, "90s"), (900, "15m"), (86_400, "1d"), (7_200, "2h")] {
            assert_eq!(Span(Duration::from_secs(secs)).to_string(), shown);
        }
    }
}
