use std::time::Duration;

use serde_json::Value;

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Tx};

use super::{Ctx, Quiet};

/// Undelivered owner actions for the session, oldest first (a detached wait's end is one: `loom inbox` settles the
/// session's waits first); also a liveness touch for the session, and the wake module's heartbeat (the hooks module
/// polls this every few seconds; `ops::reach`). Empty while a resumed session waits for its person.
pub fn list(tx: &mut dyn Tx, ctx: &Ctx, session_id: &str) -> Result<Vec<InboxItem>> {
    own(ctx, session_id)?;
    super::session::touch(tx, ctx, session_id)?;
    super::reach::heartbeat(tx, session_id, ctx.now)?;
    if super::resume::awaits_person(&*tx, session_id)? {
        return Ok(Vec::new());
    }
    let events = tx.events(&EventQuery { inbox_for: Some(session_id.to_string()), ..Default::default() })?;
    let mut out = Vec::new();
    let mut stale = Vec::new();
    for e in events {
        if e.kind == ty::CAPACITY_FREED && super::queue::notice_stale(&*tx, ctx.now, e.subject.as_deref())? {
            stale.push(e.seq);
            continue;
        }
        let mut e = e;
        if matches!(e.kind.as_str(), ty::MSG_RECEIVED | ty::MSG_CHASED) {
            // The session's own words never wake it: its reply to its finished subagent stays the
            // subagent's, to read once resumed, with no "resume it" prompt.
            if own_words(&e, session_id) {
                continue;
            }
            // Mail for a subagent that finished before reading it is the session's own mail now: it wakes the
            // session as a message (the prompt hook shows it), never as a resume prompt.
            if let Some(agent) = e.data.get("to_agent").and_then(Value::as_str).map(str::to_string)
                && !tx.run_by_agent(&agent)?.is_some_and(|run| run.exec_state.is_live())
                && let Some(data) = e.data.as_object_mut()
            {
                data.remove("to_agent");
                data.insert("for_agent".into(), agent.into());
            }
        }
        let decision = match &e.decision_id {
            Some(d) => tx.decision(d)?,
            None => None,
        };
        // News about a decision this session has closed since is stale: no "owner acted" turn for it.
        if let Some(d) = &decision
            && e.kind.starts_with("decision.")
            && closed_by(&*tx, d, session_id, e.seq)?
        {
            stale.push(e.seq);
            continue;
        }
        let what = decision.as_ref().map(|d| d.what.clone()).unwrap_or_default();
        let stopped_agent = stopped_agent(&*tx, &e, decision.as_ref())?;
        let quiet = e.kind == ty::MSG_RECEIVED && !super::msg::starts_turn(&e);
        out.push(InboxItem {
            seq: e.seq,
            ts: e.ts,
            text: text(&e, &what),
            kind: e.kind,
            actor_id: e.actor_id,
            work_id: e.work_id,
            decision_id: e.decision_id,
            data: e.data,
            stopped_agent,
            quiet,
        });
    }
    if !stale.is_empty() {
        tx.set_delivered(&stale, session_id, ctx.now)?;
    }
    Ok(out)
}

/// Whether `session` closed (done or dropped) decision `d` after inbox item `seq`.
fn closed_by(r: &dyn crate::store::Reader, d: &Decision, session: &str, seq: i64) -> Result<bool> {
    if !matches!(d.state, DecisionState::Done | DecisionState::Dropped) {
        return Ok(false);
    }
    let closes = r.events(&EventQuery {
        kinds: vec![ty::DECISION_DONE.to_string(), ty::DECISION_DROPPED.to_string()],
        decision_id: Some(d.id.clone()),
        session_id: Some(session.to_string()),
        after_seq: Some(seq),
        limit: Some(1),
        ..Default::default()
    })?;
    Ok(!closes.is_empty())
}

/// A room item the session's main agent sent itself: never a reason to wake it.
fn own_words(e: &Event, session: &str) -> bool {
    e.data.get("from_session").and_then(Value::as_str) == Some(session)
        && e.data.get("from_agent").is_none_or(Value::is_null)
}

/// The subagent an item is for (the answer to its question), when it isn't running. Room mail for a stopped
/// subagent is the session's own by now (`list`), so only a decision's answer names one.
fn stopped_agent(r: &dyn crate::store::Reader, e: &Event, decision: Option<&Decision>) -> Result<Option<String>> {
    let agent = match e.data.get("to_agent").and_then(Value::as_str) {
        Some(a) => Some(a.to_string()),
        None => match decision.and_then(|d| d.run_id.as_deref()) {
            Some(run) => r.run(run)?.filter(|run| run.kind != RunKind::Session).and_then(|run| run.agent_id),
            None => None,
        },
    };
    let Some(agent) = agent else { return Ok(None) };
    let live = r.run_by_agent(&agent)?.is_some_and(|run| run.exec_state.is_live());
    Ok((!live).then_some(agent))
}

fn text(e: &Event, what: &str) -> String {
    let s = |k: &str| e.data.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let who = &e.actor_id;
    let work = e.work_id.as_deref().unwrap_or("?");
    let d = e.decision_id.as_deref().unwrap_or("?");
    match e.kind.as_str() {
        ty::DECISION_ANSWERED => format!("{d} answered by {who}: {} ({what})", s("answer")),
        ty::DECISION_SHARED => format!("{d}, the question you also asked, is answered: {} ({what})", s("answer")),
        ty::DECISION_DONE => format!("{d} marked done by {who} ({what})"),
        ty::DECISION_DROPPED => format!("{d} dropped by {who} ({what})"),
        ty::WORK_CREATED => format!("{who} created {work}: {}", s("title")),
        ty::WORK_COMMENTED => format!("{who} commented on {work}: {}", s("excerpt")),
        ty::WORK_MOVED => format!("{who} moved {work} from {} to {}", s("from"), s("to")),
        ty::WORK_EDITED => {
            let fields: Vec<&str> = e
                .data
                .get("fields")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            format!("{who} edited {work} ({})", fields.join(", "))
        }
        ty::WORK_BLOCKED => format!("{who} blocked {work}: {}", s("reason")),
        ty::WORK_CANCELLED => format!("{who} cancelled {work}: {}", s("reason")),
        ty::CAPACITY_FREED => {
            let what = e.data.get("headline").and_then(Value::as_str).map(|h| format!(" ({h})")).unwrap_or_default();
            format!("A builder slot is free and your queued start is next: {work}{what}. Spawn that builder again now.")
        }
        ty::RUN_ENDED if e.data.get("left_queue").is_some() => {
            let what = e.data.get("headline").and_then(Value::as_str).map(|h| format!(" ({h})")).unwrap_or_default();
            format!(
                "Your queued builder start for {work}{what} {}. Spawn it again if it is still wanted.",
                s("summary")
            )
        }
        ty::WORK_PLANNED => format!("{who} planned {work} for {} (was {})", s("to"), s("from")),
        ty::WORK_HANDOFF => format!("{who} edited the handoff on {work}: `loom work handoff {work}`"),
        ty::MSG_RECEIVED => super::msg::line(&super::msg::incoming(e)),
        ty::MSG_CHASED => s("text"),
        ty::WAIT_FIRE => {
            format!("{} fired: {}. `loom wait show {0}` has what you said you would do next", s("wait"), s("detail"))
        }
        ty::WAIT_TIMEOUT => format!("{} reached its deadline first: `loom wait show {0}`", s("wait")),
        other => format!("{other} by {who}"),
    }
}

/// An agent reads and acks only its own session's inbox and brief (messages in them may be that session's desk
/// words); the owner may read any (r5 S13).
pub fn own(ctx: &Ctx, session_id: &str) -> Result<()> {
    if ctx.actor.kind == ActorKind::Agent && ctx.session_id.as_deref() != Some(session_id) {
        return Err(crate::error::Error::refused(format!(
            "an inbox and a brief are their own session's: you are {}, not {session_id}",
            ctx.session_id.as_deref().unwrap_or("no session")
        )));
    }
    Ok(())
}

pub fn ack(tx: &mut dyn Tx, ctx: &Ctx, session_id: &str, seqs: &[i64]) -> Result<InboxAck> {
    own(ctx, session_id)?;
    Ok(InboxAck { acked: tx.set_delivered(seqs, session_id, ctx.now)? })
}

/// A restart keeps this long to come back for its answers before another session adopts them.
const RETURNS_WITHIN: Duration = Duration::from_secs(24 * 3600);

/// Hands `session_id` the owner's answers and news for the ended sessions with its name, wherever they wait.
pub fn inherit(tx: &mut dyn Tx, ctx: &Ctx, session_id: &str) -> Result<()> {
    let past = super::session::predecessors(&*tx, ctx.now, session_id)?;
    if past.is_empty() {
        return Ok(());
    }
    let is_past = |s: Option<&String>| s.is_some_and(|s| past.contains(s));
    for e in tx.events(&EventQuery { undelivered: true, ..Default::default() })? {
        if e.kind == ty::MSG_RECEIVED || e.to_session.as_deref() == Some(session_id) {
            continue;
        }
        let asked = match e.decision_id.as_deref().filter(|_| e.kind.starts_with("decision.")) {
            Some(d) => tx.decision(d)?.and_then(|d| d.asked_by_session),
            None => None,
        };
        if is_past(e.to_session.as_ref()) || is_past(asked.as_ref()) {
            tx.set_inbox_target(e.seq, session_id)?;
        }
    }
    Ok(())
}

/// Whether an answer waits for its asker: a named session seen within `RETURNS_WITHIN` may restart under its name.
fn awaits_restart(ctx: &Ctx, e: &Event, s: &Session) -> bool {
    e.kind.starts_with("decision.") && s.name.is_some() && s.last_seen_at >= ctx.now.minus(RETURNS_WITHIN)
}

/// Retargets undelivered items whose session ended, went silent for `runs.lost_after`, or was never set; an answer
/// to a named session's question waits `RETURNS_WITHIN` for it first.
pub fn adopt(tx: &mut dyn Tx, ctx: &Ctx, session_id: &str) -> Result<InboxAdopt> {
    let quiet = Quiet::of(ctx)?;
    let pending = tx.events(&EventQuery { undelivered: true, ..Default::default() })?;
    let mut adopted = Vec::new();
    for e in pending.into_iter().filter(|e| e.kind != ty::MSG_RECEIVED) {
        let dead = match e.to_session.as_deref() {
            None => true,
            Some(s) if s == session_id => false,
            Some(s) => tx.session(s)?.is_none_or(|s| {
                (s.ended_at.is_some() || quiet.holds(ctx.now, s.last_seen_at)) && !awaits_restart(ctx, &e, &s)
            }),
        };
        if dead {
            tx.set_inbox_target(e.seq, session_id)?;
            adopted.push(e.seq);
        }
    }
    Ok(InboxAdopt { session_id: session_id.to_string(), adopted })
}
