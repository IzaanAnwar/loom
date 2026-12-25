//! Supervision by progress, not heartbeat. A run can stay alive while it makes no progress, or while it runs
//! the same failing command again and again. Each sweep checks every live run: "looping" when its newest tool calls
//! are the same failing command `LOOP_AT` times in a row, "stalled" when the agent makes no tool call of its own for
//! longer than its kind's limit and waits on nothing loom tracks, or holds a lease or a wait past that hold's own
//! limit. A run lost with no tool call is "lost". A run that handed back is never flagged. Each is said once
//! (`run.flagged`, deduped by run, kind and the fact it is about), by loom itself, to the session that started the run.
//!
//! A transcript is read outside any write transaction: a sweep that can't read them (`Transcripts::Unread`) leaves
//! the runs whose verdict needs one to a sweep that did (`transcript_candidates`, `read_transcripts`).

mod transcript;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::call::{Block, Call};
use super::{Ctx, emit, live_states};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, EventQuery, Reader, RunQuery, Tx};

pub use transcript::{LastCall, roots as transcript_roots};

pub const RUN_FLAGGED: &str = "run.flagged";
/// The same failing command this many times in a row is a loop.
pub const LOOP_AT: usize = 5;
/// Without enough finished runs of its kind, a run is stalled after this long with no activity.
const STALL_FALLBACK: Duration = Duration::from_secs(60 * 60);
/// No kind's limit is shorter than this, nor than `runs.lost_after`.
const STALL_FLOOR: Duration = Duration::from_secs(20 * 60);
/// A lease or a blocking wait hides a quiet run for at most this long.
const MAX_HOLD: Duration = Duration::from_secs(2 * 3600);
/// A run lost this recently is told to its lead.
const LOST_NOTICE_WINDOW: Duration = Duration::from_secs(3600);
const MIN_RUNS: usize = 5;
/// Meta key prefix: when the run's own agent last finished a tool call.
const CALLED: &str = "run.called.";
const LOST_NO_HEARTBEAT: &str = "no heartbeat";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Flag {
    pub run_id: String,
    /// looping, stalled or lost.
    pub kind: String,
    pub why: String,
    /// The fact it is about (the newest failing call, or when the quiet began or the run was lost, in ms), for saying
    /// it once.
    pub anchor: i64,
}

/// What a sweep knows of the runs' transcripts.
#[derive(Clone, Debug, Default)]
pub enum Transcripts {
    /// None read: a run whose verdict needs its transcript is left to a sweep that read it.
    #[default]
    Unread,
    /// The newest call of each run read, by run id; `None` when its file could not be read.
    Read(BTreeMap<String, Option<LastCall>>),
}

enum Seen {
    NoTranscript,
    Needed(String),
    Read(Option<LastCall>),
}

impl Transcripts {
    fn of(&self, run: &Run) -> Seen {
        match (run.transcript_path.as_deref(), self) {
            (None, _) => Seen::NoTranscript,
            (Some(p), Transcripts::Unread) => Seen::Needed(p.to_string()),
            (Some(p), Transcripts::Read(m)) => match m.get(&run.id) {
                Some(last) => Seen::Read(last.clone()),
                None => Seen::Needed(p.to_string()),
            },
        }
    }
}

enum Verdict {
    Fine,
    /// The run id and its transcript path.
    NeedsTranscript(String, String),
    Flag(Flag),
}

/// What every run's verdict reads, loaded once per sweep: tool calls in flight, live leases and fresh queue places.
struct Scene {
    calls: Vec<Call>,
    locks: Vec<Lock>,
    queue: Vec<LockWait>,
}

impl Scene {
    fn load(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Scene> {
        Ok(Scene {
            calls: super::call::in_flight(r, None)?,
            locks: r.locks()?.into_iter().filter(|l| l.lease_until > now).collect(),
            queue: super::lock::fresh_waits(r, cfg, now)?,
        })
    }
}

/// The run's own agent finished a tool call at `at` (PostToolUse). Loom's lease renewals and wait loops beat the
/// run too, but only this counts as the agent's activity.
pub fn tool_called(tx: &mut dyn Tx, run_id: &str, at: Ts) -> Result<()> {
    tx.set_meta(&format!("{CALLED}{run_id}"), &at.to_string())
}

fn last_tool_call(r: &dyn Reader, run_id: &str) -> Result<Option<Ts>> {
    Ok(r.meta(&format!("{CALLED}{run_id}"))?.and_then(|v| v.parse().ok()))
}

/// The run's newest tool calls are one command failing `LOOP_AT` times in a row.
pub fn looping(r: &dyn Reader, run_id: &str) -> Result<Option<Flag>> {
    let calls = r.events(&EventQuery {
        run_id: Some(run_id.to_string()),
        kinds: vec![ty::TOOL_BASH.into()],
        newest_first: true,
        limit: Some(LOOP_AT),
        ..Default::default()
    })?;
    if calls.len() < LOOP_AT {
        return Ok(None);
    }
    let norm = |e: &Event| e.subject.as_deref().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    let first = norm(&calls[0]);
    let all_same_fail =
        !first.is_empty() && calls.iter().all(|e| e.outcome.as_deref() == Some("fail") && norm(e) == first);
    Ok(all_same_fail.then(|| Flag {
        run_id: run_id.to_string(),
        kind: "looping".into(),
        why: format!(
            "the same failing command {LOOP_AT} times in a row: {}",
            first.chars().take(120).collect::<String>()
        ),
        anchor: calls[0].seq,
    }))
}

/// How long a run of this kind may go without a tool call: twice the 85th percentile of its kind's finished runs over
/// the last 30 days, or an hour without enough of them; never under `STALL_FLOOR` or `runs.lost_after`, so a run
/// with no call in flight is told as lost before it could be stalled.
pub fn stall_after(r: &dyn Reader, cfg: &Config, kind: RunKind, now: Ts) -> Result<Duration> {
    let floor = STALL_FLOOR.max(cfg.lost_after()?);
    let mut d = r.run_durations(kind, ExecState::Completed, now.minus(Duration::from_secs(30 * 86_400)))?;
    if d.len() < MIN_RUNS {
        return Ok(STALL_FALLBACK.max(floor));
    }
    d.sort_unstable();
    let i = ((d.len() as f64 * 0.85).ceil() as usize).saturating_sub(1).min(d.len() - 1);
    Ok(Duration::from_secs(d[i].saturating_mul(2)).max(floor))
}

/// A running run with no tool call of its own for longer than `after`, waiting on nothing loom tracks or holding a
/// lease or a wait past that hold's limit.
pub fn stalled(
    r: &dyn Reader,
    cfg: &Config,
    run: &Run,
    now: Ts,
    after: Duration,
    t: &Transcripts,
) -> Result<Option<Flag>> {
    Ok(match judge_running(r, &Scene::load(r, cfg, now)?, run, now, after, t)? {
        Verdict::Flag(f) => Some(f),
        _ => None,
    })
}

fn judge_running(
    r: &dyn Reader,
    scene: &Scene,
    run: &Run,
    now: Ts,
    after: Duration,
    t: &Transcripts,
) -> Result<Verdict> {
    if run.exec_state != ExecState::Running || run.kind == RunKind::Session {
        return Ok(Verdict::Fine);
    }
    let calls = own_calls(scene, run);
    let mut since = last_activity(r, run, &calls)?;
    if !quiet_past(now, since, after) {
        return Ok(Verdict::Fine);
    }
    let overdue = match holding(r, scene, run, now, after, &calls)? {
        Holding::Waiting => return Ok(Verdict::Fine),
        Holding::Overdue(hold) => Some(hold),
        Holding::Nothing => None,
    };
    match t.of(run) {
        Seen::Needed(path) => return Ok(Verdict::NeedsTranscript(run.id.clone(), path)),
        Seen::Read(Some(last)) if last.handback => return Ok(Verdict::Fine),
        Seen::Read(Some(last)) => since = since.max(last.at),
        Seen::Read(None) | Seen::NoTranscript => {}
    }
    if !quiet_past(now, since, after) || already_said(r, run, "stalled", since)? {
        return Ok(Verdict::Fine);
    }
    let mins = now.secs_since(since) / 60;
    let why = match overdue {
        Some(hold) => format!("no tool call for {mins} min while it {hold}"),
        None => {
            format!("no tool call for {mins} min and nothing it waits on (its limit is {} min)", after.as_secs() / 60)
        }
    };
    Ok(Verdict::Flag(Flag { run_id: run.id.clone(), kind: "stalled".into(), why, anchor: since.unix_ms() }))
}

/// A run lost for no heartbeat (not for its process exiting), unless it had handed back.
fn judge_lost(r: &dyn Reader, run: &Run, now: Ts, t: &Transcripts) -> Result<Verdict> {
    let lost_quiet = run.end_reason.as_deref().is_some_and(|w| w.starts_with(LOST_NO_HEARTBEAT));
    let Some(ended) = run.ended_at.filter(|_| run.exec_state == ExecState::Lost && lost_quiet) else {
        return Ok(Verdict::Fine);
    };
    // A lost notice already said ends the run's transcript reads too.
    if run.kind == RunKind::Session || already_said(r, run, "lost", ended)? {
        return Ok(Verdict::Fine);
    }
    let mut since = last_activity(r, run, &[])?;
    match t.of(run) {
        Seen::Needed(path) => return Ok(Verdict::NeedsTranscript(run.id.clone(), path)),
        Seen::Read(Some(last)) if last.handback => return Ok(Verdict::Fine),
        Seen::Read(Some(last)) => since = since.max(last.at),
        Seen::Read(None) | Seen::NoTranscript => {}
    }
    let why = format!("no tool call for {} min", now.secs_since(since) / 60);
    Ok(Verdict::Flag(Flag { run_id: run.id.clone(), kind: "lost".into(), why, anchor: ended.unix_ms() }))
}

fn quiet_past(now: Ts, since: Ts, after: Duration) -> bool {
    now.secs_since(since) > after.as_secs() as i64
}

/// The run's tool calls in flight: its subagent's, or the main agent's for a run without one. Only a call that blocks
/// on loom can hide a quiet run, and only up to its hold's limit, so an orphaned call (its PostToolUse never came)
/// can't hide one for long; any other call only dates the agent's activity.
fn own_calls(scene: &Scene, run: &Run) -> Vec<Call> {
    let Some(session) = run.session_id.as_deref() else { return Vec::new() };
    scene.calls.iter().filter(|c| c.session == session && c.agent == run.agent_id).cloned().collect()
}

/// When the run's agent last did anything: it started, finished a tool call, or began one still in flight.
fn last_activity(r: &dyn Reader, run: &Run, calls: &[Call]) -> Result<Ts> {
    let called = last_tool_call(r, &run.id)?;
    let times = [Some(run.started_at), called].into_iter().flatten().chain(calls.iter().map(|c| c.at));
    Ok(times.max().unwrap_or(run.started_at))
}

enum Holding {
    Nothing,
    Waiting,
    /// A hold past its limit, said as "holds heavy for 130 min running `cargo test` (its limit is 120 min)".
    Overdue(String),
}

/// A lease held or a blocking loom call: "holds heavy" / "running `cargo test`", since when, and its limit.
struct Hold {
    what: String,
    doing: String,
    since: Ts,
    cap: Duration,
}

impl Hold {
    fn call(what: String, c: &Call) -> Hold {
        Hold { what, doing: String::new(), since: c.at, cap: MAX_HOLD }
    }
}

/// What the run waits on. A place in a lease's queue, a detached wait and an open owner decision wait without a
/// bound; a held lease and a blocking loom call only up to their own limit (`lease_hold`, `MAX_HOLD`).
fn holding(r: &dyn Reader, scene: &Scene, run: &Run, now: Ts, after: Duration, calls: &[Call]) -> Result<Holding> {
    let (locks, queue) = (&scene.locks, &scene.queue);
    // A subagent's lease call can be filed under its session's run when loom can't tell which subagent ran it.
    let filed =
        |id: &Option<String>| id.is_some() && (id.as_deref() == Some(run.id.as_str()) || *id == run.parent_run_id);
    let mut holds: Vec<Hold> = Vec::new();
    let mut waiting = queue.iter().any(|w| w.run_id.as_deref() == Some(run.id.as_str()));
    for l in locks.iter().filter(|l| l.run_id.as_deref() == Some(run.id.as_str())) {
        holds.push(lease_hold(r, l, after)?);
    }
    for c in calls {
        match &c.blocks {
            None => {}
            Some(Block::Wait) => holds.push(Hold::call(format!("has waited in `{}`", short(&c.command)), c)),
            Some(Block::Lease(domain)) => {
                let same = |d: &str, by: &Option<String>, cmd: &Option<String>| {
                    base(d) == domain && filed(by) && same_command(cmd.as_deref(), &c.command)
                };
                if let Some(l) = locks.iter().find(|l| same(&l.domain, &l.run_id, &l.command)) {
                    holds.push(lease_hold(r, l, after)?);
                } else if queue.iter().any(|w| same(&w.domain, &w.run_id, &w.command)) {
                    waiting = true;
                } else {
                    holds.push(Hold::call(format!("has waited for the {domain} lease"), c));
                }
            }
        }
    }
    // A wait it armed: a detached one wakes it later; a blocking one (a `loom wait`, in a call or in the background)
    // is a hold.
    let armed = super::wait::unsettled(r, run.session_id.as_deref())?;
    for w in armed.iter().filter(|w| w.run.as_deref() == Some(run.id.as_str()) && w.deadline > now) {
        if w.detached {
            waiting = true;
        } else {
            let what = format!("has waited in loom wait {}", w.id);
            holds.push(Hold { what, doing: String::new(), since: w.armed_at, cap: MAX_HOLD });
        }
    }
    if let Some(h) = holds.iter().find(|h| quiet_past(now, h.since, h.cap)) {
        let (mins, cap) = (now.secs_since(h.since) / 60, h.cap.as_secs() / 60);
        return Ok(Holding::Overdue(format!("{} for {mins} min{} (its limit is {cap} min)", h.what, h.doing)));
    }
    if waiting || !holds.is_empty() || asked_owner(r, run)? {
        return Ok(Holding::Waiting);
    }
    Ok(Holding::Nothing)
}

/// An open owner decision it asked.
fn asked_owner(r: &dyn Reader, run: &Run) -> Result<bool> {
    let q = DecisionQuery { run_id: Some(run.id.clone()), states: vec![DecisionState::Open], ..Default::default() };
    Ok(!r.decisions(&q)?.is_empty())
}

/// A held lease, its start, and its limit: twice the domain's 85th-percentile hold, at least the run's own limit,
/// at most `MAX_HOLD` (also without history).
fn lease_hold(r: &dyn Reader, l: &Lock, after: Duration) -> Result<Hold> {
    let domain = base(&l.domain);
    let cap = match super::lock::hold_p85(r, domain)? {
        Some(p85) => Duration::from_secs(p85.saturating_mul(2)).max(after).min(MAX_HOLD),
        None => MAX_HOLD,
    };
    let doing = format!(" running `{}`", short(l.command.as_deref().unwrap_or("?")));
    Ok(Hold { what: format!("holds {domain}"), doing, since: l.acquired_at, cap })
}

/// A lease row's domain without its slot (`heavy#2` is `heavy`).
fn base(domain: &str) -> &str {
    domain.split('#').next().unwrap_or(domain)
}

/// Whether the call runs the lease's command: its letters appear in the call's, quoting and masking aside.
fn same_command(lease: Option<&str>, call: &str) -> bool {
    let letters = |s: &str| s.chars().filter(char::is_ascii_alphanumeric).collect::<String>();
    let wrapped = letters(lease.unwrap_or_default());
    !wrapped.is_empty() && letters(call).contains(&wrapped)
}

fn short(command: &str) -> String {
    let one_line = command.split_whitespace().collect::<Vec<_>>().join(" ");
    match one_line.char_indices().nth(80) {
        Some((i, _)) => format!("{}…", &one_line[..i]),
        None => one_line,
    }
}

/// Whether a flag of this kind is on the run since `since`.
fn already_said(r: &dyn Reader, run: &Run, kind: &str, since: Ts) -> Result<bool> {
    let flagged = r.events(&EventQuery {
        run_id: Some(run.id.clone()),
        kinds: vec![RUN_FLAGGED.into()],
        since: Some(since),
        ..Default::default()
    })?;
    Ok(flagged.iter().any(|e| e.data.get("kind").and_then(Value::as_str) == Some(kind)))
}

fn verdicts(r: &dyn Reader, cfg: &Config, now: Ts, t: &Transcripts) -> Result<Vec<Verdict>> {
    let mut out = Vec::new();
    let scene = Scene::load(r, cfg, now)?;
    let mut after: BTreeMap<String, Duration> = Default::default();
    for run in r.runs(&RunQuery { states: live_states(), ..Default::default() })? {
        if run.kind == RunKind::Session {
            continue;
        }
        out.extend(looping(r, &run.id)?.map(Verdict::Flag));
        let limit = match after.get(run.kind.as_str()) {
            Some(d) => *d,
            None => {
                let d = stall_after(r, cfg, run.kind, now)?;
                after.insert(run.kind.as_str().to_string(), d);
                d
            }
        };
        out.push(judge_running(r, &scene, &run, now, limit, t)?);
    }
    let lost = r.events(&EventQuery {
        kinds: vec![ty::RUN_LOST.into()],
        since: Some(now.minus(LOST_NOTICE_WINDOW)),
        ..Default::default()
    })?;
    let ids: std::collections::BTreeSet<String> = lost.into_iter().filter_map(|e| e.run_id).collect();
    for run in ids.iter().filter_map(|id| r.run(id).transpose()) {
        out.push(judge_lost(r, &run?, now, t)?);
    }
    Ok(out)
}

/// Every run's flags now.
pub fn flags(r: &dyn Reader, cfg: &Config, now: Ts, t: &Transcripts) -> Result<Vec<Flag>> {
    let all = verdicts(r, cfg, now, t)?;
    Ok(all.into_iter().filter_map(|v| if let Verdict::Flag(f) = v { Some(f) } else { None }).collect())
}

/// The runs whose verdict needs their transcript, with its path: read them outside a write transaction.
pub fn transcript_candidates(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Vec<(String, String)>> {
    let all = verdicts(r, cfg, now, &Transcripts::Unread)?;
    Ok(all
        .into_iter()
        .filter_map(|v| if let Verdict::NeedsTranscript(run, path) = v { Some((run, path)) } else { None })
        .collect())
}

/// Reads each candidate's transcript under `roots`. Call it outside any transaction.
pub fn read_transcripts(candidates: &[(String, String)], roots: &[PathBuf]) -> Transcripts {
    let read = candidates.iter().map(|(run, path)| (run.clone(), transcript::last_call(Path::new(path), roots)));
    Transcripts::Read(read.collect())
}

/// Forgets the tool-call times of runs that ended longer ago than a lost notice looks back.
fn forget_ended(tx: &mut dyn Tx, now: Ts) -> Result<()> {
    for (key, _) in tx.meta_prefix(CALLED)? {
        let run = tx.run(key.trim_start_matches(CALLED))?;
        if run.is_none_or(|r| r.ended_at.is_some_and(|e| e < now.minus(LOST_NOTICE_WINDOW))) {
            tx.delete_meta(&key)?;
        }
    }
    Ok(())
}

/// The sweep's part: each new flag recorded once on the run and said, by loom, to the session that started it,
/// whichever session's command ran the sweep.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx, t: &Transcripts) -> Result<Vec<Flag>> {
    forget_ended(tx, ctx.now)?;
    let loom = super::gate::loom_ctx(tx, ctx)?;
    let mut said = Vec::new();
    for f in flags(&*tx, ctx.cfg, ctx.now, t)? {
        let Some(run) = tx.run(&f.run_id)? else { continue };
        let ev = loom
            .event(RUN_FLAGGED)
            .session(run.session_id.as_deref())
            .run(Some(&run.id))
            .work(run.work_id.as_deref())
            .data(json!({"kind": f.kind, "why": f.why}))
            .dedupe(format!("{RUN_FLAGGED}:{}:{}:{}", run.id, f.kind, f.anchor));
        if emit(tx, &loom, ev)?.is_none() {
            continue;
        }
        if let Some(sid) = run.session_id.as_deref() {
            let who = run.agent_id.as_deref().map(|a| format!("subagent {a}")).unwrap_or_else(|| "a run".into());
            let text = format!("loom: {who} ({}) looks {}: {}. Check on it, or stop it.", run.id, f.kind, f.why);
            let post = super::msg::Post { to: Some(sid.to_string()), text, wakes: true, ..Default::default() };
            super::msg::post(tx, &loom, &post)?;
        }
        said.push(f);
    }
    Ok(said)
}
