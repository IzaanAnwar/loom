//! What a session takes over from ended ones, by a recorded link (`session.carried`) and never by its name. The same
//! process or background job is the same session: it keeps the name, the unread mail and the answers. Otherwise the
//! next session started in the folder gets the unread mail and the answers. When none starts there within
//! `FOLDER_FIRST`, the next session anywhere gets the owner's answers only. A live session's mail never moves.

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{Value, json};

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

use super::{Ctx, emit, msg, session};

/// How long an ended session's folder has its answers to itself.
const FOLDER_FIRST: Duration = Duration::from_secs(3600);

/// What runs a session: its process, and the background job a restart keeps.
#[derive(Clone, Debug, Default)]
pub struct Process {
    pub host: String,
    pub pid: Option<i64>,
    pub started_at: Option<i64>,
    pub job: Option<String>,
    /// `/clear`: this session replaces the one its process ran.
    pub cleared: bool,
    /// A scripted run of one prompt (`claude -p`, `codex exec`): it takes over nothing from the folder.
    pub one_off: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum How {
    /// The same process or background job.
    Same,
    /// The next session in the folder.
    Folder,
}

impl How {
    fn as_str(self) -> &'static str {
        match self {
            How::Same => "same",
            How::Folder => "folder",
        }
    }
}

/// A link: `heir` carries on from `past`.
struct Link {
    past: String,
    heir: String,
    same: bool,
}

/// The links of one side, oldest first. One made before the past session last ended is over: it came back since.
fn links(r: &dyn Reader, q: EventQuery) -> Result<Vec<Link>> {
    let mut out = Vec::new();
    for e in r.events(&EventQuery { kinds: vec![ty::SESSION_CARRIED.into()], ..q })? {
        let (Some(past), Some(heir)) = (e.subject, e.session_id) else { continue };
        if r.session(&past)?.and_then(|s| s.ended_at).is_some_and(|end| end <= e.ts) {
            let same = e.data.get("how").and_then(Value::as_str) == Some(How::Same.as_str());
            out.push(Link { past, heir, same });
        }
    }
    Ok(out)
}

fn heir(r: &dyn Reader, id: &str) -> Result<Option<Link>> {
    Ok(links(r, EventQuery { subject: Some(id.to_string()), ..Default::default() })?.pop())
}

/// `id`, or the last session that carries on from it.
pub fn current(r: &dyn Reader, id: String) -> Result<String> {
    let mut seen = BTreeSet::from([id.clone()]);
    let mut at = id;
    while let Some(next) = heir(r, &at)? {
        if !seen.insert(next.heir.clone()) {
            break;
        }
        at = next.heir;
    }
    Ok(at)
}

/// The ended sessions `id` carries on from, through any number of restarts.
pub fn past(r: &dyn Reader, id: &str) -> Result<Vec<String>> {
    walk_back(r, id, false)
}

/// Whether `session` is `asker` itself, restarted in the same process or background job.
pub fn is_same(r: &dyn Reader, session: &str, asker: &str) -> Result<bool> {
    Ok(session == asker || walk_back(r, session, true)?.iter().any(|p| p == asker))
}

fn walk_back(r: &dyn Reader, id: &str, only_same: bool) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut next = vec![id.to_string()];
    while let Some(at) = next.pop() {
        for l in links(r, EventQuery { session_id: Some(at), ..Default::default() })? {
            if (l.same || !only_same) && l.past != id && !out.contains(&l.past) {
                out.push(l.past.clone());
                next.push(l.past);
            }
        }
    }
    Ok(out)
}

/// Links a main session that just started to the ended sessions it carries on from and hands it what is theirs.
/// Runs before the session gets a name of its own.
pub fn on_start(tx: &mut dyn Tx, ctx: &Ctx, sid: &str, me: &Process) -> Result<()> {
    let Some(s) = tx.session(sid)?.filter(|s| !s.is_guest()) else { return Ok(()) };
    if let Some(old) = same_process(tx, ctx, sid, me)? {
        return take(tx, ctx, &old, sid, How::Same);
    }
    if me.one_off {
        return Ok(());
    }
    let folder = |s: &Session| s.cwd.as_deref().map(|c| c.trim_end_matches('/').to_string());
    for old in tx.sessions_since(ctx.now.minus(msg::WAITS_FOR))? {
        let here = folder(&old).is_some() && folder(&old) == folder(&s);
        if here && old.id != sid && !old.is_guest() && session::gone(&old, ctx.now) && heir(&*tx, &old.id)?.is_none() {
            take(tx, ctx, &old, sid, How::Folder)?;
        }
    }
    take_answers(tx, ctx, sid)
}

/// The ended session this process or background job ran. A process that still runs other sessions can't say which one
/// this is, so it names none.
fn same_process(tx: &mut dyn Tx, ctx: &Ctx, sid: &str, me: &Process) -> Result<Option<Session>> {
    let mut ran: Vec<String> = Vec::new();
    let since = Some(ctx.now.minus(msg::WAITS_FOR));
    for e in tx.events(&EventQuery { kinds: vec![ty::SESSION_PROCESS.into()], since, ..Default::default() })? {
        let Some(id) = e.session_id.filter(|id| id != sid) else { continue };
        ran.retain(|r| *r != id);
        let of = |k: &str| e.data.get(k).cloned().unwrap_or_default();
        let here = of("host").as_str() == Some(me.host.as_str());
        // A pid alone may be another process's by now, unless the runtime says it cleared.
        let started = match (of("started_at").as_i64(), me.started_at) {
            (Some(a), Some(b)) => crate::host::procs::same_start(a, b),
            _ => me.cleared,
        };
        let process = me.pid.is_some() && of("pid").as_i64() == me.pid && started;
        let job = !me.one_off && me.job.is_some() && of("job").as_str() == me.job.as_deref();
        if here && (process || job) {
            ran.push(id);
        }
    }
    let (mut live, mut ended) = (Vec::new(), Vec::new());
    for id in ran {
        match tx.session(&id)? {
            Some(s) if s.ended_at.is_none() => live.push(s),
            Some(s) if heir(&*tx, &id)?.is_none() => ended.push(s),
            _ => {}
        }
    }
    let last = ended.into_iter().max_by_key(|s| s.ended_at);
    let replaced = me.cleared && last.as_ref().is_some_and(|s| s.end_reason.as_deref() == Some("clear"));
    match live.as_slice() {
        _ if replaced => Ok(last),
        [] => Ok(last),
        [one] if me.cleared => Ok(Some(session::end(tx, ctx, &one.id, "clear", None)?)),
        _ => Ok(None),
    }
}

/// Whether loom knows the process `session` runs in, so its end is seen and silence alone doesn't end it.
pub fn has_process(r: &dyn Reader, session: &str) -> Result<bool> {
    let q = EventQuery {
        kinds: vec![ty::SESSION_PROCESS.into()],
        session_id: Some(session.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.first().is_some_and(|e| e.data.get("pid").is_some_and(Value::is_i64)))
}

fn take(tx: &mut dyn Tx, ctx: &Ctx, old: &Session, sid: &str, how: How) -> Result<()> {
    let ev = ctx.event(ty::SESSION_CARRIED).session(Some(sid)).subject(old.id.clone());
    emit(tx, ctx, ev.data(json!({"how": how.as_str()})))?;
    if let Some(name) = old.name.as_deref() {
        if how == How::Same && tx.session(sid)?.is_some_and(|s| s.name.is_none()) {
            tx.set_session_name(sid, Some(name))?;
            emit(tx, ctx, ctx.event(ty::SESSION_NAMED).session(Some(sid)).subject(name))?;
        }
        // Mail held under the name before loom held it for the session itself.
        if session::holder(&*tx, ctx.now, name)?.is_none_or(|h| h == sid) {
            msg::deliver_held(tx, ctx, name, sid)?;
        }
    }
    msg::deliver_held(tx, ctx, &msg::ended_box(&old.id), sid)?;
    msg::inherit(tx, ctx, &old.id, sid)?;
    for e in tx.events(&EventQuery { inbox_for: Some(old.id.clone()), ..Default::default() })? {
        if e.kind != ty::MSG_RECEIVED {
            tx.set_inbox_target(e.seq, sid)?;
        }
    }
    Ok(())
}

/// The owner's answers to a question, as inbox items.
pub fn is_answer(e: &Event) -> bool {
    matches!(e.kind.as_str(), ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED)
}

/// Hands `sid` the owner's answers whose asker ended `FOLDER_FIRST` ago or more, with nobody carrying on from it.
fn take_answers(tx: &mut dyn Tx, ctx: &Ctx, sid: &str) -> Result<()> {
    let due = ctx.now.minus(FOLDER_FIRST);
    for e in tx.events(&EventQuery { undelivered: true, ..Default::default() })?.into_iter().filter(is_answer) {
        let Some(to) = e.to_session.filter(|to| to != sid) else { continue };
        let left = tx.session(&to)?.is_none_or(|s| session::gone(&s, ctx.now) && s.ended_at.is_some_and(|t| t <= due));
        if left {
            tx.set_inbox_target(e.seq, sid)?;
        }
    }
    Ok(())
}

/// Who asked `d` when that was another session than `me`, by its room name: "Kaze, which has ended".
pub fn asked_by_another(r: &dyn Reader, d: &Decision, me: &str) -> Result<Option<String>> {
    let Some(asker) = d.asked_by_session.as_deref() else { return Ok(None) };
    if is_same(r, me, asker)? || r.session(asker)?.is_none_or(|s| s.ended_at.is_none()) {
        return Ok(None);
    }
    let name = super::reask::handle_of(r, Some(asker))?.unwrap_or_else(|| "another session".into());
    Ok(Some(format!("{name}, which has ended")))
}

/// Whether an answer to `d` is still unread. One loom gave itself went back to the asker with its question.
pub fn waits(r: &dyn Reader, d: &Decision) -> Result<bool> {
    if d.state != DecisionState::Answered || d.answered_by.as_deref().is_some_and(|by| by.starts_with("service:")) {
        return Ok(false);
    }
    let q = EventQuery { undelivered: true, decision_id: Some(d.id.clone()), ..Default::default() };
    Ok(r.events(&q)?.iter().any(is_answer))
}

/// The owner's answers no session has read yet, oldest first, less those already acted on.
pub fn not_picked_up(r: &dyn Reader) -> Result<Vec<Decision>> {
    let mut out: Vec<Decision> = Vec::new();
    for e in r.events(&EventQuery { undelivered: true, ..Default::default() })?.into_iter().filter(is_answer) {
        let Some(d) = e.decision_id.as_deref().map(|id| r.decision(id)).transpose()?.flatten() else { continue };
        if !out.iter().any(|x| x.id == d.id) && waits(r, &d)? {
            out.push(d);
        }
    }
    Ok(out)
}
