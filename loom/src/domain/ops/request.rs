//! A request's life: `open` until someone it reached accepts it, says it is running, or answers it
//! (`done`); its asker can cancel it or send it to someone else instead (`cancelled`). Each step is a reply to the
//! request (`detail.status`), so the thread, `room show` and the asker's hooks see it like any answer, and the
//! reminders (`room::chase`) stop once it is accepted. A plain reply from anyone but the asker is `done`; the
//! asker's own follow-up without a status changes nothing.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::msg::{self, Kind, Member, Message, Post, Sent};
use super::{Ctx, room};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Open,
    Accepted,
    Running,
    Done,
    Cancelled,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Open => "open",
            Status::Accepted => "accepted",
            Status::Running => "running",
            Status::Done => "done",
            Status::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Status> {
        [Status::Open, Status::Accepted, Status::Running, Status::Done, Status::Cancelled]
            .into_iter()
            .find(|x| x.as_str().eq_ignore_ascii_case(s.trim()))
    }

    /// Done or cancelled: nobody waits on it any more.
    pub fn is_final(self) -> bool {
        matches!(self, Status::Done | Status::Cancelled)
    }
}

/// The status a reply's `detail` names, if any.
pub fn named(detail: Option<&Value>) -> Option<Status> {
    detail?.get("status")?.as_str().and_then(Status::parse)
}

/// What one reply does to its request's status: the status it names; else `done` when anyone but the asker
/// answered (an ack too); the asker's own follow-up without a status changes nothing.
pub fn of_reply(asker: Option<&Member>, reply: &Event) -> Option<Status> {
    if let Some(s) = named(reply.data.get("detail")) {
        return Some(s);
    }
    let from = msg::sender(reply);
    if asker.is_some() && from.as_ref() == asker {
        return None;
    }
    Some(Status::Done)
}

/// A request's status from its replies, oldest first.
pub fn fold<'a>(asker: Option<&Member>, replies: impl IntoIterator<Item = &'a Event>) -> Status {
    replies.into_iter().filter_map(|r| of_reply(asker, r)).last().unwrap_or_default()
}

/// The status of request `orig` now.
pub fn status(r: &dyn Reader, orig: &Event) -> Result<Status> {
    let replies = room::replies_of(r, orig)?;
    Ok(fold(msg::sender(orig).as_ref(), &replies))
}

/// A reply that only says how a request is going (accepted, running): no answer to wait for.
pub fn is_progress(m: &Message) -> bool {
    matches!(named(m.detail.as_ref()), Some(Status::Accepted | Status::Running))
}

fn is_request(orig: &Event) -> bool {
    matches!(msg::Kind::of(orig.data.get("kind")), Kind::Request | Kind::Handoff)
}

fn need_open(r: &dyn Reader, orig: &Event, id: &str) -> Result<()> {
    if !is_request(orig) {
        return Err(Error::refused(format!("{id} is no request: only a request has a status")));
    }
    let now = status(r, orig)?;
    if now.is_final() {
        return Err(Error::refused(format!("{id} is already {}", now.as_str())));
    }
    Ok(())
}

/// `loom room accept|running|done M-n`: a member the request reached moves it on; its asker hears it as a reply.
/// A handoff is accepted with `room ack`, which moves its claims.
pub fn advance(tx: &mut dyn Tx, ctx: &Ctx, id: &str, to: Status, text: Option<&str>) -> Result<Sent> {
    if !matches!(to, Status::Accepted | Status::Running | Status::Done) {
        return Err(Error::usage("a recipient moves a request to accepted, running or done"));
    }
    let orig = room::readable(&*tx, ctx, id, &mut super::desk::Memo::default())?;
    let id = format!("M-{}", orig.seq);
    let me = msg::me(&*tx, ctx)?.ok_or_else(|| Error::usage("from inside a session"))?;
    if msg::Kind::of(orig.data.get("kind")) == Kind::Handoff && to == Status::Accepted {
        return Err(Error::refused(format!(
            "{id} is a handoff: accept it with `loom room ack {id}`, which moves its claims"
        )));
    }
    if !room::addressed_to(&*tx, &orig, &me)? {
        return Err(Error::refused(format!("{id} wasn't addressed to you; only a member it reached moves it on")));
    }
    need_open(&*tx, &orig, &id)?;
    let text = text.map(str::trim).filter(|t| !t.is_empty()).unwrap_or(to.as_str()).to_string();
    let work = orig.data.get("work").and_then(Value::as_str).map(str::to_string);
    let p = Post {
        kind: Kind::Reply,
        text,
        reply_to: Some(id.clone()),
        work,
        detail: Some(json!({"status": to})),
        ..Default::default()
    };
    let sent = msg::post(tx, ctx, &p)?;
    msg::mark_seen(tx, ctx, &me, &[id])?;
    Ok(sent)
}

/// The asker (or the owner) of `orig`, or a refusal.
fn need_asker(r: &dyn Reader, ctx: &Ctx, orig: &Event, id: &str, verb: &str) -> Result<()> {
    let asker = msg::sender(orig);
    if ctx.is_human() || (asker.is_some() && asker == msg::me(r, ctx)?) {
        return Ok(());
    }
    Err(Error::refused(format!(
        "only {id}'s asker {verb}s it; to hand it on, tell its asker (`loom room reply --to {id}`)"
    )))
}

/// `loom room cancel M-n`: the asker withdraws its request; every member it reached is told (the reply goes to them).
pub fn cancel(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: Option<&str>) -> Result<Sent> {
    let orig = room::readable(&*tx, ctx, id, &mut super::desk::Memo::default())?;
    let id = format!("M-{}", orig.seq);
    need_asker(&*tx, ctx, &orig, &id, "cancel")?;
    need_open(&*tx, &orig, &id)?;
    let text = match why.map(str::trim).filter(|w| !w.is_empty()) {
        Some(w) => format!("cancelled: {w}"),
        None => "cancelled: no longer needed".to_string(),
    };
    follow_up(tx, ctx, &orig, &id, text, json!({"status": Status::Cancelled}))
}

/// What `loom room reroute` did: the old request cancelled (its receivers told), the new one sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rerouted {
    pub cancelled: Sent,
    pub asked: Sent,
}

/// `loom room reroute M-n --to T`: the asker sends its request to `T` instead, with the same text, item, deadline
/// and covering decision; the old one is cancelled, and whoever had it is told where it went.
pub fn reroute(tx: &mut dyn Tx, ctx: &Ctx, id: &str, to: &str, why: Option<&str>) -> Result<Rerouted> {
    let orig = room::readable(&*tx, ctx, id, &mut super::desk::Memo::default())?;
    let id = format!("M-{}", orig.seq);
    need_asker(&*tx, ctx, &orig, &id, "reroute")?;
    need_open(&*tx, &orig, &id)?;
    let s = |k: &str| orig.data.get(k).and_then(Value::as_str).map(str::to_string);
    let p = Post {
        kind: Kind::Request,
        to: Some(to.to_string()),
        text: s("text").unwrap_or_default(),
        work: s("work"),
        by: s("by").and_then(|b| b.parse().ok()),
        covered_by: s("covered_by"),
        // A `--near` question stays one: its next timeout moves it on again.
        detail: Some(match super::near::route::near_ask(&orig) {
            true => json!({"rerouted_from": id, "near": true}),
            false => json!({"rerouted_from": id}),
        }),
        ..Default::default()
    };
    let asked = msg::post(tx, ctx, &p)?;
    let reason = why.map(str::trim).filter(|w| !w.is_empty()).map(|w| format!(": {w}")).unwrap_or_default();
    let text = format!("rerouted to {} as {}{reason}; nothing more is needed from you", asked.to, asked.id);
    let cancelled =
        follow_up(tx, ctx, &orig, &id, text, json!({"status": Status::Cancelled, "rerouted_to": asked.id}))?;
    Ok(Rerouted { cancelled, asked })
}

/// The asker's reply to its own request: `msg::post` sends it to the members the request reached.
fn follow_up(tx: &mut dyn Tx, ctx: &Ctx, orig: &Event, id: &str, text: String, detail: Value) -> Result<Sent> {
    let work = orig.data.get("work").and_then(Value::as_str).map(str::to_string);
    let p = Post {
        kind: Kind::Reply,
        text,
        reply_to: Some(id.to_string()),
        work,
        detail: Some(detail),
        // The owner's cancel or reroute is the asker's follow-up too: it goes to whoever got it.
        follow_up: true,
        ..Default::default()
    };
    msg::post(tx, ctx, &p)
}

/// One request as `room inbox` lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub at: Ts,
    pub status: Status,
    pub kind: Kind,
    pub from: String,
    pub to: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<String>,
}

/// An owner decision the caller asked that has waited longer than `delivery.decision_stuck_after`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stuck {
    pub id: String,
    pub what: String,
    pub opened_at: Ts,
    /// "1h 20m".
    pub waiting: String,
}

/// `loom room inbox`: what the caller has to read and answer, what it waits on, and its questions to the owner that
/// are stuck. Nothing is marked read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomInbox {
    pub me: String,
    /// Unread messages, oldest first.
    pub unread: Vec<Message>,
    /// Requests to the caller that are not done or cancelled.
    pub owes: Vec<Request>,
    /// The caller's requests that are not done or cancelled.
    pub asked: Vec<Request>,
    /// The caller's owner decisions open past `delivery.decision_stuck_after`.
    pub stuck: Vec<Stuck>,
}

pub const STUCK_KEY: &str = "delivery.decision_stuck_after";

const TEXT_CHARS: usize = 160;

fn clipped(t: &str) -> String {
    let flat = t.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(TEXT_CHARS) {
        Some((i, _)) => format!("{}…", &flat[..i]),
        None => flat,
    }
}

/// Requests of the last week with their status, oldest first: (the request, its asker, its status).
pub fn recent(r: &dyn Reader, now: Ts) -> Result<Vec<(Event, Option<Member>, Status)>> {
    // Requests, hand-overs and replies only; the week's other messages say nothing about a request.
    let sent = r.events(&EventQuery {
        kinds: vec![ty::MSG_SENT.to_string()],
        since: Some(now.minus(msg::WAITS_FOR)),
        threaded: true,
        ..Default::default()
    })?;
    let mut replies: std::collections::BTreeMap<&str, Vec<&Event>> = Default::default();
    for e in &sent {
        if let Some(to) = e.data.get("reply_to").and_then(Value::as_str) {
            replies.entry(to).or_default().push(e);
        }
    }
    let mut out = Vec::new();
    for e in sent.iter().filter(|e| is_request(e)) {
        let id = format!("M-{}", e.seq);
        let asker = msg::sender(e);
        let status = fold(asker.as_ref(), replies.get(id.as_str()).into_iter().flatten().copied());
        out.push((e.clone(), asker, status));
    }
    Ok(out)
}

fn view(e: &Event, status: Status) -> Request {
    let m = msg::outgoing(e);
    Request {
        id: m.id,
        at: m.at,
        status,
        kind: m.kind,
        from: m.from_name.unwrap_or(m.from_actor),
        to: m.to,
        text: clipped(&m.text),
        work: m.work,
        by: m.by,
        covered_by: e.data.get("covered_by").and_then(Value::as_str).map(str::to_string),
    }
}

/// The caller's open owner decisions older than `delivery.decision_stuck_after`, oldest first: a main agent's are
/// those its session asked outside a subagent, a subagent's those its run asked.
pub fn stuck(r: &dyn Reader, ctx: &Ctx, m: &Member) -> Result<Vec<Stuck>> {
    let after = super::settings::duration(r, ctx.cfg, STUCK_KEY)?;
    let run = ctx.run_id.as_deref();
    let mut out = Vec::new();
    for d in r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })? {
        if matches!(d.kind, DecisionKind::Note) || d.asked_by_session.as_deref() != Some(m.session.as_str()) {
            continue;
        }
        let asked_by_run =
            d.run_id.as_deref().and_then(|id| r.run(id).ok().flatten()).filter(|x| x.kind != RunKind::Session);
        let mine = match &m.agent {
            Some(_) => d.run_id.as_deref() == run,
            None => asked_by_run.is_none(),
        };
        if mine && d.opened_at <= ctx.now.minus(after) {
            out.push(Stuck {
                waiting: super::cards::ago(ctx.now, d.opened_at).trim_end_matches(" ago").to_string(),
                id: d.id,
                what: clipped(&d.what),
                opened_at: d.opened_at,
            });
        }
    }
    out.sort_by(|a, b| a.opened_at.cmp(&b.opened_at));
    Ok(out)
}

pub fn inbox(r: &dyn Reader, ctx: &Ctx) -> Result<RoomInbox> {
    let me = msg::me(r, ctx)?.ok_or_else(|| Error::usage("`loom room inbox` runs inside a session"))?;
    let unread = msg::list_for(r, ctx.now, &me, false)?;
    let key = me.key();
    let (mut owes, mut asked) = (Vec::new(), Vec::new());
    for (e, asker, status) in recent(r, ctx.now)? {
        if status.is_final() {
            continue;
        }
        let reached = e
            .data
            .get("recipients")
            .and_then(Value::as_array)
            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some(key.as_str())));
        if asker.as_ref() == Some(&me) {
            asked.push(view(&e, status));
        } else if reached {
            owes.push(view(&e, status));
        }
    }
    Ok(RoomInbox { me: msg::handle(r, &me)?, unread, owes, asked, stuck: stuck(r, ctx, &me)? })
}
