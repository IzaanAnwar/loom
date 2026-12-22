//! The owner's desk: a private thread between the owner and each session, plus "everyone" (the owner's
//! words to every session). A thread is a read over the room's messages, never a store of its own: the owner's
//! messages to one session or to all, and what a session writes to the owner (`loom desk say`, or a reply to the
//! owner). The owner's unread count per thread is the room's read cursor for `desk:<thread>`.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::Value;

use super::msg::{self, Kind, Message, Post, Sent};
use super::{Ctx, channel, room, settings};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

/// The thread of the owner's words to every session.
pub const EVERYONE: &str = "all";
/// A desk thread's channel id: `desk:<session id>` or `desk:all`, for the read cursor and the board's path.
pub const PREFIX: &str = "desk:";
const PREVIEW: usize = 140;
/// Rows one desk page reads at most, and per query.
const SCAN_CAP: usize = 5000;
const BATCH: usize = 400;

fn str_of<'a>(e: &'a Event, k: &str) -> Option<&'a str> {
    e.data.get(k).and_then(Value::as_str)
}

fn from_owner(owner: &str, e: &Event) -> bool {
    e.session_id.is_none() && e.actor_id == owner
}

/// The desk thread a message is in, if any: the one it was posted to, a session's words to the owner, the owner's
/// words to one session or to all (messages from before LOOM-316 carry no `desk`), or its parent's thread for a reply.
pub fn thread_of(cfg: &Config, e: &Event, parents: &BTreeMap<String, String>) -> Option<String> {
    thread_by(&cfg.me.id, e, parents)
}

/// `thread_of` with the owner's actor id, for the store, which has no config.
pub fn thread_by(owner: &str, e: &Event, parents: &BTreeMap<String, String>) -> Option<String> {
    if let Some(d) = str_of(e, "desk") {
        return Some(d.to_string());
    }
    if let Some(d) = str_of(e, "reply_to").and_then(|p| parents.get(p)) {
        return Some(d.clone());
    }
    if e.data.get("to_owner").and_then(Value::as_bool) == Some(true) {
        return e.session_id.clone();
    }
    if !from_owner(owner, e) {
        return None;
    }
    let to = str_of(e, "to")?;
    if to == "all" {
        return Some(EVERYONE.to_string());
    }
    // An item's thread (`work:<ID>`) is the item's, never a desk thread, however many it reached.
    if to.starts_with("repo:") || to.starts_with(super::item_reach::PREFIX) {
        return None;
    }
    let sessions: BTreeSet<&str> = e
        .data
        .get("recipients")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|k| k.split('/').next().unwrap_or(k))
        .collect();
    match sessions.into_iter().collect::<Vec<_>>().as_slice() {
        [one] => Some(one.to_string()),
        _ => None,
    }
}

/// The desk threads of `sent` (oldest first), one per message id, replies following their parent.
fn threads_by_msg(cfg: &Config, sent: &[Event]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for e in sent {
        if let Some(d) = thread_of(cfg, e, &out) {
            out.insert(format!("M-{}", e.seq), d);
        }
    }
    out
}

/// One thread on the owner's desk.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Thread {
    /// `desk:<session id>` or `desk:all`.
    pub id: String,
    /// The session id, or `all`.
    pub desk: String,
    /// The session's name, or "Everyone".
    pub label: String,
    /// The session is live (always true for everyone).
    pub live: bool,
    /// Ended, or gone by `room who`'s rule (`room::gone`): the desk and the people pane fold it away.
    pub gone: bool,
    pub messages: usize,
    /// Messages to the owner after the owner's read cursor.
    pub unread: usize,
    /// The session's questions to the owner nobody answered yet: what a mention badge counts.
    pub open: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_at: Option<Ts>,
    /// The newest message, clipped, as one line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    pub last_from_owner: bool,
    /// The item the newest message is tied to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
}

fn one_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= PREVIEW {
        return flat;
    }
    format!("{}…", flat.chars().take(PREVIEW).collect::<String>().trim_end())
}

fn label_of(r: &dyn Reader, desk: &str) -> Result<String> {
    if desk == EVERYONE {
        return Ok("Everyone".to_string());
    }
    Ok(r.session(desk)?.map(|s| msg::session_label(&s)).unwrap_or_else(|| desk.chars().take(8).collect()))
}

fn read_upto(r: &dyn Reader, desk: &str) -> Result<i64> {
    Ok(r.meta(&format!("room.read.{PREFIX}{desk}"))?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// The owner's desk: everyone first, then threads with something unread or open, then by last message, then live
/// sessions nobody wrote with yet, so the owner can start one.
pub fn threads(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Thread>> {
    let sent = channel::window(r, ctx)?;
    let by_msg = threads_by_msg(ctx.cfg, &sent);
    let answered: BTreeSet<&str> = sent.iter().filter_map(|e| str_of(e, "reply_to")).collect();
    let seen: BTreeMap<String, Ts> = r.live_sessions()?.into_iter().map(|s| (s.id, s.last_seen_at)).collect();
    let live: BTreeSet<String> = seen.keys().cloned().collect();
    let mut by: BTreeMap<String, Thread> = BTreeMap::new();
    let mut cursors: BTreeMap<String, i64> = BTreeMap::new();
    for e in &sent {
        let id = format!("M-{}", e.seq);
        let Some(desk) = by_msg.get(&id) else { continue };
        if !by.contains_key(desk) {
            by.insert(desk.clone(), empty(r, desk, live.contains(desk) || desk == EVERYONE)?);
            cursors.insert(desk.clone(), read_upto(r, desk)?);
        }
        let t = by.get_mut(desk).expect("inserted above");
        let owners = from_owner(&ctx.cfg.me.id, e);
        t.messages += 1;
        t.last_at = Some(e.ts);
        t.last = str_of(e, "text").map(one_line);
        t.last_from_owner = owners;
        t.work = e.work_id.clone();
        if !owners && e.seq > cursors[desk] {
            t.unread += 1;
        }
        let request = msg::outgoing(e).kind == Kind::Request;
        if !owners && request && !answered.contains(id.as_str()) && live.contains(desk) {
            t.open += 1;
        }
    }
    for s in &live {
        if !by.contains_key(s) {
            by.insert(s.clone(), empty(r, s, true)?);
        }
    }
    let mut everyone = by.remove(EVERYONE).map_or_else(|| empty(r, EVERYONE, true), Ok)?;
    everyone.live = true;
    let mut rest: Vec<Thread> = by.into_values().collect();
    let asking: BTreeSet<String> = r
        .decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?
        .into_iter()
        .filter_map(|d| d.asked_by_session)
        .collect();
    for t in &mut rest {
        let waits = t.unread > 0 || t.open > 0 || asking.contains(&t.desk);
        t.gone = match seen.get(&t.desk) {
            Some(at) => room::gone(*at, ctx.now, waits),
            None => !waits,
        };
    }
    rest.sort_by(|a, b| {
        let busy = |t: &Thread| t.unread > 0 || t.open > 0;
        a.gone
            .cmp(&b.gone)
            .then(busy(b).cmp(&busy(a)))
            .then(b.last_at.cmp(&a.last_at))
            .then(b.live.cmp(&a.live))
            .then(a.label.cmp(&b.label))
    });
    let mut out = vec![everyone];
    out.extend(rest);
    Ok(out)
}

fn empty(r: &dyn Reader, desk: &str, live: bool) -> Result<Thread> {
    Ok(Thread {
        id: format!("{PREFIX}{desk}"),
        desk: desk.to_string(),
        label: label_of(r, desk)?,
        live,
        gone: false,
        messages: 0,
        unread: 0,
        open: 0,
        last_at: None,
        last: None,
        last_from_owner: false,
        work: None,
    })
}

/// One page of a desk thread: its messages in order, replies inline (a private thread reads as one conversation).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Page {
    pub id: String,
    pub desk: String,
    pub label: String,
    pub live: bool,
    /// Oldest first.
    pub messages: Vec<Message>,
    /// Pass as `before` for the page before this one; absent when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
    pub refs: BTreeMap<String, channel::Ref>,
    pub read_upto: i64,
}

/// `desk:<x>` or a bare session id, name or `all` as the thread it names.
pub fn parse(r: &dyn Reader, ctx: &Ctx, spec: &str) -> Result<String> {
    let bare = spec.strip_prefix(PREFIX).unwrap_or(spec).trim();
    if bare.is_empty() {
        return Err(Error::usage("a desk thread is `all` or a session"));
    }
    if bare.eq_ignore_ascii_case(EVERYONE) {
        return Ok(EVERYONE.to_string());
    }
    if r.session(bare)?.is_some() {
        return Ok(bare.to_string());
    }
    msg::resolve_session(r, ctx, bare)
}

pub fn stream(r: &dyn Reader, ctx: &Ctx, spec: &str, before: Option<i64>) -> Result<Page> {
    let desk = parse(r, ctx, spec)?;
    let page = settings::count(r, ctx.cfg, "room.page")?.clamp(1, 500) as usize;
    // Paged by seq over the whole log, not the room window, so older pages are there; each message is
    // classified on its own.
    let mut memo = Memo::default();
    let mut mine: Vec<Event> = Vec::new();
    let (mut cursor, mut scanned, mut dry) = (before, 0, false);
    while mine.len() <= page && scanned < SCAN_CAP {
        let batch = r.events(&EventQuery {
            kinds: vec![ty::MSG_SENT.to_string()],
            before_seq: cursor,
            newest_first: true,
            limit: Some(BATCH),
            ..Default::default()
        })?;
        scanned += batch.len();
        dry = batch.len() < BATCH;
        for e in batch {
            cursor = Some(e.seq);
            if classify(r, ctx.cfg, &e, &mut memo)?.as_deref() == Some(desk.as_str()) {
                mine.push(e);
                if mine.len() > page {
                    break;
                }
            }
        }
        if dry {
            break;
        }
    }
    // A full page continues before its oldest message; a scan that stopped at its cap before the log's start
    // continues where it stopped, even with nothing found yet, so older history stays reachable.
    let more = if mine.len() > page { Some(mine[page - 1].seq) } else { (!dry).then_some(cursor).flatten() };
    mine.truncate(page);
    mine.reverse();
    let messages: Vec<Message> = mine.iter().map(msg::outgoing).collect();
    let refs = channel::refs(r, messages.iter().map(|m| m.text.as_str()))?;
    let live = desk == EVERYONE || super::claim::session_live(r, &desk, ctx.now)?.is_some();
    Ok(Page {
        id: format!("{PREFIX}{desk}"),
        label: label_of(r, &desk)?,
        read_upto: read_upto(r, &desk)?,
        desk,
        live,
        messages,
        before: more,
        refs,
    })
}

/// The desk thread the owner's message to `to` (or in reply to `reply_to`) lands on, for the files sent with it:
/// the reply's thread, everyone, or the session it names; none for a repo or a mailbox.
pub fn target(r: &dyn Reader, ctx: &Ctx, to: Option<&str>, reply_to: Option<&str>) -> Result<Option<String>> {
    if let Some(id) = reply_to {
        let orig = msg::original(r, id)?;
        return classify(r, ctx.cfg, &orig, &mut Memo::default());
    }
    Ok(match to.map(str::trim) {
        Some(t) if t.eq_ignore_ascii_case(EVERYONE) => Some(EVERYONE.to_string()),
        Some(t) if t.starts_with("repo:") => None,
        Some(t) => match r.session(t)? {
            Some(s) => Some(s.id),
            None => msg::resolve_session(r, ctx, t).ok(),
        },
        None => None,
    })
}

/// `loom desk say`: a session writes to the owner's desk, privately, maybe about an item. Only an agent's session
/// has a desk thread; the owner writes from the board.
pub fn say(tx: &mut dyn Tx, ctx: &Ctx, text: &str, work: Option<&str>, files: Vec<msg::MsgFile>) -> Result<Sent> {
    let Some(session) = ctx.session_id.clone().filter(|_| ctx.actor.kind == ActorKind::Agent) else {
        return Err(Error::usage(
            "`loom desk say` is how a session writes to the owner's desk; the owner writes from the board's Room",
        ));
    };
    msg::post(
        tx,
        ctx,
        &Post {
            kind: Kind::Fyi,
            to: Some("owner".into()),
            text: text.to_string(),
            work: work.map(str::to_string),
            files,
            desk: Some(session),
            ..Default::default()
        },
    )
}

/// Desk threads already worked out, by `msg.sent` seq, so a stream classifies each message once.
pub type Memo = BTreeMap<i64, Option<String>>;
/// How far up a reply chain `classify` reads before it stops (a chain this deep is not a conversation).
const PARENTS_MAX: usize = 32;
/// The desk of a message whose ancestry can't be read to its end: no thread of anyone's, and never agents' talk.
pub const UNRESOLVED: &str = "?";

/// The desk thread a message is in, read on its own however old it is: a reply follows its parents, so one to a
/// private message is private too (a recent-ids set leaked older desk messages into All).
pub fn classify(r: &dyn Reader, cfg: &Config, e: &Event, memo: &mut Memo) -> Result<Option<String>> {
    classify_with(&cfg.me.id, e, memo, &mut |seq| r.event(seq))
}

/// `classify` with the owner's actor id and how to load a parent: the store classifies its rows this way, with
/// its own unfiltered reads.
pub fn classify_with(
    owner: &str,
    e: &Event,
    memo: &mut Memo,
    fetch: &mut dyn FnMut(i64) -> Result<Option<Event>>,
) -> Result<Option<String>> {
    if let Some(d) = memo.get(&e.seq) {
        return Ok(d.clone());
    }
    let mut chain = vec![e.clone()];
    let mut seen = BTreeSet::from([e.seq]);
    let mut known: BTreeMap<String, String> = BTreeMap::new();
    loop {
        let cur = chain.last().expect("the chain starts with the message");
        if str_of(cur, "desk").is_some() {
            break;
        }
        let Some(parent) = str_of(cur, "reply_to").map(str::to_string) else { break };
        // An ancestry that can't be read to its end (a parent missing or not a message, a cycle, a chain deeper
        // than the walk) fails closed: private, never public.
        let unresolved = |known: &mut BTreeMap<String, String>| known.insert(parent.clone(), UNRESOLVED.to_string());
        let Some(seq) = parent.strip_prefix("M-").and_then(|n| n.parse::<i64>().ok()) else {
            unresolved(&mut known);
            break;
        };
        if let Some(d) = memo.get(&seq) {
            if let Some(d) = d {
                known.insert(parent, d.clone());
            }
            break;
        }
        if chain.len() >= PARENTS_MAX || !seen.insert(seq) {
            unresolved(&mut known);
            break;
        }
        match fetch(seq)?.filter(|p| p.kind == ty::MSG_SENT) {
            Some(p) => chain.push(p),
            None => {
                unresolved(&mut known);
                break;
            }
        }
    }
    let mut out = None;
    for ev in chain.iter().rev() {
        out = thread_by(owner, ev, &known);
        memo.insert(ev.seq, out.clone());
        if let Some(d) = &out {
            known.insert(format!("M-{}", ev.seq), d.clone());
        }
    }
    Ok(out)
}

/// Whether the caller may read a message on desk thread `desk` (`None`: not private). The owner reads every thread,
/// a session its own and Everyone, and nobody one whose ancestry is unresolved.
pub fn visible(ctx: &Ctx, desk: Option<&str>) -> bool {
    visible_to(ctx.actor.kind == ActorKind::Agent, ctx.session_id.as_deref(), desk)
}

/// `visible` for a reader who is an agent in `session` (or not an agent).
pub fn visible_to(agent: bool, session: Option<&str>, desk: Option<&str>) -> bool {
    match desk {
        None => true,
        Some(UNRESOLVED) => false,
        Some(_) if !agent => true,
        Some(EVERYONE) => true,
        Some(d) => session == Some(d),
    }
}

/// The newest `msg.sent` seq, for a read cursor that marks everything.
pub fn newest_seq(r: &dyn Reader) -> Result<i64> {
    Ok(r.events(&EventQuery {
        kinds: vec![ty::MSG_SENT.to_string()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?
    .first()
    .map_or(0, |e| e.seq))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ev(seq: i64, actor: &str, session: Option<&str>, data: Value) -> Event {
        Event {
            seq,
            id: format!("e{seq}"),
            ts: "2026-11-10T10:00:00Z".parse().unwrap(),
            kind: ty::MSG_SENT.into(),
            actor_id: actor.into(),
            session_id: session.map(str::to_string),
            run_id: None,
            work_id: None,
            decision_id: None,
            subject: None,
            outcome: None,
            data,
            source: Source::Cli,
            notify: false,
            to_session: None,
            delivered_at: None,
            dedupe: None,
        }
    }

    #[test]
    fn a_message_is_in_the_desk_thread_of_its_session_its_parent_or_everyone() {
        let cfg = Config::parse(crate::config::TEST_CONFIG, "test").unwrap();
        let me = cfg.me.id.clone();
        let sent = [
            ev(1, &me, None, json!({"to": "Kaze", "recipients": ["s-1"]})),
            ev(2, "agent:main", Some("s-1"), json!({"to": me, "to_owner": true})),
            ev(3, "agent:main", Some("s-2"), json!({"to": "Kaze", "recipients": ["s-1"]})),
            ev(4, &me, None, json!({"to": "all", "recipients": ["s-1", "s-2"]})),
            ev(5, "agent:main", Some("s-2"), json!({"to": me, "reply_to": "M-4", "to_owner": true})),
            ev(6, &me, None, json!({"to": "repo:app", "recipients": ["s-1"]})),
            ev(7, &me, None, json!({"to": "Kaze/builder-1", "recipients": ["s-1/a1"]})),
            ev(8, "agent:main", Some("s-1"), json!({"to": "owner", "desk": "s-1", "to_owner": true})),
        ];
        let by = threads_by_msg(&cfg, &sent);
        let got: Vec<(i64, Option<&str>)> =
            sent.iter().map(|e| (e.seq, by.get(&format!("M-{}", e.seq)).map(String::as_str))).collect();
        assert_eq!(
            got,
            [
                (1, Some("s-1")),
                (2, Some("s-1")),
                (3, None),
                (4, Some("all")),
                (5, Some("all")),
                (6, None),
                (7, Some("s-1")),
                (8, Some("s-1")),
            ]
        );
    }
}
