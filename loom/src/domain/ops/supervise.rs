//! Supervision by progress, not heartbeat. A run can stay alive while it makes no progress, or while it runs
//! the same failing command again and again. `loom serve`'s sweep checks every live run: "looping" when its newest
//! tool calls are the same failing command `LOOP_AT` times in a row, "stalled" when it makes no tool call for longer
//! than its kind's limit and waits on nothing loom tracks (a lease or its queue, a wait, an owner decision). A run
//! that handed back is never stalled. Each is said once (`run.flagged`, deduped by run, kind and the fact it is
//! about), by loom itself, to the session that started the run.

mod transcript;

use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use super::{Ctx, emit, live_states};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, EventQuery, Reader, RunQuery, Tx};

pub const RUN_FLAGGED: &str = "run.flagged";
/// The same failing command this many times in a row is a loop.
pub const LOOP_AT: usize = 5;
/// Without enough finished runs of its kind, a run is stalled after this long with no activity.
const STALL_FALLBACK: Duration = Duration::from_secs(60 * 60);
/// No kind's limit is shorter than this.
const STALL_FLOOR: Duration = Duration::from_secs(20 * 60);
const MIN_RUNS: usize = 5;
/// What a run's own tool calls and loom commands record on it.
const ACTIVITY: [&str; 12] = [
    ty::TOOL_BASH,
    ty::FILE_CHANGED,
    ty::GIT_COMMIT,
    ty::GIT_PUSH,
    ty::TEST_RAN,
    ty::MSG_SENT,
    ty::JOB_STARTED,
    ty::JOB_ENDED,
    ty::SKILL_INVOKED,
    ty::WORKTREE_ADDED,
    ty::WAIT_ARM,
    ty::LOCK_ACQUIRED,
];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Flag {
    pub run_id: String,
    /// looping or stalled.
    pub kind: String,
    pub why: String,
    /// The fact it is about (the newest failing call, or when the quiet began in ms), for saying it once.
    pub anchor: i64,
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

/// How long a run of this kind may go without activity: twice the 85th percentile of its kind's finished runs over
/// the last 30 days and at least `STALL_FLOOR`, or an hour without enough of them.
pub fn stall_after(r: &dyn Reader, kind: RunKind, now: Ts) -> Result<Duration> {
    let mut d = r.run_durations(kind, ExecState::Completed, now.minus(Duration::from_secs(30 * 86_400)))?;
    if d.len() < MIN_RUNS {
        return Ok(STALL_FALLBACK);
    }
    d.sort_unstable();
    let i = ((d.len() as f64 * 0.85).ceil() as usize).saturating_sub(1).min(d.len() - 1);
    Ok(Duration::from_secs(d[i].saturating_mul(2)).max(STALL_FLOOR))
}

/// A running run with no activity for longer than `after` that waits on nothing loom tracks. Activity is any tool
/// call: its hook events, its heartbeat, a call in flight, its transcript. Waiting is a lease held or queued for, an
/// armed wait, a call that blocks on one, or an open decision it asked. A run that handed back is done.
pub fn stalled(r: &dyn Reader, cfg: &Config, run: &Run, now: Ts, after: Duration) -> Result<Option<Flag>> {
    if run.exec_state != ExecState::Running || run.kind == RunKind::Session {
        return Ok(None);
    }
    let calls = own_calls(r, run)?;
    let mut since = last_activity(r, run, &calls)?;
    if !quiet_past(now, since, after) || calls.iter().any(|c| c.waits) || waits_on_loom(r, cfg, run, now)? {
        return Ok(None);
    }
    // Read last: it is a file read, needed only for a run quiet on every other sign.
    if let Some(last) = run.transcript_path.as_deref().and_then(transcript::last_call) {
        if last.handback {
            return Ok(None);
        }
        since = since.max(last.at);
        if !quiet_past(now, since, after) {
            return Ok(None);
        }
    }
    if already_said(r, run, since)? {
        return Ok(None);
    }
    let mins = now.secs_since(since) / 60;
    Ok(Some(Flag {
        run_id: run.id.clone(),
        kind: "stalled".into(),
        why: format!("no tool call for {mins} min and nothing it waits on (its limit is {} min)", after.as_secs() / 60),
        anchor: since.unix_ms(),
    }))
}

fn quiet_past(now: Ts, since: Ts, after: Duration) -> bool {
    now.secs_since(since) > after.as_secs() as i64
}

/// The run's tool calls in flight: its subagent's, or the main agent's for a run without one.
fn own_calls(r: &dyn Reader, run: &Run) -> Result<Vec<super::call::Call>> {
    let Some(session) = run.session_id.as_deref() else { return Ok(Vec::new()) };
    Ok(super::call::in_flight(r, Some(session))?.into_iter().filter(|c| c.agent == run.agent_id).collect())
}

/// When the run last did anything: it started, beat, recorded a fact, or began a call still in flight.
fn last_activity(r: &dyn Reader, run: &Run, calls: &[super::call::Call]) -> Result<Ts> {
    let newest = r.events(&EventQuery {
        run_id: Some(run.id.clone()),
        kinds: ACTIVITY.iter().map(|k| k.to_string()).collect(),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    let times = [run.started_at, run.last_seen_at].into_iter().chain(newest.first().map(|e| e.ts));
    Ok(times.chain(calls.iter().map(|c| c.at)).max().unwrap_or(run.started_at))
}

/// A lease held or queued for, an armed wait, or an open decision it asked.
fn waits_on_loom(r: &dyn Reader, cfg: &Config, run: &Run, now: Ts) -> Result<bool> {
    if super::lock::run_holds_or_waits(r, cfg, &run.id, now)? {
        return Ok(true);
    }
    let armed = super::wait::unsettled(r, run.session_id.as_deref())?;
    if armed.iter().any(|w| w.run.as_deref() == Some(run.id.as_str()) && w.deadline > now) {
        return Ok(true);
    }
    let q = DecisionQuery { run_id: Some(run.id.clone()), states: vec![DecisionState::Open], ..Default::default() };
    Ok(!r.decisions(&q)?.is_empty())
}

/// Whether this quiet stretch was said already: a stall flag on the run since its last activity.
fn already_said(r: &dyn Reader, run: &Run, since: Ts) -> Result<bool> {
    let flagged = r.events(&EventQuery {
        run_id: Some(run.id.clone()),
        kinds: vec![RUN_FLAGGED.into()],
        since: Some(since),
        ..Default::default()
    })?;
    Ok(flagged.iter().any(|e| e.data.get("kind").and_then(Value::as_str) == Some("stalled")))
}

/// Every live run's flags now.
pub fn flags(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Vec<Flag>> {
    let mut out = Vec::new();
    let mut after: std::collections::BTreeMap<String, Duration> = Default::default();
    for run in r.runs(&RunQuery { states: live_states(), ..Default::default() })? {
        if run.kind == RunKind::Session {
            continue;
        }
        out.extend(looping(r, &run.id)?);
        let limit = match after.get(run.kind.as_str()) {
            Some(d) => *d,
            None => {
                let d = stall_after(r, run.kind, now)?;
                after.insert(run.kind.as_str().to_string(), d);
                d
            }
        };
        out.extend(stalled(r, cfg, &run, now, limit)?);
    }
    Ok(out)
}

/// The sweep's part: each new flag recorded once on the run and said, by loom, to the session that started it,
/// whichever session's command ran the sweep.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<Flag>> {
    let loom = super::gate::loom_ctx(tx, ctx)?;
    let mut said = Vec::new();
    for f in flags(&*tx, ctx.cfg, ctx.now)? {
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
            super::msg::send(tx, &loom, sid, &text)?;
        }
        said.push(f);
    }
    Ok(said)
}
