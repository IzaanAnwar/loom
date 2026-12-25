use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::{Value, json};

use crate::clock::{DAY_MS, Ts};
use crate::domain::event::ty;
use crate::domain::input::RunStart;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, RunQuery, Tx, WorkQuery};

use super::{Ctx, emit, epic_rows, live_states, run};

/// What resuming a session takes, and which sessions a restore reopens (`ops::resume`).
pub use super::resume::{Probe, Resume, ResumeSpec, restore_set};

/// `session.started` plus the session's run (reused on resume, clear and compact); also sweeps lost runs.
/// A hook passes `dedupe`, so a re-fire changes nothing.
pub fn start(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    id: &str,
    cwd: Option<&str>,
    how: &str,
    dedupe: Option<&str>,
) -> Result<(Session, Run)> {
    if let Some(key) = dedupe
        && tx.has_dedupe(key)?
        && let Some(s) = tx.session(id)?
    {
        let q = RunQuery { session_id: Some(id.to_string()), kind: Some(RunKind::Session), ..Default::default() };
        if let Some(r) = tx.runs(&q)?.pop() {
            return Ok((s, r));
        }
    }
    let back = coming_back(&*tx, ctx, id)?;
    let existing = tx.session(id)?;
    let s = Session {
        name: None,
        id: id.to_string(),
        cwd: cwd.map(str::to_string).or_else(|| existing.as_ref().and_then(|e| e.cwd.clone())),
        started_at: existing.as_ref().map(|e| e.started_at).unwrap_or(ctx.now),
        last_seen_at: ctx.now,
        ended_at: existing.as_ref().and_then(|e| e.ended_at),
        end_reason: existing.as_ref().and_then(|e| e.end_reason.clone()),
        is_orchestrator: existing.as_ref().is_some_and(|e| e.is_orchestrator),
        account: existing.as_ref().and_then(|e| e.account.clone()),
        rest_since: existing.as_ref().and_then(|e| e.rest_since),
        rest_by: existing.as_ref().and_then(|e| e.rest_by.clone()),
    };
    tx.upsert_session(&s)?;
    let mut ev = ctx.event(ty::SESSION_STARTED).session(Some(id)).data(json!({"cwd": cwd, "how": how}));
    if let Some(key) = dedupe {
        ev = ev.dedupe(key);
    }
    emit(tx, ctx, ev)?;
    let live = tx.runs(&RunQuery {
        session_id: Some(id.to_string()),
        kind: Some(RunKind::Session),
        states: live_states(),
        ..Default::default()
    })?;
    let session_run = match live.into_iter().last() {
        Some(r) => {
            tx.touch_run(&r.id, ctx.now)?;
            r
        }
        None => {
            let input = RunStart {
                kind: RunKind::Session,
                work_id: None,
                domains: vec![],
                queue: false,
                enforce: false,
                session_id: Some(id.to_string()),
                agent_id: None,
                parent_run_id: None,
                model: None,
                cc_version: None,
                cwd: cwd.map(str::to_string),
                branch: None,
                transcript_path: None,
                promote: None,
            };
            let run_ctx = Ctx { run_id: None, ..ctx.clone() };
            run::start(tx, &run_ctx, &input)?.map_err(|e| Error::internal(format!("session run: {e}")))?
        }
    };
    run::sweep(tx, ctx)?;
    revive_if_back(tx, ctx, id, back)?;
    Ok((tx.session(id)?.expect("just written"), session_run))
}

/// Marks the session seen now, handing one that comes back its items' waiting mail.
pub fn touch(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<()> {
    let back = coming_back(&*tx, ctx, id)?;
    tx.touch_session(id, ctx.now)?;
    revive_if_back(tx, ctx, id, back)
}

/// Whether a known session is out of the claim window or ended before it is seen now.
fn coming_back(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<bool> {
    Ok(r.session(id)?.is_some() && super::claim::session_live(r, id, ctx.now)?.is_none())
}

/// Hands a session its items' waiting mail when being seen made it live again; an ended one stays ended.
fn revive_if_back(tx: &mut dyn Tx, ctx: &Ctx, id: &str, back: bool) -> Result<()> {
    if back && super::claim::session_live(&*tx, id, ctx.now)?.is_some() {
        super::item_reach::on_revived(tx, ctx, id)?;
    }
    Ok(())
}

/// `session.ended`: the session run completes and its other live runs become interrupted.
pub fn end(tx: &mut dyn Tx, ctx: &Ctx, id: &str, reason: &str, dedupe: Option<&str>) -> Result<Session> {
    let s = tx.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    if let Some(key) = dedupe
        && tx.has_dedupe(key)?
    {
        return Ok(s);
    }
    let mut ev = ctx.event(ty::SESSION_ENDED).session(Some(id)).run(None).data(json!({"reason": reason}));
    if let Some(key) = dedupe {
        ev = ev.dedupe(key);
    }
    emit(tx, ctx, ev)?;
    Ok(tx.session(id)?.expect("exists"))
}

pub fn claim_orchestrator(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Session> {
    tx.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    emit(tx, ctx, ctx.event(ty::SESSION_ORCHESTRATOR).session(Some(id)))?;
    super::msg::deliver_held(tx, ctx, "orchestrator", id)?;
    Ok(tx.session(id)?.expect("exists"))
}

pub fn list(r: &dyn Reader) -> Result<Vec<Session>> {
    r.live_sessions()
}

/// The owner puts a session to rest: broadcasts wait as a digest, and only direct and owner messages,
/// or new work for it, wake it. An agent never rests a session, its own included.
pub fn rest(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Session> {
    let ctx =
        ctx.as_owner("only the owner puts a session to rest: `loom session rest <name>` in a terminal, or the board")?;
    let s = tx.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    if s.rest_since.is_none() {
        tx.set_session_rest(id, Some(ctx.now), Some(&ctx.actor.id))?;
        emit(tx, &ctx, ctx.event(ty::SESSION_RESTED).session(Some(id)))?;
    }
    Ok(tx.session(id)?.expect("exists"))
}

/// The owner sets a session to work as a teammate: that login's PRs count as the session's own
/// for the hook's PR guard. Owner-only and proven at the terminal (D-648), never under full access; `None` clears it.
pub fn work_as(tx: &mut dyn Tx, ctx: &Ctx, id: &str, login: Option<&str>) -> Result<()> {
    if !ctx.is_human() {
        return Err(Error::refused(
            "only the owner sets a session to work as a teammate; ask with `loom decide ask`",
        ));
    }
    ctx.prove_owner()?;
    tx.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    let login = login.map(str::trim).unwrap_or_default();
    emit(tx, ctx, ctx.event(ty::SESSION_WORKS_AS).subject(id).data(json!({"login": login})))?;
    Ok(())
}

/// The teammate login the owner set `session` to work as, if any.
pub fn works_as(r: &dyn Reader, session: &str) -> Result<Option<String>> {
    let q = crate::store::EventQuery {
        kinds: vec![ty::SESSION_WORKS_AS.into()],
        subject: Some(session.to_string()),
        ..Default::default()
    };
    let last = r.events(&q)?.pop();
    Ok(last.and_then(|e| e.data.get("login").and_then(|l| l.as_str()).filter(|l| !l.is_empty()).map(str::to_string)))
}

/// Wakes a resting session: the owner (`session wake`), or new work for it (a handoff, a claim on an item).
/// Its held broadcasts arrive as one digest.
pub fn wake(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: &str) -> Result<Session> {
    let s = tx.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    if s.rest_since.is_some() {
        tx.set_session_rest(id, None, None)?;
        emit(tx, ctx, ctx.event(ty::SESSION_WOKE).session(Some(id)).data(json!({"why": why})))?;
        super::msg::deliver_held(tx, ctx, &super::msg::rest_box(id), id)?;
    }
    Ok(tx.session(id)?.expect("exists"))
}

/// A session marked ended that acted after it counts as running until it is silent this long.
const STILL_ACTING: Duration = Duration::from_secs(30 * 60);

/// Whether a session has ended, and wasn't only marked so while it still runs.
fn gone(s: &Session, now: Ts) -> bool {
    s.ended_at.is_some_and(|end| s.last_seen_at <= end || s.last_seen_at < now.minus(STILL_ACTING))
}

fn same_name(a: &Session, b: &Session) -> bool {
    matches!((&a.name, &b.name), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b))
}

/// The live session that carries on from `id`: `id` ended, and this one has its name now (a restart gets a new id).
pub fn successor(r: &dyn Reader, now: Ts, id: &str) -> Result<Option<String>> {
    let Some(old) = r.session(id)?.filter(|s| s.name.is_some() && gone(s, now)) else { return Ok(None) };
    Ok(r.live_sessions()?.into_iter().find(|s| s.id != id && !s.is_guest() && same_name(s, &old)).map(|s| s.id))
}

/// `id`, or the session that carries on from it.
pub fn current(r: &dyn Reader, now: Ts, id: String) -> Result<String> {
    Ok(successor(r, now, &id)?.unwrap_or(id))
}

/// The sessions of the last week that `id` carries on from: ended, with its name.
pub fn predecessors(r: &dyn Reader, now: Ts, id: &str) -> Result<Vec<String>> {
    let Some(me) = r.session(id)?.filter(|s| s.ended_at.is_none() && !s.is_guest()) else { return Ok(Vec::new()) };
    let past = r.sessions_since(now.minus(super::msg::WAITS_FOR))?;
    Ok(past.into_iter().filter(|s| s.id != id && gone(s, now) && same_name(s, &me)).map(|s| s.id).collect())
}

/// The one of several live sessions called `name` that its messages go to: a running one before a silent one, then
/// the first to take the name, so taking a name never brings another live session's mail.
pub fn holder(r: &dyn Reader, now: Ts, name: &str) -> Result<Option<String>> {
    let mut held = Vec::new();
    for s in r.live_sessions()?.into_iter().filter(|s| s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))) {
        let named = r.events(&EventQuery {
            kinds: vec![ty::SESSION_NAMED.to_string()],
            session_id: Some(s.id.clone()),
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        })?;
        let silent = super::claim::session_live(r, &s.id, now)?.is_none();
        held.push((silent, named.first().map_or(0, |e| e.seq), s.id));
    }
    Ok(held.into_iter().min().map(|(_, _, id)| id))
}

/// Records which Claude config dir a session runs under, from its transcript path (`~/.claude-work/projects/…`),
/// when none is recorded yet.
pub fn note_account(tx: &mut dyn Tx, id: &str, transcript: Option<&str>) -> Result<()> {
    if tx.session(id)?.is_some_and(|s| s.account.is_some()) {
        return Ok(());
    }
    let Some(dir) = transcript.and_then(|t| t.split_once("/projects/")).map(|(d, _)| d) else { return Ok(()) };
    let account = dir.rsplit('/').next().unwrap_or(dir);
    if account.starts_with(".claude") {
        tx.set_session_account(id, account)?;
    }
    Ok(())
}

/// Registers the calling session when its hooks never did (a config dir running an old plugin): its messages,
/// name and brief work instead of failing with "no session".
pub fn ensure(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    if let Some(id) = ctx.session_id.as_deref()
        && tx.session(id)?.is_none()
    {
        start(tx, ctx, id, None, "registered by a loom call (its hooks never ran: `loom plugin status`)", None)?;
    }
    Ok(())
}

/// How far back a session's page lists what it finished.
const FINISHED_FOR_MS: i64 = 7 * DAY_MS;

/// An item a session moved to done.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Finished {
    pub id: String,
    pub short: String,
    pub title: String,
    pub finished_at: Ts,
}

/// The items `session` moved to done in the last week that are still done, newest first: one read of its state
/// changes and one of their items, never a read per item.
pub fn finished(r: &dyn Reader, session: &str, now: Ts) -> Result<Vec<Finished>> {
    let changes = EventQuery {
        session_id: Some(session.to_owned()),
        kinds: vec![ty::WORK_STATE_CHANGED.to_owned()],
        since: Some(Ts::from_unix_ms(now.unix_ms() - FINISHED_FOR_MS)),
        ..Default::default()
    };
    let mut done_at: BTreeMap<String, Ts> = BTreeMap::new();
    for change in r.events(&changes)? {
        let to_done = change.data.get("to").and_then(Value::as_str) == Some(WorkState::Done.as_str());
        let (true, Some(work)) = (to_done, change.work_id) else { continue };
        let at = done_at.entry(work).or_insert(change.ts);
        *at = (*at).max(change.ts);
    }
    if done_at.is_empty() {
        return Ok(vec![]);
    }
    let still_done =
        WorkQuery { ids: done_at.keys().cloned().collect(), states: vec![WorkState::Done], ..Default::default() };
    let mut finished: Vec<Finished> = r
        .works(&still_done)?
        .into_iter()
        .filter_map(|work| {
            Some(Finished {
                finished_at: *done_at.get(&work.id)?,
                short: epic_rows::short_name(&work.title),
                id: work.id,
                title: work.title,
            })
        })
        .collect();
    finished.sort_by(|a, b| b.finished_at.cmp(&a.finished_at).then_with(|| a.id.cmp(&b.id)));
    Ok(finished)
}
