//! Applies one event to the projection columns. `emit` calls it live; `rebuild` replays every event.
//! It reads only rows and events that precede the event, so a replay lands on the same columns.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::derive::{self, ExecSignal};
use super::event::ty;
use super::model::*;
use super::stage::{self, Facts, PrFact, Settled, Step};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, RunQuery, Tx, WorkQuery};

pub struct StateChange {
    pub work_id: String,
    pub from: WorkState,
    pub to: WorkState,
}

pub struct StageChange {
    pub work_id: String,
    pub from: Stage,
    pub to: Stage,
}

#[derive(Default)]
pub struct Applied {
    pub changes: Vec<StateChange>,
    pub stages: Vec<StageChange>,
    /// Work items whose blocked reasons or run summary may have moved.
    pub touched: BTreeSet<String>,
    /// A run stopped holding a capacity slot.
    pub freed_slot: bool,
    /// Parents being rolled up, so a cycle in parent links can't recurse.
    pub rolling: BTreeSet<String>,
}

fn data_str<'a>(ev: &'a Event, key: &str) -> Option<&'a str> {
    ev.data.get(key).and_then(Value::as_str)
}

pub fn apply(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<Applied> {
    let mut a = Applied::default();
    if let Some(w) = &ev.work_id {
        a.touched.insert(w.clone());
    }
    match ev.kind.as_str() {
        ty::WORK_CREATED => {
            let state: WorkState = data_str(ev, "state").unwrap_or("todo").parse()?;
            let mut w = work(tx, work_id(ev)?)?;
            if w.state != state {
                a.changes.push(StateChange { work_id: w.id.clone(), from: w.state, to: state });
                w.state = state;
            }
            w.state_since = Some(ev.ts);
            w.stage = Stage::Planned;
            w.stage_since = Some(ev.ts);
            w.stage_cause = Some(cause(ev));
            let parent = w.parent_id.clone();
            tx.update_work(&w)?;
            if let Some(p) = parent.filter(|p| p != &w.id) {
                restage(tx, cfg, &mut a, &p, ev, Step::Fact, Some((&w.id, Stage::Cancelled)))?;
            }
            // Items from before horizons (schema v6) stay where they were: on the board.
            let horizon = data_str(ev, "horizon").map(str::parse).transpose()?.unwrap_or(Horizon::Now);
            set_horizon(tx, work_id(ev)?, horizon, None)?;
        }
        ty::RESIDENT_NAMED => crate::domain::ops::resident::project(tx, ev)?,
        ty::WORK_REKEYED => {
            // The label the item is shown with from now on and its number under its key: the log keeps every label,
            // so a rebuild gives back the table, numbers held by earlier labels included.
            let label = data_str(ev, "label").ok_or_else(|| Error::internal("work.rekeyed without data.label"))?;
            let n = ev
                .data
                .get("n")
                .and_then(Value::as_i64)
                .ok_or_else(|| Error::internal("work.rekeyed without data.n"))?;
            tx.relabel_work(work_id(ev)?, label, n, ev.ts)?;
        }
        ty::WORK_PLANNED => {
            let to: Horizon =
                data_str(ev, "to").ok_or_else(|| Error::internal("work.planned without data.to"))?.parse()?;
            set_horizon(tx, work_id(ev)?, to, ev.data.get("rank").and_then(Value::as_f64))?;
        }
        ty::WORK_MOVED => {
            let to: WorkState =
                data_str(ev, "to").ok_or_else(|| Error::internal("work.moved without data.to"))?.parse()?;
            let imported = ev.source == Source::Import;
            restage(tx, cfg, &mut a, work_id(ev)?, ev, Step::Moved { to, imported }, None)?;
        }
        ty::WORK_CANCELLED => restage(tx, cfg, &mut a, work_id(ev)?, ev, Step::Cancelled, None)?,
        ty::WORK_EDITED => {
            let fields = ev.data.get("fields").and_then(Value::as_array);
            if fields.is_some_and(|f| f.iter().any(|f| f.as_str() == Some("parent_id"))) {
                let w = work(tx, work_id(ev)?)?;
                for p in [data_str(ev, "old_parent").map(str::to_string), w.parent_id].into_iter().flatten() {
                    if let Some(p) = tx.resolve_work_id(&p)? {
                        restage(tx, cfg, &mut a, &p, ev, Step::Check, None)?;
                    }
                }
            }
        }
        ty::GIT_PUSH | ty::GIT_COMMIT | ty::WORKTREE_ADDED => {
            if let Some(w) = ev.work_id.as_deref() {
                restage(tx, cfg, &mut a, w, ev, Step::Activity, None)?;
            }
        }
        ty::INSTALL_RECORDED => restage(tx, cfg, &mut a, work_id(ev)?, ev, Step::Fact, None)?,
        ty::WORK_BLOCKED | ty::WORK_UNBLOCKED => {
            let mut w = work(tx, work_id(ev)?)?;
            w.block_note = (ev.kind == ty::WORK_BLOCKED).then(|| data_str(ev, "reason").unwrap_or("").to_string());
            tx.update_work(&w)?;
        }
        ty::EVIDENCE_ADDED => {
            if matches!(data_str(ev, "kind"), Some("qa_verified" | "qa_deploy")) {
                restage(tx, cfg, &mut a, work_id(ev)?, ev, Step::Fact, None)?;
            }
            if let (Some(n), Some(id), Some("ok")) =
                (ev.data.get("proof_n").and_then(Value::as_u64), &ev.subject, ev.outcome.as_deref())
            {
                tx.set_proof_evidence(work_id(ev)?, n as u32, Some(id))?;
            }
        }
        ty::ISSUE_CLOSED | ty::ISSUE_REOPENED => {
            let w = work(tx, work_id(ev)?)?;
            if ev.source == Source::Sync && w.ext_source == Some(ExtSource::Github) {
                let step = if ev.kind == ty::ISSUE_CLOSED { Step::Fact } else { Step::Reopened };
                restage(tx, cfg, &mut a, &w.id, ev, step, None)?;
            }
        }
        ty::PR_OPENED | ty::PR_MERGED | ty::PR_CLOSED | ty::PR_UNLINKED => {
            if let Some(w) = ev.work_id.as_deref() {
                restage(tx, cfg, &mut a, w, ev, Step::Fact, None)?;
            }
        }
        ty::RELEASE_RECORDED | ty::RELEASE_AMENDED => {
            for id in ev.data.get("work_ids").and_then(Value::as_array).into_iter().flatten() {
                if let Some(mut w) = id.as_str().map(|id| tx.work(id)).transpose()?.flatten() {
                    w.released_in = ev.subject.clone();
                    tx.update_work(&w)?;
                    restage(tx, cfg, &mut a, &w.id, ev, Step::Fact, None)?;
                    a.touched.insert(w.id);
                }
            }
        }
        ty::RELEASE_UNLINKED => {
            let mut w = work(tx, work_id(ev)?)?;
            if w.released_in.is_some() && w.released_in == ev.subject {
                w.released_in = None;
                tx.update_work(&w)?;
            }
            restage(tx, cfg, &mut a, &w.id, ev, Step::Check, None)?;
        }
        ty::WORK_CHECKED => restage(tx, cfg, &mut a, work_id(ev)?, ev, Step::Check, None)?,
        ty::RELEASE_VERIFIED => {
            // Every release this verification checks: itself, those merged into it, and earlier ones it covers.
            let before = checked_releases(&*tx, ev.seq - 1)?;
            let now = checked_releases(&*tx, ev.seq)?;
            let recorded = tx.events(&EventQuery {
                kinds: vec![ty::RELEASE_RECORDED.to_string(), ty::RELEASE_AMENDED.to_string()],
                before_seq: Some(ev.seq),
                ..Default::default()
            })?;
            let mut ids: BTreeSet<String> = BTreeSet::new();
            for r in
                recorded.iter().filter(|r| r.subject.as_ref().is_some_and(|s| now.contains(s) && !before.contains(s)))
            {
                ids.extend(
                    r.data
                        .get("work_ids")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str().map(str::to_string)),
                );
            }
            for id in crate::domain::item_key::resolve_all(&*tx, ids)? {
                restage(tx, cfg, &mut a, &id, ev, Step::Fact, None)?;
                a.touched.insert(id);
            }
        }
        ty::RELEASE_MERGED => {
            let into = data_str(ev, "into").map(str::to_string);
            for id in ev.data.get("work_ids").and_then(Value::as_array).into_iter().flatten() {
                if let Some(mut w) = id.as_str().map(|id| tx.work(id)).transpose()?.flatten()
                    && w.released_in == ev.subject
                {
                    w.released_in = into.clone();
                    tx.update_work(&w)?;
                    a.touched.insert(w.id);
                }
            }
        }

        ty::SESSION_STARTED => {
            if let Some(mut s) = session(tx, ev)? {
                s.ended_at = None;
                s.end_reason = None;
                tx.upsert_session(&s)?;
            }
        }
        ty::SESSION_ENDED => {
            let Some(mut s) = session(tx, ev)? else { return Ok(a) };
            let mut reason = data_str(ev, "reason").unwrap_or("ended").to_string();
            // The process the owner stopped ends again on its own: the owner's stop stays the reason.
            let stopped = crate::domain::ops::resume::STOPPED_BY_OWNER;
            if s.ended_at.is_some() && s.end_reason.as_deref() == Some(stopped) {
                reason = stopped.to_string();
            }
            s.ended_at = Some(ev.ts);
            s.end_reason = Some(reason.clone());
            tx.upsert_session(&s)?;
            let live = ExecState::ALL.iter().copied().filter(|s| s.is_live()).collect();
            for run in tx.runs(&RunQuery { session_id: Some(s.id.clone()), states: live, ..Default::default() })? {
                let sig = if run.kind == RunKind::Session {
                    ExecSignal::Ended(RunOutcome::Completed)
                } else {
                    ExecSignal::SessionEnded
                };
                let why = format!("session ended: {reason}");
                exec(tx, &mut a, &run.id, sig, |r| {
                    r.ended_at = Some(ev.ts);
                    r.end_reason = Some(why);
                })?;
            }
        }
        ty::GUEST_ADDED => {
            let Some(id) = data_str(ev, "session") else { return Ok(a) };
            let existing = tx.session(id)?;
            tx.upsert_session(&Session {
                id: id.to_string(),
                cwd: None,
                started_at: existing.as_ref().map_or(ev.ts, |s| s.started_at),
                last_seen_at: existing.as_ref().map_or(ev.ts, |s| s.last_seen_at.max(ev.ts)),
                ended_at: None,
                end_reason: None,
                is_orchestrator: false,
                name: data_str(ev, "name").map(str::to_string),
                account: None,
                rest_since: None,
                rest_by: None,
            })?;
        }
        ty::GUEST_REVOKED => {
            let Some(mut s) = data_str(ev, "session").map(|id| tx.session(id)).transpose()?.flatten() else {
                return Ok(a);
            };
            s.ended_at = Some(ev.ts);
            s.end_reason = Some(format!("guest {}", data_str(ev, "reason").unwrap_or("revoked")));
            tx.upsert_session(&s)?;
        }
        ty::SESSION_ORCHESTRATOR => {
            if let Some(id) = &ev.session_id {
                tx.set_orchestrator(id)?;
            }
        }

        ty::RUN_STARTED => {
            set_run_work(tx, &mut a, run_id(ev)?, ev.work_id.as_deref())?;
            set_run_kind(tx, run_id(ev)?, ev)?;
            exec(tx, &mut a, run_id(ev)?, ExecSignal::Started, |r| {
                r.ended_at = None;
                r.end_reason = None;
            })?;
            run_work_started(tx, cfg, &mut a, ev)?;
        }
        ty::RUN_QUEUED => {
            set_run_work(tx, &mut a, run_id(ev)?, ev.work_id.as_deref())?;
            set_run_kind(tx, run_id(ev)?, ev)?;
            exec(tx, &mut a, run_id(ev)?, ExecSignal::Queued, |_| {})?;
        }
        ty::RUN_BOUND => {
            if let (Some(rid), Some(wid)) = (&ev.run_id, &ev.work_id) {
                set_run_work(tx, &mut a, rid, Some(wid))?;
                let mut r = run(tx, rid)?;
                if r.kind == RunKind::Other
                    && let Some(kind) = data_str(ev, "kind").and_then(|k| k.parse::<RunKind>().ok())
                {
                    r.kind = kind;
                    tx.update_run(&r)?;
                }
                if r.exec_state.is_live() {
                    run_work_started(tx, cfg, &mut a, ev)?;
                }
            }
        }
        ty::RUN_CHECK_STARTED => exec(tx, &mut a, run_id(ev)?, ExecSignal::CheckStarted, |_| {})?,
        ty::RUN_CHECK_FINISHED => exec(tx, &mut a, run_id(ev)?, ExecSignal::CheckFinished, |_| {})?,
        ty::RUN_ERROR => exec(tx, &mut a, run_id(ev)?, ExecSignal::Error, |r| {
            r.end_reason = data_str(ev, "kind").map(str::to_string);
        })?,
        ty::RUN_ENDED => {
            let outcome: RunOutcome = ev.outcome.as_deref().unwrap_or("completed").parse()?;
            let summary = data_str(ev, "summary").map(str::to_string);
            let transcript = data_str(ev, "transcript_path").map(str::to_string);
            exec(tx, &mut a, run_id(ev)?, ExecSignal::Ended(outcome), |r| {
                r.ended_at = Some(ev.ts);
                r.end_reason = Some(outcome.to_string());
                if summary.is_some() {
                    r.summary = summary;
                }
                if transcript.is_some() {
                    r.transcript_path = transcript;
                }
            })?;
            run_stopped(tx, cfg, &mut a, ev)?;
        }
        ty::RUN_LOST => {
            let why = data_str(ev, "reason").unwrap_or("no heartbeat").to_string();
            exec(tx, &mut a, run_id(ev)?, ExecSignal::Lost, |r| {
                r.ended_at = Some(ev.ts);
                r.end_reason = Some(why);
            })?;
            run_stopped(tx, cfg, &mut a, ev)?;
        }
        ty::RUN_REVIVED => exec(tx, &mut a, run_id(ev)?, ExecSignal::Revived, |r| {
            r.ended_at = None;
            r.end_reason = None;
        })?,
        ty::RUN_REOPENED => exec(tx, &mut a, run_id(ev)?, ExecSignal::Reopened, |r| {
            r.ended_at = None;
            r.end_reason = None;
        })?,
        ty::RUN_RESUMED => {
            let mut r = run(tx, run_id(ev)?)?;
            r.resumed_by = data_str(ev, "child_run_id").map(str::to_string);
            tx.update_run(&r)?;
            if let Some(w) = r.work_id {
                a.touched.insert(w);
            }
        }
        ty::RUN_USAGE => {
            let mut r = run(tx, run_id(ev)?)?;
            let n = |k: &str| ev.data.get(k).and_then(Value::as_i64).unwrap_or(0);
            let exact = ev.data.get("exact").and_then(Value::as_bool) == Some(true);
            if exact {
                (r.tokens_in, r.tokens_out, r.cache_read, r.cache_write) =
                    (n("tokens_in"), n("tokens_out"), n("cache_read"), n("cache_write"));
                r.tokens_exact = true;
            } else if !r.tokens_exact {
                r.tokens_in += n("tokens_in");
                r.tokens_out += n("tokens_out");
                r.cache_read += n("cache_read");
                r.cache_write += n("cache_write");
            }
            if (exact || !r.tokens_exact)
                && let Some(m) = data_str(ev, "model")
            {
                r.model = Some(m.to_string());
            }
            tx.update_run(&r)?;
        }

        ty::DECISION_ASKED => {
            let mut d = decision(tx, ev)?;
            let stage = replayed_stage(&ev.actor_id, d.gate_for);
            if d.stage != stage {
                d.stage = stage;
                tx.update_decision(&d)?;
            }
            if let Some(rid) = &d.run_id {
                exec(tx, &mut a, rid, ExecSignal::AskedOwner, |_| {})?;
            }
        }
        ty::DECISION_REVIEWED => {
            let mut d = decision(tx, ev)?;
            d.reviewed_head = data_str(ev, "head").map(str::to_string);
            tx.update_decision(&d)?;
        }
        ty::DECISION_REWORDED => {
            let mut d = decision(tx, ev)?;
            for (field, key) in [(&mut d.what, "what"), (&mut d.ask, "ask"), (&mut d.unblocks, "unblocks")] {
                if let Some(v) = data_str(ev, key) {
                    *field = v.to_string();
                }
            }
            tx.update_decision(&d)?;
        }
        ty::DECISION_STAGED => {
            let mut d = decision(tx, ev)?;
            d.stage = data_str(ev, "to").map(str::to_string);
            tx.update_decision(&d)?;
        }
        ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED | ty::DECISION_DONE | ty::DECISION_DROPPED => {
            let mut d = decision(tx, ev)?;
            match ev.kind.as_str() {
                ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED => {
                    d.state = DecisionState::Answered;
                    d.answer = data_str(ev, "answer").map(str::to_string);
                    d.answered_by = Some(ev.actor_id.clone());
                    d.answered_grant =
                        data_str(ev, "grant").filter(|_| ev.actor_id.starts_with("agent:")).map(str::to_string);
                    d.answered_at = Some(ev.ts);
                    d.closed_at = None;
                    d.answer_from = Some(answer_from(tx, ev)?);
                }
                ty::DECISION_DONE => {
                    d.state = DecisionState::Done;
                    d.closed_at = Some(ev.ts);
                }
                _ => {
                    d.state = DecisionState::Dropped;
                    d.closed_at = Some(ev.ts);
                }
            }
            tx.update_decision(&d)?;
            if let Some(w) = &d.work_id {
                a.touched.insert(w.clone());
            }
            if let Some(rid) = &d.run_id {
                let still_open = tx
                    .decisions(&DecisionQuery {
                        run_id: Some(rid.clone()),
                        states: vec![DecisionState::Open],
                        ..Default::default()
                    })?
                    .iter()
                    .any(|o| o.opened_at <= ev.ts);
                if !still_open {
                    exec(tx, &mut a, rid, ExecSignal::OwnerAnswered, |_| {})?;
                }
            }
        }
        _ => {}
    }
    super::feed::project(tx, cfg, ev)?;
    Ok(a)
}

/// An answer's provenance: what its event says (v13), else what its envelope shows (who, which surface, which session).
pub fn answer_from(tx: &dyn Tx, ev: &Event) -> Result<AnswerFrom> {
    if let Some(from) = ev.data.get("from").and_then(|f| serde_json::from_value::<AnswerFrom>(f.clone()).ok()) {
        return Ok(from);
    }
    let via = match ev.source {
        Source::Ui => AnswerVia::Board,
        Source::Import => AnswerVia::Import,
        _ if ev.actor_id == super::ops::council::ACTOR => AnswerVia::Council,
        _ if ev.actor_id == super::ops::rule::ACTOR => AnswerVia::Rule,
        _ if ev.actor_id.starts_with("agent:") || ev.actor_id.starts_with("service:") => AnswerVia::Session,
        _ => AnswerVia::Terminal,
    };
    let handle = match ev.session_id.as_deref() {
        Some(s) => tx.session(s)?.and_then(|s| s.name),
        None => None,
    };
    Ok(AnswerFrom {
        via,
        actor: ev.actor_id.clone(),
        session_id: ev.session_id.clone(),
        handle,
        relayed: false,
        context: None,
        head: None,
        replaced: None,
        reason: None,
    })
}

/// The stage an old merge gate's history replays to: one the sync opened, before merges stopped asking, started out
/// waiting on review. No decision is asked that way any more.
fn replayed_stage(asked_by: &str, gate_for: Option<GateFor>) -> Option<String> {
    (gate_for == Some(GateFor::Merge) && asked_by == crate::gh::sync::ACTOR).then(|| "awaiting_review".to_string())
}

fn work_id(ev: &Event) -> Result<&str> {
    ev.work_id.as_deref().ok_or_else(|| Error::internal(format!("{} without a work id", ev.kind)))
}

fn run_id(ev: &Event) -> Result<&str> {
    ev.run_id.as_deref().ok_or_else(|| Error::internal(format!("{} without a run id", ev.kind)))
}

fn work(tx: &dyn Tx, id: &str) -> Result<Work> {
    tx.work(id)?.ok_or_else(|| Error::internal(format!("event for missing work {id}")))
}

fn run(tx: &dyn Tx, id: &str) -> Result<Run> {
    tx.run(id)?.ok_or_else(|| Error::internal(format!("event for missing run {id}")))
}

fn session(tx: &dyn Tx, ev: &Event) -> Result<Option<Session>> {
    ev.session_id.as_deref().map(|id| tx.session(id)).transpose().map(Option::flatten)
}

fn decision(tx: &dyn Tx, ev: &Event) -> Result<Decision> {
    let id = ev.decision_id.as_deref().ok_or_else(|| Error::internal(format!("{} without a decision", ev.kind)))?;
    tx.decision(id)?.ok_or_else(|| Error::internal(format!("event for missing decision {id}")))
}

/// Work in progress or further along stays on now whatever was planned.
fn set_horizon(tx: &mut dyn Tx, id: &str, horizon: Horizon, rank: Option<f64>) -> Result<()> {
    let mut w = work(tx, id)?;
    let horizon = if derive::always_now(w.state) { Horizon::Now } else { horizon };
    if w.horizon != horizon || w.plan_rank != rank {
        w.horizon = horizon;
        w.plan_rank = rank;
        tx.update_work(&w)?;
    }
    Ok(())
}

/// `run.work_id` follows run.started, run.queued and run.bound, so a replay binds as the live run did.
fn set_run_work(tx: &mut dyn Tx, a: &mut Applied, id: &str, work: Option<&str>) -> Result<()> {
    let mut r = run(tx, id)?;
    if r.work_id.as_deref() == work {
        return Ok(());
    }
    if let Some(old) = std::mem::replace(&mut r.work_id, work.map(str::to_string)) {
        a.touched.insert(old);
    }
    tx.update_run(&r)
}

/// The kind the run started or queued as; a bind may change `other` later.
fn set_run_kind(tx: &mut dyn Tx, id: &str, ev: &Event) -> Result<()> {
    let Some(kind) = data_str(ev, "kind").and_then(|k| k.parse::<RunKind>().ok()) else { return Ok(()) };
    let mut r = run(tx, id)?;
    if r.kind != kind {
        r.kind = kind;
        tx.update_run(&r)?;
    }
    Ok(())
}

/// A run on an item is building it; a session's own run counts once something binds it to the item.
fn run_work_started(tx: &mut dyn Tx, cfg: &Config, a: &mut Applied, ev: &Event) -> Result<()> {
    let r = run(tx, run_id(ev)?)?;
    if let Some(wid) = &r.work_id {
        a.touched.insert(wid.clone());
        if r.kind != RunKind::Session || ev.kind == ty::RUN_BOUND {
            restage(tx, cfg, a, wid, ev, Step::Activity, None)?;
        }
    }
    Ok(())
}

/// A run on an item stopped: the item leaves building when nothing else is on it and the run built nothing.
fn run_stopped(tx: &mut dyn Tx, cfg: &Config, a: &mut Applied, ev: &Event) -> Result<()> {
    if let Some(wid) = ev.work_id.as_deref()
        && tx.work(wid)?.is_some()
    {
        restage(tx, cfg, a, wid, ev, Step::Fact, None)?;
    }
    Ok(())
}

fn exec(tx: &mut dyn Tx, a: &mut Applied, id: &str, sig: ExecSignal, edit: impl FnOnce(&mut Run)) -> Result<()> {
    let mut r = run(tx, id)?;
    let Some(next) = derive::exec_state(r.exec_state, sig) else { return Ok(()) };
    if r.kind == RunKind::Builder && r.exec_state.is_live() && !next.is_live() {
        a.freed_slot = true;
    }
    r.exec_state = next;
    edit(&mut r);
    tx.update_run(&r)?;
    if let Some(w) = &r.work_id {
        a.touched.insert(w.clone());
    }
    Ok(())
}

/// Recomputes the columns that depend on other rows: blocked reasons and the run summary.
pub fn refresh_work(tx: &mut dyn Tx, id: &str) -> Result<()> {
    let Some(mut w) = tx.work(id)? else { return Ok(()) };
    let mut deps = Vec::new();
    for d in tx.deps(id)? {
        if let Some(dw) = tx.work(&d)? {
            deps.push(WorkRef::from(&dw));
        }
    }
    let gates = tx.decisions(&DecisionQuery {
        work_id: Some(id.to_string()),
        states: vec![DecisionState::Open],
        gates_only: true,
        ..Default::default()
    })?;
    let after = crate::domain::ops::work::ordered_after(&*tx, id)?;
    let reasons = derive::blocked_reasons(&deps, after.as_deref(), &gates, w.block_note.as_deref());
    let runs = tx.runs(&RunQuery { work_id: Some(id.to_string()), ..Default::default() })?;
    let summary = derive::exec_summary(runs.iter().filter(|r| r.kind != RunKind::Session));
    if reasons != w.blocked_reasons || summary != w.exec_summary || w.blocked == reasons.is_empty() {
        w.blocked = !reasons.is_empty();
        w.blocked_reasons = reasons;
        w.exec_summary = summary;
        tx.update_work(&w)?;
    }
    Ok(())
}

/// The events an item's stage is derived from (release events name their items in data, so they are read apart).
const FACT_KINDS: [&str; 18] = [
    ty::RUN_STARTED,
    ty::RUN_BOUND,
    ty::RUN_ENDED,
    ty::RUN_LOST,
    ty::RUN_REVIVED,
    ty::RUN_REOPENED,
    ty::GIT_PUSH,
    ty::GIT_COMMIT,
    ty::WORKTREE_ADDED,
    ty::PR_OPENED,
    ty::PR_MERGED,
    ty::PR_CLOSED,
    ty::PR_UNLINKED,
    ty::EVIDENCE_ADDED,
    ty::INSTALL_RECORDED,
    ty::WORK_MOVED,
    ty::ISSUE_CLOSED,
    ty::ISSUE_REOPENED,
];

/// A run is on the item now: started (a session's own run once bound to it) and not ended or lost since. An ended
/// run that left no commit, push or worktree built nothing, so it does not keep the item in progress.
fn live_run(evs: &[&Event]) -> bool {
    let mut live: BTreeMap<&str, bool> = BTreeMap::new();
    for e in evs {
        let Some(run) = e.run_id.as_deref() else { continue };
        match e.kind.as_str() {
            ty::RUN_STARTED if data_str(e, "kind") != Some("session") => {
                live.insert(run, true);
            }
            ty::RUN_BOUND | ty::RUN_REVIVED | ty::RUN_REOPENED => {
                live.insert(run, true);
            }
            ty::RUN_ENDED | ty::RUN_LOST => {
                live.insert(run, false);
            }
            _ => {}
        }
    }
    live.values().any(|l| *l)
}

fn cause(ev: &Event) -> StageCause {
    StageCause {
        seq: ev.seq,
        kind: ev.kind.clone(),
        actor: ev.actor_id.clone(),
        source: ev.source,
        session: ev.session_id.clone(),
        reason: data_str(ev, "reason").map(str::to_string),
        accepted: ev.data.get("accepted").and_then(Value::as_bool) == Some(true),
        ..Default::default()
    }
}

/// An item's facts read once; `facts(upto)` evaluates them as of a seq.
struct Gathered {
    work: Work,
    events: Vec<Event>,
    /// The release records and amendments that name the item.
    releases: Vec<Event>,
    /// Every release record and amendment: the PRs each release's git range carries.
    release_events: Vec<Event>,
    /// The seq the facts were gathered up to.
    upto: i64,
    /// Releases that passed their prod checks, by id: as of `upto`, and as of the event before it.
    verified: BTreeSet<String>,
    verified_before: BTreeSet<String>,
    prs: Vec<Pr>,
    evidence: Vec<Evidence>,
    children: Vec<Work>,
}

/// The releases, as of `upto`, whose prod checks passed: those `release verify` recorded, those merged into one
/// (and those every service of which a later checked release of the same tag family covers.
pub fn checked_releases(r: &dyn Reader, upto: i64) -> Result<BTreeSet<String>> {
    let before =
        |kind: &str| EventQuery { kinds: vec![kind.to_string()], before_seq: Some(upto + 1), ..Default::default() };
    let mut verified: BTreeSet<String> =
        r.events(&before(ty::RELEASE_VERIFIED))?.into_iter().filter_map(|e| e.subject).collect();
    let merges: Vec<(String, String)> = r
        .events(&before(ty::RELEASE_MERGED))?
        .into_iter()
        .filter_map(|e| Some((e.subject.clone()?, data_str(&e, "into")?.to_string())))
        .collect();
    loop {
        let more: Vec<String> = merges
            .iter()
            .filter(|(from, into)| verified.contains(into) && !verified.contains(from))
            .map(|(from, _)| from.clone())
            .collect();
        if more.is_empty() {
            break;
        }
        verified.extend(more);
    }
    let tags: Vec<(String, BTreeMap<String, String>)> = r
        .events(&before(ty::RELEASE_RECORDED))?
        .into_iter()
        .filter_map(|e| Some((e.subject?, serde_json::from_value(e.data.get("tags")?.clone()).ok()?)))
        .collect();
    Ok(crate::gh::release::prod_checked(&tags, &verified))
}

/// The release records and amendments among `release_events` that name item `id` as of `upto`. A release
/// the item was unlinked from after it claimed it no longer counts for it.
fn naming(r: &dyn Reader, id: &str, upto: i64, release_events: &[Event]) -> Result<Vec<Event>> {
    let unlinked: Vec<(String, i64)> = r
        .events(&EventQuery {
            kinds: vec![ty::RELEASE_UNLINKED.to_string()],
            work_id: Some(id.to_string()),
            before_seq: Some(upto + 1),
            ..Default::default()
        })?
        .into_iter()
        .filter_map(|e| e.subject.clone().map(|s| (s, e.seq)))
        .collect();
    Ok(release_events
        .iter()
        .filter(|e| e.data.get("work_ids").and_then(Value::as_array).is_some_and(|ids| ids.iter().any(|w| w == id)))
        .filter(|e| !unlinked.iter().any(|(rel, seq)| Some(rel.as_str()) == e.subject.as_deref() && *seq > e.seq))
        .cloned()
        .collect())
}

/// The release records and amendments that name item `id` now, as the stage reads them.
pub fn releases_naming(r: &dyn Reader, id: &str) -> Result<Vec<Event>> {
    let all = r.events(&EventQuery {
        kinds: vec![ty::RELEASE_RECORDED.to_string(), ty::RELEASE_AMENDED.to_string()],
        ..Default::default()
    })?;
    naming(r, id, i64::MAX - 1, &all)
}

fn gather(tx: &dyn Reader, id: &str, upto: i64, upto_ts: crate::clock::Ts) -> Result<Gathered> {
    let work = tx.work(id)?.ok_or_else(|| Error::internal(format!("event for missing work {id}")))?;
    let events = tx.events(&EventQuery {
        kinds: FACT_KINDS.iter().map(|k| k.to_string()).collect(),
        work_id: Some(id.to_string()),
        before_seq: Some(upto + 1),
        ..Default::default()
    })?;
    let release_events = tx.events(&EventQuery {
        kinds: vec![ty::RELEASE_RECORDED.to_string(), ty::RELEASE_AMENDED.to_string()],
        before_seq: Some(upto + 1),
        ..Default::default()
    })?;
    let releases = naming(tx, id, upto, &release_events)?;
    let verified = checked_releases(tx, upto)?;
    // Only a release event at `upto` itself can change which releases are checked.
    let at_upto = EventQuery {
        kinds: [ty::RELEASE_RECORDED, ty::RELEASE_AMENDED, ty::RELEASE_VERIFIED, ty::RELEASE_MERGED]
            .map(str::to_string)
            .to_vec(),
        after_seq: Some(upto - 1),
        before_seq: Some(upto + 1),
        ..Default::default()
    };
    let verified_before =
        if tx.events(&at_upto)?.is_empty() { verified.clone() } else { checked_releases(tx, upto - 1)? };
    let mut prs = Vec::new();
    for url in events.iter().filter(|e| e.kind.starts_with("pr.")).filter_map(|e| e.subject.as_deref()) {
        if !prs.iter().any(|p: &Pr| p.url == url)
            && let Some(p) = tx.pr(url)?
        {
            prs.push(p);
        }
    }
    let children = tx
        .works(&WorkQuery { parent_id: Some(id.to_string()), ..Default::default() })?
        .into_iter()
        // A replay sees every row: children created after this event don't count yet.
        .filter(|c| c.id != id && c.created_at <= upto_ts)
        .collect();
    Ok(Gathered {
        evidence: tx.evidence(id)?,
        work,
        events,
        releases,
        release_events,
        upto,
        verified,
        verified_before,
        prs,
        children,
    })
}

const OPEN_STATES: [&str; 4] = ["backlog", "todo", "in_progress", "in_review"];

impl Gathered {
    /// The facts as of `upto`; `child` replaces one child's stage (its stage before the change being applied).
    fn facts(&self, cfg: &Config, upto: i64, child: Option<(&str, Stage)>) -> Facts {
        let evs: Vec<&Event> = self.events.iter().filter(|e| e.seq <= upto).collect();
        // The owner's latest move back to an open state: terminal evidence before it no longer counts.
        let cutoff = evs
            .iter()
            .filter(|e| e.kind == ty::WORK_MOVED && e.source != Source::Import)
            .filter(|e| data_str(e, "to").is_some_and(|t| OPEN_STATES.contains(&t)))
            .map(|e| e.seq)
            .max()
            .unwrap_or(0);
        let counts = |e: &Event| e.seq > cutoff;
        let mut f = Facts {
            activity: evs.iter().any(|e| matches!(e.kind.as_str(), ty::GIT_PUSH | ty::GIT_COMMIT | ty::WORKTREE_ADDED))
                || live_run(&evs),
            live_run: live_run(&evs),
            released: self.releases.iter().filter(|e| e.seq <= upto && counts(e)).map(|e| e.seq).max(),
            ..Default::default()
        };
        let newest = self.releases.iter().filter(|e| e.seq <= upto && counts(e)).max_by_key(|e| e.seq);
        let verified = if upto < self.upto { &self.verified_before } else { &self.verified };
        f.release_checked = newest.and_then(|e| e.subject.as_deref()).is_some_and(|id| verified.contains(id));
        let deployed_ids: BTreeSet<&str> = evs
            .iter()
            .filter(|e| e.kind == ty::EVIDENCE_ADDED && data_str(e, "kind") == Some("qa_deploy"))
            .filter_map(|e| e.subject.as_deref())
            .collect();
        let deploys: Vec<Evidence> =
            self.evidence.iter().filter(|x| deployed_ids.contains(x.id.as_str())).cloned().collect();
        let installed: BTreeSet<&str> = evs
            .iter()
            .filter(|e| e.kind == ty::INSTALL_RECORDED && counts(e))
            .flat_map(|e| e.data.get("prs").and_then(Value::as_array).into_iter().flatten())
            .filter_map(Value::as_str)
            .collect();
        let mut issue_closed = false;
        for e in &evs {
            match e.kind.as_str() {
                // Its facts so far leave the item; a later `work link` brings new ones.
                ty::PR_UNLINKED => f.prs.retain(|p| Some(p.url.as_str()) != e.subject.as_deref()),
                ty::PR_OPENED | ty::PR_MERGED | ty::PR_CLOSED => {
                    let Some(url) = e.subject.as_deref() else { continue };
                    // A promotion (release into patch-release) carries merges already counted: no fact of its own.
                    if self.prs.iter().any(|p| p.url == url && crate::kpi::insights::is_promotion(p)) {
                        continue;
                    }
                    let i = match f.prs.iter().position(|p| p.url == url) {
                        Some(i) => i,
                        None => {
                            let row = self.prs.iter().find(|p| p.url == url);
                            f.prs.push(PrFact {
                                url: url.to_string(),
                                state: PrState::Open,
                                merged_seq: None,
                                needs_qa: row.is_none_or(|p| crate::domain::ops::evidence::needs_qa_deploy(cfg, p)),
                                deployed: false,
                                installed: installed.contains(url)
                                    || row.is_some_and(|p| {
                                        cfg.deploy.merge_ships(cfg.gh.resolve(&p.repo).map(|(k, _)| k).as_deref())
                                    }),
                                released: false,
                                prod_checked: false,
                                revert: row.and_then(|p| p.title.as_deref()).is_some_and(|t| revert_of(t).is_some()),
                                reverted: false,
                            });
                            f.prs.len() - 1
                        }
                    };
                    let p = &mut f.prs[i];
                    match e.kind.as_str() {
                        ty::PR_MERGED => {
                            p.state = PrState::Merged;
                            p.merged_seq = Some(e.seq);
                            let sha = data_str(e, "merge_sha")
                                .map(str::to_string)
                                .or_else(|| self.prs.iter().find(|r| r.url == url).and_then(|r| r.merge_sha.clone()));
                            p.deployed =
                                sha.is_some_and(|sha| crate::domain::ops::evidence::has_qa_deploy(&deploys, &sha));
                        }
                        ty::PR_CLOSED if p.state != PrState::Merged => p.state = PrState::Closed,
                        _ => {}
                    }
                }
                ty::EVIDENCE_ADDED if data_str(e, "kind") == Some("qa_verified") && counts(e) => {
                    f.qa.push((e.seq, e.outcome.as_deref() == Some("ok")));
                }
                ty::ISSUE_CLOSED if e.source == Source::Sync => issue_closed = counts(e),
                ty::ISSUE_REOPENED if e.source == Source::Sync => issue_closed = false,
                _ => {}
            }
        }
        f.issue_done = issue_closed && self.work.ext_source == Some(ExtSource::Github);
        // A merged revert undoes the PR it names: by its quoted title, or GitHub's `revert-<n>-` branch.
        let rows = &self.prs;
        let reverts: Vec<Revert> =
            f.prs
                .iter()
                .filter(|p| p.revert && p.state == PrState::Merged)
                .filter_map(|p| rows.iter().find(|r| r.url == p.url))
                .map(|r| {
                    let title = r.title.as_deref().and_then(revert_of).map(str::to_string);
                    let num = r.branch.as_deref().and_then(|b| b.strip_prefix("revert-")).and_then(|b| {
                        b.split('-').next().and_then(|n| n.parse::<i64>().ok()).map(|n| (r.repo.clone(), n))
                    });
                    (title, num)
                })
                .collect();
        for p in f.prs.iter_mut().filter(|p| !p.revert) {
            let Some(row) = rows.iter().find(|r| r.url == p.url) else { continue };
            p.reverted = reverts.iter().any(|(title, num)| {
                title.as_deref().is_some_and(|t| row.title.as_deref() == Some(t))
                    || num.as_ref().is_some_and(|(repo, n)| *repo == row.repo && *n == row.number)
            });
        }
        self.mark_released(&mut f, upto, &counts, verified);
        for c in &self.children {
            let stage = match child {
                Some((id, before)) if id == c.id => before,
                _ => c.stage,
            };
            f.children.push(stage);
            f.child_unverified |= stage == Stage::InProd && c.state != WorkState::Done;
        }
        f
    }
}

impl Gathered {
    /// A merged PR is released when a release naming the item carries it: listed in that release's git range, or,
    /// for a release recorded before ranges listed PRs, merged (on GitHub, or as loom saw it) before the release. Only
    /// a release whose own record lists PRs is decided by its list; a later amendment's list adds to the fallback.
    fn mark_released(&self, f: &mut Facts, upto: i64, counts: &dyn Fn(&Event) -> bool, verified: &BTreeSet<String>) {
        let naming: Vec<&Event> = self.releases.iter().filter(|e| e.seq <= upto && counts(e)).collect();
        if naming.is_empty() {
            return;
        }
        let mut listed: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        let mut decided: BTreeSet<&str> = BTreeSet::new();
        for e in self.release_events.iter().filter(|e| e.seq <= upto) {
            if let (Some(id), Some(prs)) = (e.subject.as_deref(), e.data.get("prs").and_then(Value::as_array)) {
                listed.entry(id).or_default().extend(prs.iter().filter_map(Value::as_str));
                if e.kind == ty::RELEASE_RECORDED {
                    decided.insert(id);
                }
            }
        }
        for p in f.prs.iter_mut().filter(|p| p.state == PrState::Merged) {
            let merged_at = self.prs.iter().find(|r| r.url == p.url).and_then(|r| r.merged_at);
            let ids = naming.iter().filter_map(|e| e.subject.as_deref().map(|id| (id, e)));
            let (mut released, mut checked) = (false, false);
            for (id, e) in ids {
                let in_list = listed.get(id).is_some_and(|urls| urls.contains(p.url.as_str()));
                let before = p.merged_seq.is_some_and(|m| m < e.seq) || merged_at.is_some_and(|m| m < e.ts);
                released |= in_list || (!decided.contains(id) && before);
                // Past QA only by a checked release whose own range lists the PR; a release with no list
                // may say what shipped, but never exempts a merge from its QA deploy.
                checked |= in_list && verified.contains(id);
            }
            p.released = released;
            p.prod_checked = checked;
        }
    }
}

/// What a merged revert names: the title it quotes, and the repo and number of GitHub's `revert-<n>-` branch.
type Revert = (Option<String>, Option<(String, i64)>);

/// The title a `Revert "…"` PR reverts.
pub fn revert_of(title: &str) -> Option<&str> {
    title.strip_prefix("Revert \"").map(|t| t.strip_suffix('"').unwrap_or(t))
}

/// The merged PRs of an item that a release whose prod checks passed lists in its range: past QA, so none of
/// them waits on a QA deploy.
pub fn past_qa(r: &dyn Reader, cfg: &Config, work: &Work) -> Result<BTreeSet<String>> {
    // Its children's stages don't matter here, so none are read in.
    let g = gather(r, &work.id, i64::MAX - 1, work.created_at)?;
    let f = g.facts(cfg, i64::MAX - 1, None);
    Ok(f.prs.into_iter().filter(|p| p.prod_checked).map(|p| p.url).collect())
}

/// The stage an item's own work gives, its children left out: an epic's own PRs as one of its parts.
pub fn own_stage(r: &dyn Reader, cfg: &Config, id: &str, now: crate::clock::Ts) -> Result<Stage> {
    let g = gather(r, id, i64::MAX - 1, now)?;
    let mut f = g.facts(cfg, i64::MAX - 1, None);
    f.children.clear();
    Ok(stage::settle(&f).stage)
}

/// The stage and state an item's facts give now, and whether they differ from what is stored. An owner's
/// move that overrides the facts holds; a cancelled item stays.
pub fn verdict(tx: &dyn Tx, cfg: &Config, id: &str, now: crate::clock::Ts) -> Result<Option<(Stage, WorkState)>> {
    let g = gather(tx, id, i64::MAX - 1, now)?;
    let w = &g.work;
    if w.stage == Stage::Cancelled || w.stage_cause.as_ref().is_some_and(|c| c.kind == ty::WORK_MOVED && c.overrides) {
        return Ok(None);
    }
    let after = stage::settle(&g.facts(cfg, i64::MAX - 1, None));
    let state = stage::state_of(after.stage, after.unverified && !after.checked, w.state);
    Ok((after.stage != w.stage || state != w.state).then_some((after.stage, state)))
}

/// Folds one event into an item's stage (and the state it reads as), then rolls the change up to its parents.
fn restage(
    tx: &mut dyn Tx,
    cfg: &Config,
    a: &mut Applied,
    id: &str,
    ev: &Event,
    step: Step,
    child: Option<(&str, Stage)>,
) -> Result<()> {
    let g = gather(tx, id, ev.seq, ev.ts)?;
    let before: Settled = stage::settle(&g.facts(cfg, ev.seq - 1, child));
    let after: Settled = stage::settle(&g.facts(cfg, ev.seq, None));
    if step == Step::Check && g.work.stage_cause.as_ref().is_some_and(|c| c.kind == ty::WORK_MOVED && c.overrides) {
        return Ok(());
    }
    let mut w = g.work;
    let next = stage::step(w.stage, before, after, step);
    let moved = matches!(step, Step::Moved { imported: false, .. })
        || matches!(step, Step::Moved { to: WorkState::Done | WorkState::Cancelled, imported: true });
    // A stage an owner's move set, and the facts haven't moved since.
    let held = next == w.stage && w.stage_cause.as_ref().is_some_and(|c| c.kind == ty::WORK_MOVED && c.overrides);
    let state = match step {
        Step::Moved { to, .. } if moved => to,
        _ if held => w.state,
        _ => stage::state_of(next, after.unverified && !after.checked, w.state),
    };
    let from = (w.stage, w.state);
    if next != w.stage || moved {
        let mut c = cause(ev);
        c.overrides = moved && next != after.stage;
        if child.is_some() {
            c.via = ev.work_id.clone().filter(|w| w != id);
        }
        w.stage_cause = Some(c);
    } else if let Step::Moved { to, imported: true } = step
        && next == Stage::Planned
    {
        w.stage_cause = Some(StageCause { imported: Some(to), ..cause(ev) });
    }
    if next != w.stage {
        a.stages.push(StageChange { work_id: w.id.clone(), from: w.stage, to: next });
        w.stage = next;
        w.stage_since = Some(ev.ts);
    }
    if state != w.state {
        a.changes.push(StateChange { work_id: w.id.clone(), from: w.state, to: state });
        w.state = state;
        w.state_since = Some(ev.ts);
        if derive::always_now(state) {
            w.horizon = Horizon::Now;
        }
    }
    w.overridden = w.stage_cause.as_ref().is_some_and(|c| c.kind == ty::WORK_MOVED && c.overrides);
    let parent = w.parent_id.clone();
    let changed = (w.stage, w.state) != from;
    tx.update_work(&w)?;
    a.touched.insert(w.id.clone());
    if changed
        && let Some(p) = parent
        && p != id
        && !a.rolling.contains(&p)
    {
        a.rolling.insert(p.clone());
        restage(tx, cfg, a, &p, ev, Step::Fact, Some((id, from.0)))?;
        a.rolling.remove(&p);
    }
    Ok(())
}
