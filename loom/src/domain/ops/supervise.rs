//! Supervision by progress, not heartbeat. A run can stay alive while it makes no progress, or while it runs
//! the same failing command again and again. `loom serve`'s sweep checks every live run: "looping" when its newest
//! tool calls are the same failing command `LOOP_AT` times in a row, "stalled" when it has signs of life but no
//! progress (a file changed, a commit, a test run, a message) for longer than its kind's 85th-percentile run time.
//! Each is said once (`run.flagged`, deduped by run, kind and the fact it is about), to the run's session.

use serde::Serialize;
use serde_json::json;

use super::{Ctx, emit, live_states};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery, Tx};

pub const RUN_FLAGGED: &str = "run.flagged";
/// The same failing command this many times in a row is a loop.
pub const LOOP_AT: usize = 5;
/// Without enough finished runs of its kind, a run is stalled after this long with no progress.
const STALL_FALLBACK: std::time::Duration = std::time::Duration::from_secs(60 * 60);
const MIN_RUNS: usize = 5;
const PROGRESS: [&str; 5] = [ty::FILE_CHANGED, ty::GIT_COMMIT, ty::GIT_PUSH, ty::TEST_RAN, ty::MSG_SENT];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Flag {
    pub run_id: String,
    /// looping or stalled.
    pub kind: String,
    pub why: String,
    /// The fact it is about (the newest failing call, or the newest progress), for saying it once.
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

/// How long a run of this kind may go without progress: the 85th percentile of its kind's finished runs over the last
/// 30 days, or an hour without enough of them.
pub fn stall_after(r: &dyn Reader, kind: RunKind, now: Ts) -> Result<std::time::Duration> {
    let mut d = r.run_durations(kind, ExecState::Completed, now.minus(std::time::Duration::from_secs(30 * 86_400)))?;
    if d.len() < MIN_RUNS {
        return Ok(STALL_FALLBACK);
    }
    d.sort_unstable();
    let i = ((d.len() as f64 * 0.85).ceil() as usize).saturating_sub(1).min(d.len() - 1);
    Ok(std::time::Duration::from_secs(d[i].max(60)))
}

/// A running run with signs of life but no progress for longer than `after`. One waiting on the owner (an open
/// decision it asked) is waiting by design, not stalled.
pub fn stalled(r: &dyn Reader, run: &Run, now: Ts, after: std::time::Duration) -> Result<Option<Flag>> {
    if run.exec_state != ExecState::Running || run.kind == RunKind::Session {
        return Ok(None);
    }
    let progress = r.events(&EventQuery {
        run_id: Some(run.id.clone()),
        kinds: PROGRESS.iter().map(|k| k.to_string()).collect(),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    let (since, anchor) = match progress.first() {
        Some(e) => (e.ts, e.seq),
        None => (run.started_at, 0),
    };
    if now.secs_since(since) <= after.as_secs() as i64 {
        return Ok(None);
    }
    let waits = !r
        .decisions(&crate::store::DecisionQuery {
            run_id: Some(run.id.clone()),
            states: vec![DecisionState::Open],
            ..Default::default()
        })?
        .is_empty();
    if waits {
        return Ok(None);
    }
    let mins = now.secs_since(since) / 60;
    Ok(Some(Flag {
        run_id: run.id.clone(),
        kind: "stalled".into(),
        why: format!(
            "alive but no file, commit, test or message for {mins} min (its kind's 85th percentile is {} min)",
            after.as_secs() / 60
        ),
        anchor,
    }))
}

/// Every live run's flags now.
pub fn flags(r: &dyn Reader, now: Ts) -> Result<Vec<Flag>> {
    let mut out = Vec::new();
    let mut after: std::collections::BTreeMap<String, std::time::Duration> = Default::default();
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
        out.extend(stalled(r, &run, now, limit)?);
    }
    Ok(out)
}

/// The sweep's part: each new flag recorded once on the run and said to its session.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<Flag>> {
    let mut said = Vec::new();
    for f in flags(&*tx, ctx.now)? {
        let Some(run) = tx.run(&f.run_id)? else { continue };
        let ev = ctx
            .event(RUN_FLAGGED)
            .session(run.session_id.as_deref())
            .run(Some(&run.id))
            .work(run.work_id.as_deref())
            .data(json!({"kind": f.kind, "why": f.why}))
            .dedupe(format!("{RUN_FLAGGED}:{}:{}:{}", run.id, f.kind, f.anchor));
        if emit(tx, ctx, ev)?.is_none() {
            continue;
        }
        if let Some(sid) = run.session_id.as_deref() {
            let who = run.agent_id.as_deref().map(|a| format!("subagent {a}")).unwrap_or_else(|| "a run".into());
            let text = format!("loom: {who} ({}) looks {}: {}. Check on it, or stop it.", run.id, f.kind, f.why);
            super::msg::send(tx, &super::gate::loom_ctx(tx, ctx)?, sid, &text)?;
        }
        said.push(f);
    }
    Ok(said)
}
