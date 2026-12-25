use std::fmt::Write as _;

use serde_json::{Value, json};

use crate::domain::event::ty;
use crate::domain::input::{DecisionAsk, RunStart};
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, RunQuery, Tx};

use super::{Ctx, Outcome, capacity, decide, emit, live_states, need_run, need_work, new_id};

/// Checks capacity, dependencies and the retry ceiling when `enforce` is set: a capacity error (exit 4),
/// or a queued run with `queue`, or a refusal (exit 3). Refusals commit what they record.
/// Promotes a queued run of the same work and kind; a known agent id returns its run unchanged.
pub fn start(tx: &mut dyn Tx, ctx: &Ctx, input: &RunStart) -> Result<Outcome<Run>> {
    start_run(tx, ctx, input, None)
}

fn start_run(tx: &mut dyn Tx, ctx: &Ctx, input: &RunStart, resumes: Option<&Run>) -> Result<Outcome<Run>> {
    if let Some(r) = input.agent_id.as_deref().map(|a| tx.run_by_agent(a)).transpose()?.flatten() {
        return Ok(Ok(r));
    }
    let mut work_id = input.work_id.clone();
    let mut parent = input.parent_run_id.clone().or_else(|| ctx.run_id.clone());
    let mut input = input.clone();
    if work_id.is_none()
        && let Some((w, p, kind)) = input.agent_id.as_deref().map(|a| pending_bind(tx, a)).transpose()?.flatten()
    {
        work_id = Some(w);
        parent = p.or(parent);
        if input.kind == RunKind::Other {
            input.kind = kind.unwrap_or(RunKind::Builder);
        }
    }
    let input = &input;
    let work = work_id.as_deref().map(|w| need_work(tx, w)).transpose()?;
    if input.enforce {
        if let Some(w) = &work
            && let Some(refusal) = check_work(tx, ctx, w)?
        {
            refused(tx, ctx, work_id.as_deref(), &refusal)?;
            return Ok(Err(refusal));
        }
        if input.kind == RunKind::Builder {
            let state = work.as_ref().map(|w| w.state);
            if let Some(full) = capacity::refusal(tx, ctx, state, &input.domains)? {
                if input.queue {
                    return queue(tx, ctx, input, work_id.as_deref(), &full).map(Ok);
                }
                refused(tx, ctx, work_id.as_deref(), &full)?;
                return Ok(Err(full));
            }
        }
    }
    let promoted = match input.promote.as_deref() {
        Some(id) => tx.run(id)?.filter(|r| r.exec_state == ExecState::Queued && r.agent_id.is_none()),
        None => None,
    };
    let queued = match &work_id {
        _ if promoted.is_some() => promoted,
        Some(w) => tx
            .runs(&RunQuery {
                work_id: Some(w.clone()),
                kind: Some(input.kind),
                states: vec![ExecState::Queued],
                ..Default::default()
            })?
            .into_iter()
            .next(),
        None => None,
    };
    let mut run = match queued {
        Some(q) => q,
        None => {
            let r = new_run(ctx, input, work_id.clone(), parent.clone(), resumes, ExecState::Running);
            tx.insert_run(&r)?;
            r
        }
    };
    run.session_id = input.session_id.clone().or_else(|| ctx.session_id.clone()).or(run.session_id);
    run.agent_id = input.agent_id.clone().or(run.agent_id);
    run.model = input.model.clone().or(run.model);
    run.cc_version = input.cc_version.clone().or(run.cc_version);
    run.cwd = input.cwd.clone().or(run.cwd);
    run.branch = input.branch.clone().or(run.branch);
    run.transcript_path = input.transcript_path.clone().or(run.transcript_path);
    run.parent_run_id = parent.or(run.parent_run_id);
    tx.update_run(&run)?;
    tx.touch_run(&run.id, ctx.now)?;
    let data = json!({
        "kind": run.kind,
        "parent_run_id": run.parent_run_id,
        "resumes_run_id": run.resumes_run_id,
        "agent_id": run.agent_id,
        "domains": run.domains,
    });
    let ev = ctx.event(ty::RUN_STARTED).session(run.session_id.as_deref()).run(Some(&run.id)).work(work_id.as_deref());
    emit(tx, ctx, ev.data(data))?;
    conflicts(tx, ctx, &run)?;
    if let (Some(s), Some(w)) = (run.session_id.as_deref(), work_id.as_deref()) {
        super::claim::claim(tx, ctx, ClaimKind::Work, w, ClaimHow::Auto, Some(s))?;
    }
    if let (Some(s), Some(b)) = (run.session_id.as_deref(), run.branch.as_deref()) {
        super::claim::claim(tx, ctx, ClaimKind::Branch, b, ClaimHow::Auto, Some(s))?;
    }
    Ok(Ok(need_run(tx, &run.id)?))
}

/// `run.refused`, for the KPIs, whatever refused the start.
fn refused(tx: &mut dyn Tx, ctx: &Ctx, work_id: Option<&str>, why: &Error) -> Result<()> {
    let ev = ctx.event(ty::RUN_REFUSED).work(work_id).outcome("deny");
    emit(tx, ctx, ev.data(json!({"limit": why.details.get("limit")})))?;
    Ok(())
}

fn new_run(
    ctx: &Ctx,
    input: &RunStart,
    work_id: Option<String>,
    parent: Option<String>,
    resumes: Option<&Run>,
    state: ExecState,
) -> Run {
    let actor_id = if input.kind == RunKind::Session { "agent:main".to_string() } else { ctx.actor.id.clone() };
    Run {
        id: new_id(ctx.now),
        work_id,
        parent_run_id: parent,
        resumes_run_id: resumes.map(|r| r.id.clone()),
        session_id: input.session_id.clone().or_else(|| ctx.session_id.clone()),
        agent_id: input.agent_id.clone(),
        actor_id,
        kind: input.kind,
        model: input.model.clone(),
        cc_version: input.cc_version.clone(),
        cwd: input.cwd.clone(),
        branch: input.branch.clone(),
        transcript_path: input.transcript_path.clone(),
        started_at: ctx.now,
        last_seen_at: ctx.now,
        exec_state: state,
        ended_at: None,
        end_reason: None,
        summary: None,
        resumed_by: None,
        tokens_in: 0,
        tokens_out: 0,
        cache_read: 0,
        cache_write: 0,
        tokens_exact: false,
        domains: input.domains.clone(),
    }
}

/// Done, cancelled, blocked, or over the retry ceiling.
fn check_work(tx: &mut dyn Tx, ctx: &Ctx, w: &Work) -> Result<Option<Error>> {
    if matches!(w.state, WorkState::Done | WorkState::Cancelled) {
        return Ok(Some(Error::refused(format!("{} is {}", w.id, w.state)).with_details(json!({"limit": w.state}))));
    }
    let blockers: Vec<String> = w
        .blocked_reasons
        .iter()
        .filter_map(|b| match b {
            BlockReason::Dep { work_id, stage, .. } => Some(format!("{work_id} ({})", stage.words())),
            BlockReason::Note { text } => Some(format!("\"{text}\"")),
            BlockReason::After { work_id, stage } => Some(format!("{work_id} merging ({})", stage.words())),
            BlockReason::Gate { .. } => None,
        })
        .collect();
    if !blockers.is_empty() {
        return Ok(Some(
            Error::refused(format!("{} is blocked by {}", w.id, blockers.join(", ")))
                .with_details(json!({"limit": "blocked", "blocked_reasons": w.blocked_reasons})),
        ));
    }
    let max = ctx.cfg.capacity.retry.max_failures;
    let replan = format!("Replan {}?", w.id);
    let answered = tx
        .decisions(&DecisionQuery {
            work_id: Some(w.id.clone()),
            states: vec![DecisionState::Answered, DecisionState::Done],
            kinds: vec![DecisionKind::Decision],
            ..Default::default()
        })?
        .into_iter()
        .filter(|d| d.what.starts_with(&replan))
        .filter_map(|d| d.answered_at.or(d.closed_at))
        .max();
    let window_start = ctx.now.minus(ctx.cfg.retry_window()?);
    let since = answered.map_or(window_start, |a| a.max(window_start));
    let failures = tx
        .runs(&RunQuery {
            work_id: Some(w.id.clone()),
            states: vec![ExecState::Failed, ExecState::Lost],
            started_after: Some(since),
            ..Default::default()
        })?
        .len() as u32;
    if failures < max {
        return Ok(None);
    }
    let what = format!("Replan {}? {failures} failed or lost runs in {}", w.id, ctx.cfg.retry_window_label());
    let open = tx.decisions(&DecisionQuery {
        work_id: Some(w.id.clone()),
        states: vec![DecisionState::Open],
        kinds: vec![DecisionKind::Decision],
        ..Default::default()
    })?;
    let decision = match open.into_iter().find(|d| d.what.starts_with(&replan)) {
        Some(d) => d,
        None => decide::ask(
            tx,
            ctx,
            &DecisionAsk {
                kind: DecisionKind::Decision,
                what,
                ask: "Split, re-scope or retry the item".to_string(),
                unblocks: format!("new runs on {}", w.id),
                options: vec!["Retry as is".into(), "Re-scope".into(), "Split".into()],
                gate_for: None,
                work_id: Some(w.id.clone()),
            },
        )?,
    };
    Ok(Some(
        Error::refused(format!("{}: {failures} failed or lost runs in the retry window; see {}", w.id, decision.id))
            .with_details(json!({"limit": "retry", "failures": failures, "max": max, "decision_id": decision.id})),
    ))
}

fn queue(tx: &mut dyn Tx, ctx: &Ctx, input: &RunStart, work_id: Option<&str>, full: &Error) -> Result<Run> {
    if let Some(w) = work_id {
        let queued = tx.runs(&RunQuery {
            work_id: Some(w.to_string()),
            kind: Some(input.kind),
            states: vec![ExecState::Queued],
            ..Default::default()
        })?;
        if let Some(q) = queued.into_iter().next() {
            return Ok(q);
        }
    }
    let parent = input.parent_run_id.clone().or_else(|| ctx.run_id.clone());
    let run = new_run(ctx, input, work_id.map(str::to_string), parent, None, ExecState::Queued);
    tx.insert_run(&run)?;
    let ev = ctx.event(ty::RUN_QUEUED).run(Some(&run.id)).work(work_id);
    emit(tx, ctx, ev.data(json!({"limit": full.details.get("limit"), "kind": run.kind})))?;
    need_run(tx, &run.id)
}

/// A domain.conflict per advisory domain another live run already claims.
fn conflicts(tx: &mut dyn Tx, ctx: &Ctx, run: &Run) -> Result<()> {
    for d in &run.domains {
        if ctx.cfg.domain_mode(d) != DomainMode::Advisory {
            continue;
        }
        let others: Vec<String> = tx
            .runs(&RunQuery { domain: Some(d.clone()), states: live_states(), ..Default::default() })?
            .into_iter()
            .filter(|r| r.id != run.id)
            .map(|r| r.id)
            .collect();
        if !others.is_empty() {
            let ev = ctx.event(ty::DOMAIN_CONFLICT).run(Some(&run.id)).work(run.work_id.as_deref()).subject(d.clone());
            emit(tx, ctx, ev.data(json!({"runs": others})))?;
        }
    }
    Ok(())
}

/// The work, parent run and kind a binding left for an agent id whose run had not started.
type PendingBind = (String, Option<String>, Option<RunKind>);

fn pending_bind(r: &dyn Reader, agent_id: &str) -> Result<Option<PendingBind>> {
    let evs = r.events(&EventQuery {
        kinds: vec![ty::RUN_BOUND.to_string()],
        subject: Some(agent_id.to_string()),
        no_run: true,
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    Ok(evs.into_iter().next().and_then(|e| {
        let parent = e.data.get("parent_run_id").and_then(Value::as_str).map(str::to_string);
        let kind = e.data.get("kind").and_then(Value::as_str).and_then(|k| k.parse().ok());
        e.work_id.map(|w| (w, parent, kind))
    }))
}

pub fn stop(tx: &mut dyn Tx, ctx: &Ctx, id: &str, outcome: RunOutcome, summary: Option<&str>) -> Result<Run> {
    let r = need_run(tx, id)?;
    if matches!(r.exec_state, ExecState::Completed | ExecState::Failed | ExecState::Killed) {
        return Ok(r);
    }
    let ev = ctx.event(ty::RUN_ENDED).session(r.session_id.as_deref()).run(Some(id)).work(r.work_id.as_deref());
    emit(tx, ctx, ev.outcome(outcome.as_str()).data(json!({"summary": summary})))?;
    need_run(tx, id)
}

/// Links a run (by run id or Claude agent id) to a work item; a binding for an agent id that has no
/// run yet is applied when its run starts. An `other` run takes `kind` (default builder), so a subagent
/// the hooks recorded before its `Work:` line counts against the builder limit.
pub fn bind(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    run_or_agent: &str,
    work_id: &str,
    parent_run_id: Option<&str>,
    kind: Option<RunKind>,
) -> Result<Option<Run>> {
    need_work(tx, work_id)?;
    if let Some(p) = parent_run_id {
        need_run(tx, p)?;
    }
    let kind = kind.unwrap_or(RunKind::Builder);
    let data = json!({"parent_run_id": parent_run_id, "kind": kind});
    let found = match tx.run(run_or_agent)? {
        Some(r) => Some(r),
        None => tx.run_by_agent(run_or_agent)?,
    };
    let Some(mut run) = found else {
        let ev = ctx.event(ty::RUN_BOUND).run(None).work(Some(work_id)).subject(run_or_agent);
        emit(tx, ctx, ev.data(data))?;
        return Ok(None);
    };
    if let Some(p) = parent_run_id {
        run.parent_run_id = Some(p.to_string());
        tx.update_run(&run)?;
    }
    let ev = ctx.event(ty::RUN_BOUND).session(run.session_id.as_deref()).run(Some(&run.id)).work(Some(work_id));
    let subject = run.agent_id.clone().unwrap_or_else(|| run.id.clone());
    emit(tx, ctx, ev.subject(subject).data(data))?;
    Ok(Some(need_run(tx, &run.id)?))
}

/// Liveness: updates `last_seen_at`, and revives a lost or stalled run. A lock's renewer thread sends it too and can
/// outlive its agent, so a lost run whose recorded process is gone stays lost; only the agent itself brings it back:
/// its start (`resumed`) or its own tool call (`heartbeat_from_agent`).
pub fn heartbeat(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<()> {
    let r = need_run(tx, id)?;
    if r.exec_state == ExecState::Lost && dead_agent_process(tx, &r)?.is_some() {
        return Ok(());
    }
    tx.touch_run(id, ctx.now)?;
    if let Some(s) = &r.session_id {
        super::session::touch(tx, ctx, s)?;
    }
    if matches!(r.exec_state, ExecState::Lost | ExecState::Stalled) {
        let ev = ctx.event(ty::RUN_REVIVED).session(r.session_id.as_deref()).run(Some(id)).work(r.work_id.as_deref());
        emit(tx, ctx, ev)?;
    }
    Ok(())
}

/// `heartbeat` from a tool call the agent itself made. A subagent its parent resumed with SendMessage after
/// it completed works again, and its run says so; a renewer thread outliving the agent never reopens it.
///
/// A session reopened after its runtime exited resumes its subagents under a new process: see `retrack` for `named`
/// and `host`.
pub fn heartbeat_from_agent(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    id: &str,
    agent: Option<&str>,
    named: Option<u32>,
    host: impl FnOnce() -> Option<u32>,
) -> Result<()> {
    let r = need_run(tx, id)?;
    let own = agent.is_some_and(|a| r.agent_id.as_deref() == Some(a));
    if own {
        retrack(tx, &r, named.filter(is_pid), host)?;
    }
    heartbeat(tx, ctx, id)?;
    if own && r.exec_state == ExecState::Completed && r.kind != RunKind::Session {
        let ev = ctx.event(ty::RUN_REOPENED).session(r.session_id.as_deref()).run(Some(id)).work(r.work_id.as_deref());
        emit(tx, ctx, ev)?;
    }
    Ok(())
}

/// SubagentStart for a run loom already has: the agent works again, so its run is tracked under the process it runs in
/// now and revived when it was lost.
pub fn resumed(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    run: &Run,
    named: Option<u32>,
    host: impl FnOnce() -> Option<u32>,
) -> Result<()> {
    let named = named.filter(is_pid);
    if agent_process(tx, run)?.is_some() {
        retrack(tx, run, named, host)?;
    } else if let Some(pid) = named.or_else(host) {
        track_agent_process(tx, run, pid)?;
    }
    heartbeat(tx, ctx, &run.id)
}

/// A parent's SendMessage that hands a subagent a new `Work: <PREFIX>-n` line moves its run to that item.
pub fn rebind_on_message(tx: &mut dyn Tx, ctx: &Ctx, agent: &str, message: &str) -> Result<Option<Run>> {
    let keys = crate::domain::item_key::ItemKeys::load(ctx.cfg, &*tx)?;
    let Some(named) = crate::domain::kind::work_ref(message, &keys) else { return Ok(None) };
    let Some(run) = tx.run_by_agent(agent)? else { return Ok(None) };
    let Some(work) = crate::domain::item_key::resolve(&*tx, &named)? else { return Ok(None) };
    if run.work_id.as_deref() == Some(work.as_str()) {
        return Ok(None);
    }
    bind(tx, ctx, &run.id, &work, run.parent_run_id.as_deref(), Some(run.kind))
}

/// StopFailure: usage limit or API error; the run is stalled. A hook passes `dedupe` for re-fires.
pub fn error(tx: &mut dyn Tx, ctx: &Ctx, id: &str, kind: &str, message: &str, dedupe: Option<&str>) -> Result<Run> {
    let r = need_run(tx, id)?;
    if let Some(key) = dedupe
        && tx.has_dedupe(key)?
    {
        return Ok(r);
    }
    let mut ev = ctx.event(ty::RUN_ERROR).session(r.session_id.as_deref()).run(Some(id)).work(r.work_id.as_deref());
    if let Some(key) = dedupe {
        ev = ev.dedupe(key);
    }
    emit(tx, ctx, ev.outcome("fail").data(json!({"kind": kind, "message": message})))?;
    need_run(tx, id)
}

/// `run.check_started` / `run.check_finished`: the run is validating while it watches a check.
pub fn check(tx: &mut dyn Tx, ctx: &Ctx, id: &str, started: bool, subject: &str) -> Result<Run> {
    let r = need_run(tx, id)?;
    let kind = if started { ty::RUN_CHECK_STARTED } else { ty::RUN_CHECK_FINISHED };
    let ev = ctx.event(kind).session(r.session_id.as_deref()).run(Some(id)).work(r.work_id.as_deref());
    emit(tx, ctx, ev.subject(subject))?;
    need_run(tx, id)
}

fn agent_pid_key(run: &Run) -> String {
    format!("run.agent_pid.{}", run.id)
}

fn agent_start_key(run: &Run) -> String {
    format!("run.agent_start.{}", run.id)
}

fn is_pid(pid: &u32) -> bool {
    (1..=i32::MAX as u32).contains(pid)
}

/// Track the agent process, or the runtime process that hosts the subagent. A pid another live run already holds is
/// never recorded (its session's own process aside, which its helpers share): a stop of this run must not reach that
/// one's process. The run then goes by its heartbeats.
pub fn track_agent_process(tx: &mut dyn Tx, run: &Run, pid: u32) -> Result<()> {
    if run.agent_id.is_none() || !is_pid(&pid) {
        return Err(Error::usage("a tracked subagent needs a valid process id"));
    }
    // Its start too: a stop signals the pid only while the process started then still holds it.
    let started = crate::host::procs::started(pid);
    if held_by_another(tx, run, pid, started)? {
        tx.delete_meta(&agent_start_key(run))?;
        return tx.delete_meta(&agent_pid_key(run));
    }
    tx.set_meta(&agent_pid_key(run), &pid.to_string())?;
    match started {
        Some(at) => tx.set_meta(&agent_start_key(run), &at.unix_ms().to_string()),
        None => tx.delete_meta(&agent_start_key(run)),
    }
}

/// Keeps the recorded process current from the agent's own hook: the one the runtime names for the agent (`named`)
/// always replaces it; the runtime hosting the agent (`host`, looked up only then) replaces it only once it is gone,
/// as that one can outlive the agent. With none found the run goes by its heartbeats alone.
fn retrack(tx: &mut dyn Tx, run: &Run, named: Option<u32>, host: impl FnOnce() -> Option<u32>) -> Result<()> {
    if let Some(pid) = named {
        return if agent_process(tx, run)? == named { Ok(()) } else { track_agent_process(tx, run, pid) };
    }
    if dead_agent_process(tx, run)?.is_none() {
        return Ok(());
    }
    match host() {
        Some(pid) => track_agent_process(tx, run, pid),
        None => {
            tx.delete_meta(&agent_start_key(run))?;
            tx.delete_meta(&agent_pid_key(run))
        }
    }
}

/// The process recorded for a helper run: its own, or the runtime hosting it.
pub fn agent_process(r: &dyn Reader, run: &Run) -> Result<Option<u32>> {
    Ok(r.meta(&agent_pid_key(run))?.and_then(|value| value.parse().ok()))
}

/// Whether another live or queued run records `pid`, started at `started`, as its process, when it isn't one of
/// `run`'s session's own processes. A pid counts as the same process only when its start matches the one on record
/// (when both are known): a pid the system gave to a later process is neither the session's nor the other run's.
fn held_by_another(r: &dyn Reader, run: &Run, pid: u32, started: Option<crate::clock::Ts>) -> Result<bool> {
    let same = |recorded: Option<crate::clock::Ts>| match (recorded, started) {
        (Some(a), Some(b)) => crate::host::procs::same_start(a, b),
        _ => true,
    };
    if let Some(session) = run.session_id.as_deref() {
        let q = EventQuery {
            session_id: Some(session.to_string()),
            kinds: vec![ty::SESSION_PROCESS.into()],
            ..Default::default()
        };
        let own = r.events(&q)?.into_iter().any(|e| {
            e.data["pid"].as_i64() == Some(i64::from(pid))
                && same(e.data["started_at"].as_i64().map(crate::clock::Ts::from_unix_ms))
        });
        if own {
            return Ok(false);
        }
    }
    let mut holding = live_states();
    holding.push(ExecState::Queued);
    for other in r.runs(&RunQuery { states: holding, ..Default::default() })?.iter().filter(|o| o.id != run.id) {
        if agent_process(r, other)? == Some(pid) && same(agent_process_start(r, other)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// When the helper's recorded process started, read when loom recorded it.
pub fn agent_process_start(r: &dyn Reader, run: &Run) -> Result<Option<crate::clock::Ts>> {
    Ok(r.meta(&agent_start_key(run))?.and_then(|value| value.parse().ok()).map(crate::clock::Ts::from_unix_ms))
}

fn dead_agent_process(r: &dyn Reader, run: &Run) -> Result<Option<u32>> {
    Ok(agent_process(r, run)?.filter(|pid| !crate::host::alive(*pid)))
}

/// Marks live runs as lost whose recorded process exited, or with no heartbeat for `runs.lost_after`. Session runs are
/// exempt: an idle session sends no heartbeat. A run with a Bash call in flight (`runs.call_alive`) is exempt
/// from the second. With no transcripts read, a run whose stall or lost notice needs one waits for a sweep that read
/// them (`sweep_seen`).
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<Run>> {
    sweep_seen(tx, ctx, &super::supervise::Transcripts::Unread)
}

/// `sweep`, with the transcripts `supervise::read_transcripts` read before the write began.
pub fn sweep_seen(tx: &mut dyn Tx, ctx: &Ctx, transcripts: &super::supervise::Transcripts) -> Result<Vec<Run>> {
    let after = ctx.cfg.lost_after()?;
    let live = tx.runs(&RunQuery { states: live_states(), ..Default::default() })?;
    let alive_for = ctx.cfg.call_alive()?;
    let calls: Vec<super::call::Call> =
        super::call::in_flight(&*tx, None)?.into_iter().filter(|c| c.at > ctx.now.minus(alive_for)).collect();
    let calling = |r: &Run| {
        calls.iter().any(|c| match &r.agent_id {
            Some(a) => c.agent.as_deref() == Some(a.as_str()),
            None => c.agent.is_none() && r.session_id.as_deref() == Some(c.session.as_str()),
        })
    };
    let mut lost = Vec::new();
    for r in live.into_iter().filter(|r| r.kind != RunKind::Session) {
        let reason = match dead_agent_process(tx, &r)? {
            Some(pid) => format!("agent process {pid} exited"),
            None if r.last_seen_at < ctx.now.minus(after) && !calling(&r) => {
                format!("no heartbeat for {}", ctx.cfg.lost_after_label())
            }
            None => continue,
        };
        let ev = ctx.event(ty::RUN_LOST).session(r.session_id.as_deref()).run(Some(&r.id)).work(r.work_id.as_deref());
        emit(tx, ctx, ev.data(json!({"reason": reason, "last_seen_at": r.last_seen_at})))?;
        lost.push(need_run(tx, &r.id)?);
    }
    super::queue::expire(tx, ctx)?;
    super::hold::sweep(tx, ctx)?;
    super::guest::sweep(tx, ctx)?;
    // Alive but stuck, looping on one failing command, or lost with no tool call: said once to the run's session.
    super::supervise::sweep(tx, ctx, transcripts)?;
    Ok(lost)
}

/// The runs that stopped unfinished and nobody resumed (lost, interrupted, failed, killed; not a session),
/// each with why it shouldn't resume when loom alone can tell: its item finished, or another live run is on it.
pub fn resumable(r: &dyn Reader) -> Result<Vec<(Run, Option<String>)>> {
    let stopped = vec![ExecState::Lost, ExecState::Interrupted, ExecState::Failed, ExecState::Killed];
    let mut taken: std::collections::BTreeSet<String> = r
        .runs(&RunQuery { states: [super::live_states(), vec![ExecState::Queued]].concat(), ..Default::default() })?
        .into_iter()
        .filter_map(|x| x.work_id)
        .collect();
    let mut runs: Vec<Run> = r
        .runs(&RunQuery { states: stopped, ..Default::default() })?
        .into_iter()
        .filter(|run| run.resumed_by.is_none() && run.kind != RunKind::Session)
        .collect();
    // One run per item, the newest; the older ones say so.
    runs.sort_by_key(|r| std::cmp::Reverse(r.started_at));
    let mut out = Vec::new();
    for run in runs {
        let why = match run.work_id.as_deref() {
            // A builder's job ends at the merge: QA and release are not its to resume.
            Some(w) if r.work(w)?.is_some_and(|x| x.stage.is_terminal() || x.stage >= Stage::Merged) => {
                Some(format!("{w} is merged or finished"))
            }
            Some(w) if taken.contains(w) => Some(format!("a newer or live run is already on {w}")),
            _ => None,
        };
        if let Some(w) = &run.work_id {
            taken.insert(w.clone());
        }
        out.push((run, why));
    }
    Ok(out)
}

/// `resume`, with the new run queued for the builder the caller spawns (`resume --all`): the item shows as queued,
/// not as being built by a run with no process, until a builder with `Work: <item>` starts and takes the run.
pub fn resume_queued(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Outcome<ResumeBrief>> {
    resume_as(tx, ctx, id, true)
}

pub fn resume(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Outcome<ResumeBrief>> {
    resume_as(tx, ctx, id, false)
}

fn resume_as(tx: &mut dyn Tx, ctx: &Ctx, id: &str, queued: bool) -> Result<Outcome<ResumeBrief>> {
    let old = need_run(tx, id)?;
    if let Some(by) = &old.resumed_by {
        return Ok(Err(Error::refused(format!("{id} was already resumed by {by}"))));
    }
    if old.exec_state.is_live() || matches!(old.exec_state, ExecState::Completed | ExecState::Queued) {
        return Ok(Err(Error::refused(format!("{id} is {}; only an ended, unfinished run resumes", old.exec_state))));
    }
    let input = RunStart {
        kind: old.kind,
        work_id: old.work_id.clone(),
        domains: old.domains.clone(),
        queue: false,
        enforce: true,
        session_id: ctx.session_id.clone(),
        agent_id: None,
        parent_run_id: None,
        model: None,
        cc_version: None,
        cwd: old.cwd.clone(),
        branch: old.branch.clone(),
        transcript_path: None,
        promote: None,
    };
    let child = if queued {
        let run = new_run(ctx, &input, old.work_id.clone(), None, Some(&old), ExecState::Queued);
        tx.insert_run(&run)?;
        let ev = ctx.event(ty::RUN_QUEUED).run(Some(&run.id)).work(old.work_id.as_deref());
        emit(tx, ctx, ev.data(json!({"limit": "resume", "kind": run.kind})))?;
        need_run(tx, &run.id)?
    } else {
        match start_run(tx, ctx, &input, Some(&old))? {
            Ok(r) => r,
            Err(e) => return Ok(Err(e)),
        }
    };
    let ev = ctx.event(ty::RUN_RESUMED).session(old.session_id.as_deref()).run(Some(id)).work(old.work_id.as_deref());
    emit(tx, ctx, ev.data(json!({"child_run_id": child.id})))?;
    let resumes = need_run(tx, id)?;
    let work = resumes.work_id.as_deref().map(|w| need_work(tx, w)).transpose()?;
    let mut last_events = tx.events(&EventQuery {
        run_id: Some(id.to_string()),
        newest_first: true,
        limit: Some(10),
        ..Default::default()
    })?;
    last_events.reverse();
    let brief = brief(&resumes, work.as_ref(), &last_events);
    Ok(Ok(ResumeBrief { run: child, work: work.map(|w| WorkRef::from(&w)), brief, last_events, resumes }))
}

fn brief(r: &Run, work: Option<&Work>, events: &[Event]) -> String {
    let mut b = String::new();
    match work {
        Some(w) => writeln!(b, "# Resume {}: {}", w.id, w.title),
        None => writeln!(b, "# Resume run {}", r.id),
    }
    .ok();
    let when = r.ended_at.map(|t| format!(" at {t}")).unwrap_or_default();
    let why = r.end_reason.as_deref().map(|w| format!(" ({w})")).unwrap_or_default();
    writeln!(b, "Run {} ({}) was {}{when}{why}.", r.id, r.kind, r.exec_state).ok();
    if let Some(cwd) = &r.cwd {
        let branch = r.branch.as_deref().map(|br| format!(" (branch {br})")).unwrap_or_default();
        writeln!(b, "- Worktree: {cwd}{branch}. Run `git status` there first.").ok();
    }
    if let Some(t) = &r.transcript_path {
        writeln!(b, "- Transcript: {t}").ok();
    }
    if let Some(s) = &r.summary {
        writeln!(b, "- Last summary: {s}").ok();
    }
    if !events.is_empty() {
        writeln!(b, "- Last events:").ok();
        for e in events {
            let subject = e.subject.as_deref().map(|s| format!(" {s}")).unwrap_or_default();
            writeln!(b, "  - {} {}{subject}", e.ts, e.kind).ok();
        }
    }
    b
}

pub fn list(r: &dyn Reader, q: &RunQuery) -> Result<Vec<Run>> {
    r.runs(q)
}

/// A turn's counts add to the run; `exact` counts (the whole transcript) replace them, and turns after no longer add.
pub fn add_tokens(tx: &mut dyn Tx, ctx: &Ctx, id: &str, u: &TokenUsage, exact: bool) -> Result<RunTokens> {
    let r = need_run(tx, id)?;
    let mut data = json!({
        "tokens_in": u.tokens_in,
        "tokens_out": u.tokens_out,
        "cache_read": u.cache_read,
        "cache_write": u.cache_write,
    });
    if let Some(m) = &u.model {
        data["model"] = json!(m);
    }
    if exact {
        data["exact"] = json!(true);
    }
    let ev = ctx.event(ty::RUN_USAGE).session(r.session_id.as_deref()).run(Some(id)).work(r.work_id.as_deref());
    emit(tx, ctx, ev.data(data))?;
    let r = need_run(tx, id)?;
    Ok(RunTokens {
        run_id: r.id,
        tokens_in: r.tokens_in,
        tokens_out: r.tokens_out,
        cache_read: r.cache_read,
        cache_write: r.cache_write,
        model: r.model,
        exact: r.tokens_exact,
    })
}
