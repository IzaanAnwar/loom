//! What nearness changes in the room: the order inside a delivered batch, and who a `--near` question reaches.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use serde_json::Value;

use super::super::msg::{self, Kind, Member, Message};
use super::super::{Ctx, request};
use super::{Layout, Seated, even, layout};
use crate::domain::model::Event;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

/// The longest reply chain followed to its first message.
const CHAIN_MAX: usize = 32;
const NEXT_NEAREST: &str = "no answer in time: asking the next nearest";

/// The oldest `max` of `unread`, in the order `me` hears them, and how many wait: nearness never keeps one out.
pub fn window(r: &dyn Reader, ctx: &Ctx, me: &Member, mut unread: Vec<Message>, max: usize) -> (Vec<Message>, usize) {
    unread.sort_by_key(sent_seq);
    let more = unread.len().saturating_sub(max);
    unread.truncate(max);
    (in_order(r, ctx, me, unread), more)
}

/// `batch` in hearing order, or in the order sent when the map can't be read: the map never stops the mail.
pub fn in_order(r: &dyn Reader, ctx: &Ctx, me: &Member, mut batch: Vec<Message>) -> Vec<Message> {
    batch.sort_by_key(sent_seq);
    match ordered(r, ctx, me, batch.clone()) {
        Ok(out) => out,
        Err(e) => {
            crate::errln!("loom: room map: {}; messages go in the order sent", e.message);
            batch
        }
    }
}

/// `batch` in the order `me` hears it, by thread, each thread in the order sent: threads with a direct request
/// or handoff to it first, then the one with the nearest sender (the owner before any desk, loom's notices and
/// teammates after them).
pub fn ordered(r: &dyn Reader, ctx: &Ctx, me: &Member, batch: Vec<Message>) -> Result<Vec<Message>> {
    if batch.len() < 2 {
        return Ok(batch);
    }
    let lay = layout(r, ctx)?;
    let mut threads: Vec<(String, Vec<Message>)> = Vec::new();
    for m in batch {
        let key = thread_of(r, &m);
        match threads.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(m),
            None => threads.push((key, vec![m])),
        }
    }
    let mine = lay.seat_of_session(&me.session);
    let rank = |list: &[Message]| {
        let asks = list.iter().any(direct);
        let heard = if asks { None } else { list.iter().map(|m| hearing_rank(ctx, &lay, mine, m)).min() };
        (!asks, heard, sent_seq(&list[0]))
    };
    for (_, list) in &mut threads {
        list.sort_by_key(sent_seq);
    }
    threads.sort_by_cached_key(|(_, list)| rank(list));
    Ok(threads.into_iter().flat_map(|(_, list)| list).collect())
}

/// A request or hand-over to this member by name, not to everyone, a repo or an item.
fn direct(m: &Message) -> bool {
    matches!(m.kind, Kind::Request | Kind::Handoff) && !msg::is_broadcast(m) && !m.to.starts_with("work:")
}

/// The number in `M-n`: the order messages were sent in.
fn sent_seq(m: &Message) -> i64 {
    m.id.strip_prefix("M-").and_then(|n| n.parse().ok()).unwrap_or(i64::MAX)
}

/// How soon a message's sender is heard: (who it is from, distance, tie), lowest first.
fn hearing_rank(ctx: &Ctx, lay: &Layout, mine: Option<&Seated>, m: &Message) -> (u8, i64, Reverse<i64>) {
    let from = m.from_session.as_deref().and_then(|s| lay.seat_of_session(s));
    match (from, mine) {
        _ if m.from_session.is_none() && msg::names_owner(ctx.cfg, &m.from_actor) => (0, 0, Reverse(0)),
        (Some(f), Some(me)) => {
            let w = (lay.w(&me.handle, &f.handle) * 1000.0).round() as i64;
            (1, even(lay.distance(me, f)), Reverse(w))
        }
        (Some(_), None) => (1, 0, Reverse(0)),
        (None, _) => (2, 0, Reverse(0)),
    }
}

/// The thread a message is in: the first message of its reply chain, by that message's item when it has one, so
/// a reply never leaves its question's thread.
fn thread_of(r: &dyn Reader, m: &Message) -> String {
    let mut root = m.id.clone();
    let mut work = m.work.clone();
    let mut parent = m.reply_to.clone();
    for _ in 0..CHAIN_MAX {
        let Some(p) = parent else { break };
        let Ok(e) = msg::original(r, &p) else { break };
        work = e.work_id.clone();
        root = p;
        parent = e.data.get("reply_to").and_then(Value::as_str).map(str::to_string);
    }
    match work {
        Some(w) => format!("work:{w}"),
        None => root,
    }
}

/// The session a `--near` question from the caller goes to: the nearest live one, idle before busy.
pub fn nearest_for(r: &dyn Reader, ctx: &Ctx) -> Result<Seated> {
    let me =
        msg::me(r, ctx)?.ok_or_else(|| Error::usage("`--near` asks from a session: who is near is where it sits"))?;
    let lay = layout(r, ctx)?;
    let seat =
        lay.seat_of_session(&me.session).ok_or_else(|| Error::usage("this session has no desk in the room yet"))?;
    lay.nearest(&seat.handle, &BTreeSet::new())
        .cloned()
        .ok_or_else(|| Error::usage("no other live session sits in the room: name one with --to"))
}

/// Whether a request was asked `--near`.
pub fn near_ask(e: &Event) -> bool {
    e.data.get("detail").and_then(|d| d.get("near")).and_then(Value::as_bool) == Some(true)
}

/// Sends an unanswered `--near` question on to the next nearest live session it hasn't reached, never back to its
/// asker (`room reroute`). None when it wasn't asked `--near` or nobody is left.
pub fn outward(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Option<request::Rerouted>> {
    let orig = msg::original(&*tx, id)?;
    if !near_ask(&orig) {
        return Ok(None);
    }
    let Some(asker) = msg::sender(&orig) else { return Ok(None) };
    let lay = layout(&*tx, ctx)?;
    let Some(me) = lay.seat_of_session(&asker.session) else { return Ok(None) };
    let asked = reached_along(&*tx, &orig)?;
    let Some(next) = lay.nearest(&me.handle, &asked).cloned() else { return Ok(None) };
    Ok(Some(request::reroute(tx, ctx, id, &next.session_id, Some(NEXT_NEAREST))?))
}

/// Every session a question reached, back along the reroutes that led to it.
fn reached_along(r: &dyn Reader, last: &Event) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    let mut at = Some(last.clone());
    for _ in 0..CHAIN_MAX {
        let Some(e) = at else { break };
        let reached =
            e.data.get("recipients").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        out.extend(reached.map(|k| k.split_once('/').map_or(k, |(s, _)| s).to_string()));
        let from = e.data.get("detail").and_then(|d| d.get("rerouted_from")).and_then(Value::as_str);
        at = from.and_then(|id| msg::original(r, id).ok());
    }
    Ok(out)
}
