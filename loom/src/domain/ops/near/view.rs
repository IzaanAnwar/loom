//! What the room map reads: the room with its desks, the ties, the floor's lots, and a feed of what happened.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::msg::{self, Kind, Member};
use super::super::{Ctx, cards, room};
use super::affinity::Sources;
use super::place::Spot;
use super::{Away, Desk, Layout, Swapped, layout};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::mask;
use crate::domain::model::Event;
use crate::domain::runtime::Runtime;
use crate::error::Result;
use crate::store::{EventQuery, Reader};

/// A message's words in the feed: enough for a speech bubble.
const BUBBLE_CHARS: usize = 80;
/// The most events one feed read returns.
pub const EVENTS_MAX: usize = 500;

/// What ties two sessions, as `room near` lists it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    pub a: String,
    pub b: String,
    /// The tie, 0 to 1: 1 − e^(−score/8).
    pub w: f64,
    pub score: f64,
    pub sources: Sources,
}

/// `loom room near`: each desk and who it hears first, and every tied pair, the strongest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Near {
    pub desks: Vec<NearDesk>,
    pub pairs: Vec<Pair>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NearDesk {
    pub handle: String,
    pub desk: Desk,
    pub hears_first: Vec<String>,
}

pub fn near(r: &dyn Reader, ctx: &Ctx) -> Result<Near> {
    let lay = layout(r, ctx)?;
    let desks = lay
        .seats
        .iter()
        .map(|s| NearDesk {
            handle: s.handle.clone(),
            desk: s.desk(),
            hears_first: lay.hearing_order(&s.handle).into_iter().map(|o| o.handle.clone()).collect(),
        })
        .collect();
    Ok(Near { desks, pairs: lay.pairs() })
}

/// A desk spot on the floor and who sits there.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SpotView {
    pub x: f64,
    pub z: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_by: Option<String>,
}

/// `loom room desk spots`: the lots of the floor's grid for this room, row by row, and who is on each.
pub fn spots(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<SpotView>> {
    Ok(spots_of(&layout(r, ctx)?))
}

fn spots_of(lay: &Layout) -> Vec<SpotView> {
    let taken = |s: Spot| lay.on_lot(s).map(|(h, _)| h.to_string());
    lay.spots.iter().map(|s| SpotView { x: s.x, z: s.z, taken_by: taken(*s) }).collect()
}

/// `room who` for the map: each member's runtime and action in plain words, each session's desk and the room
/// mates it hears first.
pub fn map(r: &dyn Reader, ctx: &Ctx) -> Result<room::Room> {
    map_with(r, ctx, &layout_or_none(r, ctx))
}

/// The layout, or a room with no desks when the map can't be read: the room's directory never depends on it.
fn layout_or_none(r: &dyn Reader, ctx: &Ctx) -> Layout {
    layout(r, ctx).unwrap_or_else(|e| {
        crate::errln!("loom: room map: {}; the room shows without desks", e.message);
        super::empty()
    })
}

fn map_with(r: &dyn Reader, ctx: &Ctx, lay: &Layout) -> Result<room::Room> {
    let mut room = room::who(r, ctx, false)?;
    let cards = cards::cards_of(r, ctx, &room)?;
    let mut runtimes: BTreeMap<String, Option<String>> = BTreeMap::new();
    for m in &mut room.members {
        if !runtimes.contains_key(&m.session_id) {
            runtimes.insert(m.session_id.clone(), runtime(r, &m.session_id)?);
        }
        m.runtime = runtimes[&m.session_id].clone();
        let card = cards.iter().find(|c| c.session_id == m.session_id);
        let words = match m.parent {
            None => card.map(|c| (c.doing.clone(), c.action_at)),
            Some(_) => {
                card.and_then(|c| c.subs.iter().find(|s| s.handle == m.handle)).map(|s| (s.doing.clone(), s.action_at))
            }
        };
        if let Some((action, at)) = words {
            m.action = Some(action);
            m.action_at = at;
        }
        if m.parent.is_none()
            && let Some(seat) = lay.seat_of_session(&m.session_id)
        {
            m.desk = Some(seat.desk());
            m.near = lay.hearing_order(&seat.handle).into_iter().map(|s| s.handle.clone()).collect();
        }
    }
    // A session carries its subagents' questions for the owner too: only the lead walks to the owner's door.
    let asks = room::owner_asks_by_session(&room);
    for m in room.members.iter_mut().filter(|m| m.parent.is_none()) {
        m.needs_you = asks.get(&m.session_id).map(|ids| ids.len()).filter(|n| *n > 0);
    }
    Ok(room)
}

/// The runtime a session's newest recorded process ran under.
fn runtime(r: &dyn Reader, session: &str) -> Result<Option<String>> {
    let q = EventQuery {
        session_id: Some(session.to_string()),
        kinds: vec![ty::SESSION_PROCESS.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.pop().and_then(|e| {
        ["runtime", "comm"]
            .iter()
            .find_map(|k| e.data.get(*k).and_then(Value::as_str).and_then(Runtime::by_process))
            .map(|rt| rt.process.to_string())
    }))
}

/// The app's first read of the map: the room as `map` reads it, the floor's lots, away pins and the ties.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(flatten)]
    pub room: room::Room,
    pub spots: Vec<SpotView>,
    /// Pinned desks of sessions not in the room: their lots stay taken.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub away: Vec<Away>,
    pub pairs: Vec<Pair>,
    /// The newest event seq: the feed's first `since_seq`.
    pub seq: i64,
    /// The owner's id, as a message to the owner names it in the feed's `to`.
    pub owner: String,
}

pub fn snapshot(r: &dyn Reader, ctx: &Ctx) -> Result<Snapshot> {
    let seq = r.last_seq()?;
    let lay = layout_or_none(r, ctx);
    let room = map_with(r, ctx, &lay)?;
    Ok(Snapshot { room, spots: spots_of(&lay), away: lay.away.clone(), pairs: lay.pairs(), seq, owner: ctx.cfg.me.id.clone() })
}

/// What happened in the room after a seq, for the map to act out, and each session's turn state now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    pub events: Vec<RoomEvent>,
    /// The seq to read after next time.
    pub next_seq: i64,
    /// `since_seq` was past the newest event (another or a rebuilt database): read the snapshot again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
    pub presence: Vec<Presence>,
}

/// One thing that happened: a message sent, a session or subagent arriving or leaving, a desk moved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomEvent {
    pub seq: i64,
    pub at: Ts,
    /// The event's type: `msg.sent`, `run.started`, `run.ended`, `run.lost`, `session.started`, `session.ended`,
    /// `session.named`, `room.desk_placed`, `room.desk_pinned`, `room.desk_unpinned`, or `needs_you` when a
    /// decision for the owner is asked, joined, answered or closed (`id` the decision).
    pub kind: String,
    /// The member it is about: a message's sender, the subagent or session that came or went, the desk's handle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
    /// A message's audience as sent (`Kai`, `all`, `repo:NAME`, the owner).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// A message's `M-n`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub msg_kind: Option<Kind>,
    /// A message's first words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<Desk>,
    /// A pin's other desk: the one already on the lot, moved to the pinned desk's old lot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swapped: Option<Swapped>,
    /// Why a desk changed: `new`, `nearer` (loom placed it), `lapsed` (an away pin ended).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// A session's turn state, as `room who` says it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Presence {
    pub handle: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Ts>,
}

/// The feed's kind for a change in what waits on the owner: a decision asked, joined, answered or closed.
pub const NEEDS_YOU: &str = "needs_you";

/// Decision events that open, join or settle a question for the owner.
const NEEDS_YOU_KINDS: [&str; 7] = [
    ty::DECISION_ASKED,
    ty::DECISION_JOINED,
    ty::DECISION_WAITING,
    ty::DECISION_ANSWERED,
    ty::DECISION_AUTO,
    ty::DECISION_DONE,
    ty::DECISION_DROPPED,
];

const FEED_KINDS: [&str; 17] = [
    ty::MSG_SENT,
    ty::RUN_STARTED,
    ty::RUN_ENDED,
    ty::RUN_LOST,
    ty::SESSION_STARTED,
    ty::SESSION_ENDED,
    ty::SESSION_NAMED,
    ty::ROOM_DESK_PLACED,
    ty::ROOM_DESK_PINNED,
    ty::ROOM_DESK_UNPINNED,
    ty::DECISION_ASKED,
    ty::DECISION_JOINED,
    ty::DECISION_WAITING,
    ty::DECISION_ANSWERED,
    ty::DECISION_AUTO,
    ty::DECISION_DONE,
    ty::DECISION_DROPPED,
];

/// The room's events after `since_seq`, oldest first, at most `limit` (`EVENTS_MAX`).
pub fn events(r: &dyn Reader, ctx: &Ctx, since_seq: i64, limit: usize) -> Result<Feed> {
    let limit = limit.clamp(1, EVENTS_MAX);
    let page = r.events(&EventQuery {
        kinds: FEED_KINDS.iter().map(|k| k.to_string()).collect(),
        after_seq: Some(since_seq),
        limit: Some(limit),
        ..Default::default()
    })?;
    let mut events = Vec::new();
    for e in &page {
        events.push(room_event(r, e)?);
    }
    // A full page ends at its last event; a short one read everything, so the next read starts at the newest.
    let newest = r.last_seq()?;
    let next_seq = if page.len() == limit { page.last().map_or(since_seq, |e| e.seq) } else { newest };
    let reset = since_seq > newest;
    let presence = super::present(r, ctx)?
        .into_iter()
        .map(|(s, handle, status)| {
            let since = room::presence(r, &s.id)?.map(|(_, t)| t);
            Ok(Presence { handle, status, since })
        })
        .collect::<Result<_>>()?;
    Ok(Feed { events, next_seq, reset, presence })
}

fn room_event(r: &dyn Reader, e: &Event) -> Result<RoomEvent> {
    let text = |k: &str| e.data.get(k).and_then(Value::as_str).map(str::to_string);
    let mut out = RoomEvent {
        seq: e.seq,
        at: e.ts,
        kind: e.kind.clone(),
        who: None,
        to: None,
        id: None,
        msg_kind: None,
        text: None,
        desk: None,
        swapped: None,
        why: None,
    };
    match e.kind.as_str() {
        ty::MSG_SENT => {
            out.who = match msg::sender(e) {
                Some(m) => Some(msg::handle(r, &m)?),
                None => text("from_handle").or_else(|| text("from_name")).or(Some(e.actor_id.clone())),
            };
            out.to = text("to");
            out.id = Some(format!("M-{}", e.seq));
            out.msg_kind = Some(Kind::of(e.data.get("kind")));
            out.text = text("text").map(|t| bubble(&t));
        }
        ty::RUN_STARTED | ty::RUN_ENDED | ty::RUN_LOST => {
            let run = match &e.run_id {
                Some(id) => r.run(id)?,
                None => None,
            };
            out.who = match run.and_then(|run| Some((run.session_id?, run.agent_id))) {
                Some((session, agent)) => Some(msg::handle(r, &Member { session, agent })?),
                None => None,
            };
        }
        k if NEEDS_YOU_KINDS.contains(&k) => {
            // A cue to read the snapshot again, never a count: `who` is the session whose hand may change.
            out.kind = NEEDS_YOU.into();
            out.id = e.decision_id.clone();
            let session = match (k, &e.decision_id) {
                (ty::DECISION_JOINED | ty::DECISION_WAITING, _) => e.session_id.clone(),
                (_, Some(id)) => r.decision(id)?.and_then(|d| d.asked_by_session),
                (_, None) => None,
            };
            out.who = match session {
                Some(s) => Some(msg::handle(r, &Member::main(&s))?),
                None => None,
            };
        }
        ty::SESSION_STARTED | ty::SESSION_ENDED | ty::SESSION_NAMED => {
            out.who = match &e.session_id {
                Some(s) => Some(msg::handle(r, &Member::main(s))?),
                None => None,
            };
        }
        ty::ROOM_DESK_PLACED | ty::ROOM_DESK_UNPINNED => {
            out.who = e.subject.clone();
            out.desk = desk_of(e, false);
            out.why = text("why");
        }
        ty::ROOM_DESK_PINNED => {
            out.who = e.subject.clone();
            out.desk = desk_of(e, true);
            out.swapped = e.data.get("swapped").and_then(|v| serde_json::from_value(v.clone()).ok());
        }
        _ => {}
    }
    Ok(out)
}

fn desk_of(e: &Event, pinned: bool) -> Option<Desk> {
    let num = |k: &str| e.data.get(k).and_then(Value::as_f64);
    Some(Desk { x: num("x")?, z: num("z")?, pinned })
}

/// A message's words for a speech bubble: likely secrets withheld, one line, clipped.
fn bubble(text: &str) -> String {
    let line = mask::withhold_lines(text).split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > BUBBLE_CHARS {
        format!("{}…", line.chars().take(BUBBLE_CHARS).collect::<String>())
    } else {
        line
    }
}
