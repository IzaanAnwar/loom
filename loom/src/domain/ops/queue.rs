//! The builder queue. The limit is enforced where an agent starts: PreToolUse on the Agent tool asks
//! `admit` before the subagent exists. Over the limit the start is refused and queued (a `queued` run, its position
//! and an ETA); the session is told when its turn comes (`capacity.freed`) and spawns again. Only builders count.
//!
//! A start that was let through holds its slot as a pending spawn (meta `spawn.<tool use id>`) until SubagentStart
//! records the run, so builders spawned in one message can't all pass on the same count. A freed slot is held the
//! same way for the queued start told about it (meta `spawn.reserved.<run id>`) for `RESERVED_FOR`, so another
//! session's spawn can't take it first; unused, it passes to the next start in the queue. A started spawn stays as
//! meta `spawned.<tool use id>` until its subagent's first tool call pairs the run with it, at most a day. Order is the item's
//! priority, then the time it queued, the way CI runners take jobs (Buildkite's priority, then FIFO).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit, live_states, new_id};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{Reader, RunQuery, Tx};

/// A let-through start not yet recorded by SubagentStart holds a slot this long.
const PENDING_FOR: Duration = Duration::from_secs(120);
const PENDING: &str = "spawn.";
const RESERVED: &str = "spawn.reserved.";
/// A started spawn, kept under its tool use id until its subagent's first tool call pairs the run with it exactly.
const STARTED: &str = "spawned.";
const STARTED_FOR: Duration = Duration::from_secs(86_400);
/// How long a freed slot waits for the queued start told about it.
const RESERVED_FOR: Duration = Duration::from_secs(600);
/// Typical durations come from this many days of finished builder runs, once there are this many of them.
const TYPICAL_DAYS: u64 = 30;
const TYPICAL_MIN_RUNS: usize = 3;
/// A live builder past the typical duration is still expected to need this long.
const OVERDUE: u64 = 300;

/// An Agent tool call, as PreToolUse sees it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Spawn {
    pub session_id: Option<String>,
    pub kind: RunKind,
    pub work_id: Option<String>,
    pub headline: Option<String>,
    pub agent_type: Option<String>,
    /// The queued run this start takes over, if it was queued before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_run: Option<String>,
    #[serde(default)]
    pub at: Option<Ts>,
    /// A freed slot held for `queued_run`, not a start let through.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reserved: bool,
}

/// Where a refused start waits.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Place {
    pub run_id: String,
    pub position: usize,
    pub of: usize,
    pub live: u32,
    pub limit: u32,
    /// Seconds until its slot is expected, from the typical builder run; None with too few finished runs.
    pub eta_secs: Option<u64>,
    pub typical_secs: Option<u64>,
}

pub enum Admit {
    Go,
    Queued(Place),
}

/// One queued builder start, for the board and `loom coord`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Waiting {
    pub run_id: String,
    pub work_id: Option<String>,
    pub session_id: Option<String>,
    pub session: Option<String>,
    pub since: Ts,
    pub position: usize,
    pub eta_secs: Option<u64>,
}

fn holds_for(s: &Spawn) -> Duration {
    if s.reserved { RESERVED_FOR } else { PENDING_FOR }
}

/// The starts let through and the slots held for queued starts, while they hold.
fn pending(r: &dyn Reader, now: Ts) -> Result<Vec<(String, Spawn)>> {
    let mut out = Vec::new();
    for (k, v) in r.meta_prefix(PENDING)? {
        let Ok(s) = serde_json::from_str::<Spawn>(&v) else { continue };
        if s.at.is_some_and(|at| now.secs_since(at) < holds_for(&s).as_secs() as i64) {
            out.push((k, s));
        }
    }
    Ok(out)
}

/// The queued runs a held slot or a let-through start is for.
fn holding(r: &dyn Reader, now: Ts) -> Result<Vec<String>> {
    Ok(pending(r, now)?.into_iter().filter_map(|(_, s)| s.queued_run).collect())
}

/// The builder starts holding a slot in `pool` (all but `except`).
fn held_in(r: &dyn Reader, ctx: &Ctx, pool: &super::capacity::Pool, except: Option<&str>) -> Result<usize> {
    let mut n = 0;
    for (k, s) in pending(r, ctx.now)? {
        if s.kind == RunKind::Builder
            && except != Some(k.as_str())
            && super::capacity::pool_of(r, ctx.cfg, s.session_id.as_deref())? == *pool
        {
            n += 1;
        }
    }
    Ok(n)
}

fn in_pool(r: &dyn Reader, ctx: &Ctx, pool: &super::capacity::Pool, runs: Vec<Run>) -> Result<Vec<Run>> {
    let mut out = Vec::new();
    for run in runs {
        if super::capacity::pool_of(r, ctx.cfg, run.session_id.as_deref())? == *pool {
            out.push(run);
        }
    }
    Ok(out)
}

fn live_builders(r: &dyn Reader) -> Result<Vec<Run>> {
    r.runs(&RunQuery { kind: Some(RunKind::Builder), states: live_states(), ..Default::default() })
}

/// The queued builder starts still waiting, in order (`waiting`).
pub fn queued(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Run>> {
    let ttl = ctx.cfg.coord.queue_ttl()?;
    let mut runs: Vec<(Priority, Run)> = Vec::new();
    for run in
        r.runs(&RunQuery { kind: Some(RunKind::Builder), states: vec![ExecState::Queued], ..Default::default() })?
    {
        if !waiting(r, ctx.now, ttl, &run)? {
            continue;
        }
        let p = run.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten().map_or(Priority::None, |w| w.priority);
        runs.push((p, run));
    }
    runs.sort_by(|(pa, a), (pb, b)| pa.cmp(pb).then(a.started_at.cmp(&b.started_at)).then(a.id.cmp(&b.id)));
    Ok(runs.into_iter().map(|(_, r)| r).collect())
}

fn waiting(r: &dyn Reader, now: Ts, ttl: Duration, run: &Run) -> Result<bool> {
    Ok(left(r, now, ttl, run)?.is_none())
}

/// Why a queued start no longer waits, or None while it does. A live session that waits for its slot notice asks
/// nothing meanwhile, so its start waits until the session ends or goes silent, or its item is done; a start with no
/// session waits while it asked within `[coord] queue_ttl`.
fn left(r: &dyn Reader, now: Ts, ttl: Duration, run: &Run) -> Result<Option<String>> {
    if let Some(w) = run.work_id.as_deref().map(|id| r.work(id)).transpose()?.flatten()
        && matches!(w.state, WorkState::Done | WorkState::Cancelled)
    {
        return Ok(Some(format!("{} is {}", w.id, w.state)));
    }
    Ok(match &run.session_id {
        Some(s) => super::claim::session_live(r, s, now)?.is_none().then(|| "its session ended or went silent".into()),
        None => (now.secs_since(run.last_seen_at) >= ttl.as_secs() as i64)
            .then(|| "nobody asked for it within [coord] queue_ttl".into()),
    })
}

/// A queued start whose session already has a live builder on its item: the start went ahead without taking this
/// run over, so nobody waits on it.
pub fn superseded(r: &dyn Reader, run: &Run) -> Result<bool> {
    let (Some(work), Some(session)) = (run.work_id.as_deref(), run.session_id.as_deref()) else { return Ok(false) };
    let q = RunQuery {
        work_id: Some(work.to_string()),
        kind: Some(RunKind::Builder),
        states: live_states(),
        ..Default::default()
    };
    Ok(r.runs(&q)?.iter().any(|l| l.id != run.id && l.session_id.as_deref() == Some(session)))
}

/// `capacity.freed` is told about a queued run; once that run started, ended or was superseded, or the slot held
/// for it passed on, the notice is stale.
pub fn notice_stale(r: &dyn Reader, now: Ts, queued_run: Option<&str>) -> Result<bool> {
    let Some(run) = queued_run.map(|id| r.run(id)).transpose()?.flatten() else { return Ok(true) };
    Ok(run.exec_state != ExecState::Queued || superseded(r, &run)? || !holding(r, now)?.contains(&run.id))
}

/// The median duration of the builder runs that finished in the last 30 days.
pub fn typical(r: &dyn Reader, now: Ts) -> Result<Option<u64>> {
    let since = now.minus(Duration::from_secs(TYPICAL_DAYS * 86_400));
    let mut d = r.run_durations(RunKind::Builder, ExecState::Completed, since)?;
    if d.len() < TYPICAL_MIN_RUNS {
        return Ok(None);
    }
    d.sort_unstable();
    Ok(Some(d[d.len() / 2]))
}

/// Seconds until each place in the queue starts: slots free as live builders reach the typical duration, and each
/// start ahead takes the next slot for one typical run.
pub fn etas(
    now: Ts,
    live: &[Run],
    pending: usize,
    limit: u32,
    places: usize,
    typical: Option<u64>,
) -> Vec<Option<u64>> {
    let Some(t) = typical else { return vec![None; places] };
    let mut free: BinaryHeap<Reverse<u64>> = live
        .iter()
        .map(|r| Reverse(t.saturating_sub(now.secs_since(r.started_at).max(0) as u64).max(OVERDUE.min(t))))
        .chain(std::iter::repeat_n(Reverse(t), pending))
        .collect();
    while free.len() < limit as usize {
        free.push(Reverse(0));
    }
    (0..places)
        .map(|_| {
            let Reverse(at) = free.pop().unwrap_or(Reverse(0));
            free.push(Reverse(at + t));
            Some(at)
        })
        .collect()
}

/// Lets a start through, holding its slot, or queues it.
pub fn admit(tx: &mut dyn Tx, ctx: &Ctx, tool_use_id: &str, spawn: &Spawn) -> Result<Admit> {
    let mut spawn = Spawn { at: Some(ctx.now), ..spawn.clone() };
    let key = format!("{PENDING}{tool_use_id}");
    if spawn.kind != RunKind::Builder {
        tx.set_meta(&key, &serde_json::to_string(&spawn)?)?;
        return Ok(Admit::Go);
    }
    pass_on(tx, ctx)?;
    let pool = super::capacity::pool_of(&*tx, ctx.cfg, spawn.session_id.as_deref())?;
    let Some(limit) = pool.limit(&*tx, ctx.cfg)? else {
        tx.set_meta(&key, &serde_json::to_string(&spawn)?)?;
        return Ok(Admit::Go);
    };
    let live = super::capacity::live_in(&*tx, ctx.cfg, &pool)?;
    let queue = in_pool(&*tx, ctx, &pool, queued(&*tx, ctx)?)?;
    let mine = queue.iter().position(|q| q.session_id == spawn.session_id && q.work_id == spawn.work_id);
    if let Some(i) = mine {
        let slot = format!("{RESERVED}{}", queue[i].id);
        if pending(&*tx, ctx.now)?.iter().any(|(k, _)| *k == slot) {
            tx.delete_meta(&slot)?;
            spawn.queued_run = Some(queue[i].id.clone());
            tx.set_meta(&key, &serde_json::to_string(&spawn)?)?;
            return Ok(Admit::Go);
        }
    }
    let held = held_in(&*tx, ctx, &pool, Some(&key))?;
    // A start that holds a slot is counted in `held`, not ahead.
    let holding = holding(&*tx, ctx.now)?;
    let ahead = queue[..mine.unwrap_or(queue.len())].iter().filter(|q| !holding.contains(&q.id)).count();
    let free = (limit as usize).saturating_sub(live.len() + held);
    if free > ahead {
        spawn.queued_run = mine.map(|i| queue[i].id.clone());
        tx.set_meta(&key, &serde_json::to_string(&spawn)?)?;
        return Ok(Admit::Go);
    }
    let run_id = match mine {
        Some(i) => {
            tx.touch_run(&queue[i].id, ctx.now)?;
            queue[i].id.clone()
        }
        None => enqueue(tx, ctx, &spawn)?,
    };
    let of = queue.len() + usize::from(mine.is_none());
    let typical = typical(&*tx, ctx.now)?;
    let eta = etas(ctx.now, &live, held, limit, ahead + 1, typical).pop().flatten();
    Ok(Admit::Queued(Place {
        run_id,
        position: ahead + 1,
        of,
        live: (live.len() + held) as u32,
        limit,
        eta_secs: eta,
        typical_secs: typical,
    }))
}

fn enqueue(tx: &mut dyn Tx, ctx: &Ctx, s: &Spawn) -> Result<String> {
    let run = Run {
        id: new_id(ctx.now),
        work_id: s.work_id.clone(),
        parent_run_id: ctx.run_id.clone(),
        resumes_run_id: None,
        session_id: s.session_id.clone(),
        agent_id: None,
        actor_id: format!("agent:{}", s.agent_type.as_deref().unwrap_or("subagent")),
        kind: RunKind::Builder,
        model: None,
        cc_version: None,
        cwd: None,
        branch: None,
        transcript_path: None,
        started_at: ctx.now,
        last_seen_at: ctx.now,
        exec_state: ExecState::Queued,
        ended_at: None,
        end_reason: None,
        summary: s.headline.clone(),
        resumed_by: None,
        tokens_in: 0,
        tokens_out: 0,
        cache_read: 0,
        cache_write: 0,
        tokens_exact: false,
        domains: Vec::new(),
    };
    tx.insert_run(&run)?;
    let ev = ctx.event(ty::RUN_QUEUED).session(s.session_id.as_deref()).run(Some(&run.id)).work(s.work_id.as_deref());
    emit(tx, ctx, ev.data(json!({"limit": "builders", "kind": run.kind, "headline": s.headline})))?;
    Ok(run.id)
}

/// SubagentStart: the session's oldest let-through start of that agent type, taken so it no longer holds a slot.
pub fn take(tx: &mut dyn Tx, now: Ts, session: &str, agent_type: Option<&str>) -> Result<Option<Spawn>> {
    let mut mine: Vec<(String, Spawn)> = pending(&*tx, now)?
        .into_iter()
        .filter(|(_, s)| !s.reserved && s.session_id.as_deref() == Some(session))
        .filter(|(_, s)| agent_type.is_none() || s.agent_type.as_deref() == agent_type)
        .collect();
    mine.sort_by_key(|(k, s)| (s.at, k.clone()));
    let Some((key, spawn)) = mine.into_iter().next() else { return Ok(None) };
    tx.delete_meta(&key)?;
    let started = Spawn { at: Some(now), ..spawn.clone() };
    tx.set_meta(&format!("{STARTED}{}", &key[PENDING.len()..]), &serde_json::to_string(&started)?)?;
    Ok(Some(spawn))
}

/// The spawn the Agent tool call `tool_use_id` made, started or still pending.
pub fn by_tool_use(r: &dyn Reader, tool_use_id: &str) -> Result<Option<Spawn>> {
    for key in [format!("{STARTED}{tool_use_id}"), format!("{PENDING}{tool_use_id}")] {
        if let Some(s) = r.meta(&key)?.and_then(|v| serde_json::from_str::<Spawn>(&v).ok()) {
            return Ok(Some(s));
        }
    }
    Ok(None)
}

/// A started spawn its run was paired with is no longer kept.
pub fn forget_started(tx: &mut dyn Tx, tool_use_id: &str) -> Result<()> {
    tx.delete_meta(&format!("{STARTED}{tool_use_id}"))
}

/// Queued starts nobody waits on any more leave the queue (`run.ended` killed, with why, in the session's inbox);
/// stale pending spawns go.
pub fn expire(tx: &mut dyn Tx, ctx: &Ctx) -> Result<u32> {
    let ttl = ctx.cfg.coord.queue_ttl()?;
    let mut n = 0;
    for run in
        tx.runs(&RunQuery { states: vec![ExecState::Queued], kind: Some(RunKind::Builder), ..Default::default() })?
    {
        if run.agent_id.is_some() {
            continue;
        }
        let Some(why) = left(&*tx, ctx.now, ttl, &run)? else { continue };
        let ev =
            ctx.event(ty::RUN_ENDED).session(run.session_id.as_deref()).run(Some(&run.id)).work(run.work_id.as_deref());
        let data = json!({"summary": format!("left the queue: {why}"), "left_queue": true, "headline": run.summary});
        emit(tx, ctx, ev.outcome(RunOutcome::Killed.as_str()).data(data).notify(run.session_id.as_deref()))?;
        n += 1;
    }
    pass_on(tx, ctx)?;
    for (k, v) in tx.meta_prefix(PENDING)? {
        let Ok(s) = serde_json::from_str::<Spawn>(&v) else {
            tx.delete_meta(&k)?;
            continue;
        };
        if !s.reserved && s.at.is_none_or(|at| ctx.now.secs_since(at) >= PENDING_FOR.as_secs() as i64) {
            tx.delete_meta(&k)?;
        }
    }
    for (k, v) in tx.meta_prefix(STARTED)? {
        let at = serde_json::from_str::<Spawn>(&v).ok().and_then(|s| s.at);
        if at.is_none_or(|at| ctx.now.secs_since(at) >= STARTED_FOR.as_secs() as i64) {
            tx.delete_meta(&k)?;
        }
    }
    Ok(n)
}

/// A slot just freed: held for the first queued start (after `after`, when given) that holds no slot and wasn't
/// superseded, whose session is told (`capacity.freed`; the orchestrator when that session isn't live). None when
/// nobody waits or no slot is free.
pub fn reserve_next(tx: &mut dyn Tx, ctx: &Ctx, after: Option<&str>, dedupe: String) -> Result<Option<String>> {
    let mut queue = queued(&*tx, ctx)?;
    if queue.is_empty() {
        queue = tx.runs(&RunQuery { states: vec![ExecState::Queued], ..Default::default() })?;
    }
    let from = after.and_then(|id| queue.iter().position(|q| q.id == id)).map_or(0, |i| i + 1);
    let holding = holding(&*tx, ctx.now)?;
    let mut waiting = Vec::new();
    let mut room: Vec<(super::capacity::Pool, bool)> = Vec::new();
    for q in &queue[from.min(queue.len())..] {
        if holding.contains(&q.id) || superseded(&*tx, q)? {
            continue;
        }
        let pool = super::capacity::pool_of(&*tx, ctx.cfg, q.session_id.as_deref())?;
        let free = match room.iter().find(|(p, _)| *p == pool) {
            Some((_, free)) => *free,
            None => {
                let used = super::capacity::live_in(&*tx, ctx.cfg, &pool)?.len() + held_in(&*tx, ctx, &pool, None)?;
                let free = pool.limit(&*tx, ctx.cfg)?.is_none_or(|l| used < l as usize);
                room.push((pool, free));
                free
            }
        };
        if free {
            waiting.push(q);
        }
    }
    let Some(head) = waiting.first() else { return Ok(None) };
    let slot = Spawn {
        session_id: head.session_id.clone(),
        kind: RunKind::Builder,
        work_id: head.work_id.clone(),
        headline: head.summary.clone(),
        agent_type: None,
        queued_run: Some(head.id.clone()),
        at: Some(ctx.now),
        reserved: true,
    };
    tx.set_meta(&format!("{RESERVED}{}", head.id), &serde_json::to_string(&slot)?)?;
    let to = match head.session_id.as_deref() {
        Some(s) if super::claim::session_live(&*tx, s, ctx.now)?.is_some() => Some(s.to_string()),
        _ => super::orchestrator_or_latest(&*tx)?,
    };
    let freed = ctx
        .event(ty::CAPACITY_FREED)
        .work(head.work_id.as_deref())
        .subject(&head.id)
        .data(json!({"queued": waiting.iter().map(|r| &r.id).collect::<Vec<_>>(), "headline": head.summary}))
        .dedupe(dedupe);
    emit(tx, ctx, freed.notify(to.as_deref()))?;
    Ok(Some(head.id.clone()))
}

/// A held slot its start didn't take within `RESERVED_FOR`, or whose start left the queue, passes to the next one.
fn pass_on(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    for (k, v) in tx.meta_prefix(RESERVED)? {
        let Ok(s) = serde_json::from_str::<Spawn>(&v) else {
            tx.delete_meta(&k)?;
            continue;
        };
        let run = s.queued_run.as_deref().map(|id| tx.run(id)).transpose()?.flatten();
        let expired = s.at.is_none_or(|at| ctx.now.secs_since(at) >= RESERVED_FOR.as_secs() as i64);
        let gone = run.as_ref().is_none_or(|r| r.exec_state != ExecState::Queued);
        if !expired && !gone {
            continue;
        }
        tx.delete_meta(&k)?;
        // A start that runs took its slot.
        if run.as_ref().is_some_and(|r| r.exec_state.is_live()) {
            continue;
        }
        // Told its turn and not taken: the start is abandoned, so it leaves the queue instead of being offered
        // every freed slot first.
        if let Some(r) = run.as_ref().filter(|r| expired && r.exec_state == ExecState::Queued) {
            let why = format!("its slot was held {} min and not taken", RESERVED_FOR.as_secs() / 60);
            let ev =
                ctx.event(ty::RUN_ENDED).session(r.session_id.as_deref()).run(Some(&r.id)).work(r.work_id.as_deref());
            let data = json!({"summary": format!("left the queue: {why}"), "left_queue": true, "headline": r.summary});
            emit(tx, ctx, ev.outcome(RunOutcome::Killed.as_str()).data(data).notify(r.session_id.as_deref()))?;
        }
        let id = s.queued_run.unwrap_or_default();
        let at = s.at.map(|t| t.to_string()).unwrap_or_default();
        reserve_next(tx, ctx, Some(&id), format!("freed:passed:{id}:{at}"))?;
    }
    Ok(())
}

/// The queue in order with each start's ETA.
pub fn view(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Waiting>> {
    let queue = queued(r, ctx)?;
    let live = live_builders(r)?;
    let held = pending(r, ctx.now)?.iter().filter(|(_, s)| s.kind == RunKind::Builder).count();
    let limit = super::capacity::builders_limit(r, ctx.cfg)?;
    let etas = etas(ctx.now, &live, held, limit, queue.len(), typical(r, ctx.now)?);
    let mut names: HashMap<String, Option<String>> = HashMap::new();
    let mut out = Vec::new();
    for (i, run) in queue.into_iter().enumerate() {
        let session = match &run.session_id {
            Some(s) => match names.get(s) {
                Some(n) => n.clone(),
                None => {
                    let n = Some(super::msg::handle(r, &super::msg::Member::main(s))?);
                    names.insert(s.clone(), n.clone());
                    n
                }
            },
            None => None,
        };
        out.push(Waiting {
            run_id: run.id,
            work_id: run.work_id,
            session_id: run.session_id,
            session,
            since: run.started_at,
            position: i + 1,
            eta_secs: etas.get(i).copied().flatten(),
        });
    }
    Ok(out)
}

/// "about 25 min", "under a minute".
pub fn eta_text(secs: Option<u64>) -> String {
    match secs {
        None => "unknown (too few finished builder runs to time)".to_string(),
        Some(s) if s < 60 => "under a minute".to_string(),
        Some(s) if s < 3600 => format!("about {} min", s.div_ceil(60)),
        Some(s) => format!("about {}h{:02}", s / 3600, (s % 3600) / 60),
    }
}

/// Takes queued builder starts out of the queue (`loom coord drop`, a handoff's acceptance): each a `run.ended`
/// killed with why. Only the session's own, unless the owner drops it.
pub fn withdraw(tx: &mut dyn Tx, ctx: &Ctx, runs: &[Run], why: &str) -> Result<u32> {
    let mut n = 0;
    for run in runs.iter().filter(|r| r.exec_state == ExecState::Queued && r.agent_id.is_none()) {
        let ev =
            ctx.event(ty::RUN_ENDED).session(run.session_id.as_deref()).run(Some(&run.id)).work(run.work_id.as_deref());
        let data = json!({"summary": format!("left the queue: {why}"), "left_queue": true, "headline": run.summary});
        emit(tx, ctx, ev.outcome(RunOutcome::Killed.as_str()).data(data))?;
        n += 1;
    }
    if n > 0 {
        pass_on(tx, ctx)?;
    }
    Ok(n)
}

/// `loom coord drop <run>`: withdraws a queued start this session made.
pub fn drop_queued(tx: &mut dyn Tx, ctx: &Ctx, run_id: &str) -> Result<u32> {
    let run = super::need_run(&*tx, run_id)?;
    if run.exec_state != ExecState::Queued {
        return Err(crate::error::Error::refused(format!("{} is {}, not queued", run.id, run.exec_state)));
    }
    if run.session_id != ctx.session_id && !ctx.is_human() {
        return Err(crate::error::Error::refused(
            "that queued start is another session's; only it or the owner drops it",
        ));
    }
    withdraw(tx, ctx, &[run], "withdrawn by its session")
}

/// A handoff was accepted: the sender's queued starts for that item are no longer its to make.
pub fn drop_for_handoff(tx: &mut dyn Tx, ctx: &Ctx, sender: &str, work: &str) -> Result<u32> {
    let q = RunQuery {
        session_id: Some(sender.into()),
        work_id: Some(work.into()),
        states: vec![ExecState::Queued],
        kind: Some(RunKind::Builder),
        ..Default::default()
    };
    let runs = tx.runs(&q)?;
    withdraw(tx, ctx, &runs, &format!("{work} was handed off"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(started_mins_ago: i64, now: Ts) -> Run {
        let mut r: Run = serde_json::from_value(json!({
            "id": "R", "work_id": null, "parent_run_id": null, "resumes_run_id": null, "session_id": null,
            "agent_id": null, "actor_id": "agent:x", "kind": "builder", "model": null, "cc_version": null, "cwd": null,
            "branch": null, "transcript_path": null, "started_at": now, "last_seen_at": now, "exec_state": "running",
            "ended_at": null, "end_reason": null, "summary": null, "resumed_by": null, "tokens_in": 0, "tokens_out": 0,
            "cache_read": 0, "cache_write": 0, "tokens_exact": false, "domains": []
        }))
        .unwrap();
        r.started_at = now.minus(Duration::from_secs(started_mins_ago as u64 * 60));
        r
    }

    #[test]
    fn etas_follow_the_slots() {
        let now: Ts = "2026-11-07T12:00:00.000Z".parse().unwrap();
        let live = [run(40, now), run(10, now), run(55, now)];
        let e = etas(now, &live, 0, 3, 4, Some(3600));
        let mins: Vec<u64> = e.iter().map(|s| s.unwrap() / 60).collect();
        assert_eq!(mins, vec![5, 20, 50, 65], "the oldest frees first; the fourth waits for the first one's successor");
        assert_eq!(etas(now, &live, 0, 3, 2, None), vec![None, None]);
        let overdue = etas(now, &[run(90, now)], 0, 1, 1, Some(3600));
        assert_eq!(overdue, vec![Some(300)], "an overdue builder is still expected to take a while");
        assert_eq!(etas(now, &[], 0, 3, 1, Some(3600)), vec![Some(0)]);
        assert_eq!(etas(now, &[], 3, 3, 1, Some(3600)), vec![Some(3600)], "pending starts hold a full run");
    }

    #[test]
    fn eta_words() {
        assert_eq!(eta_text(Some(30)), "under a minute");
        assert_eq!(eta_text(Some(1500)), "about 25 min");
        assert_eq!(eta_text(Some(5400)), "about 1h30");
    }
}
