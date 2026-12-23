//! What nearness changes in the room: the order a member reads its unread messages in, and who a `--near`
//! question reaches, then the next nearest when nobody answers in time.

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

/// `batch` in the order `me` hears it: direct requests to it first, then threads, the one with the nearest sender
/// first (the owner before any desk; loom's notices and teammates after them), each thread in the order it was sent.
pub fn ordered(r: &dyn Reader, ctx: &Ctx, me: &Member, batch: Vec<Message>) -> Result<Vec<Message>> {
    if batch.len() < 2 {
        return Ok(batch);
    }
    let lay = layout(r, ctx)?;
    let (mut out, rest): (Vec<Message>, Vec<Message>) = batch.into_iter().partition(direct);
    out.sort_by_key(sent_seq);
    let mut threads: Vec<(String, Vec<Message>)> = Vec::new();
    for m in rest {
        let key = thread_of(r, &m)?;
        match threads.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(m),
            None => threads.push((key, vec![m])),
        }
    }
    let mine = lay.seat_of_session(&me.session);
    let rank = |m: &Message| hearing_rank(ctx, &lay, mine, m);
    for (_, list) in &mut threads {
        list.sort_by_key(sent_seq);
    }
    threads.sort_by_key(|(_, list)| (list.iter().map(rank).min(), sent_seq(&list[0])));
    out.extend(threads.into_iter().flat_map(|(_, list)| list));
    Ok(out)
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

/// The thread a message is in: its item, else the first message of its reply chain.
fn thread_of(r: &dyn Reader, m: &Message) -> Result<String> {
    if let Some(w) = &m.work {
        return Ok(format!("work:{w}"));
    }
    let mut id = m.id.clone();
    let mut parent = m.reply_to.clone();
    for _ in 0..CHAIN_MAX {
        let Some(p) = parent else { break };
        let Ok(e) = msg::original(r, &p) else { break };
        if let Some(w) = e.work_id.as_deref() {
            return Ok(format!("work:{w}"));
        }
        id = p;
        parent = e.data.get("reply_to").and_then(Value::as_str).map(str::to_string);
    }
    Ok(id)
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
