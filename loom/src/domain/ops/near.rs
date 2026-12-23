//! The room map: where each session's desk is, and what nearness changes. Desks sit on the floor in metres; loom
//! seats sessions that work together near each other, and the owner can put a desk anywhere (a pin loom never
//! moves). Routing reads distances off the same desks the map draws, so what the owner drags is what routes.

pub mod affinity;
pub mod place;
pub mod route;
pub mod view;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use self::affinity::Sources;
use self::place::{Seating, Spot};
use super::{Ctx, emit, msg};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

/// Loom looks at the seating at most this often (the hook's tick).
const CHECK_EVERY: Duration = Duration::from_secs(60);
/// Loom moves desks at most this often.
const MOVE_EVERY: Duration = Duration::from_secs(10 * 60);
/// A move must cut the seating's cost by this share...
const MIN_DROP: f64 = 0.15;
/// ...and by this much (a quarter of a full tie brought one lot closer), so one message moves nobody.
const MIN_GAIN: f64 = 0.25;
/// The longest the app may hold the seating still (a drag, the pointer over the map).
const HOLD_MAX: Duration = Duration::from_secs(10 * 60);
/// Distances closer than this are equal.
const EVEN: f64 = 0.05;
/// How far from the room a pinned desk may go, in metres.
const FLOOR_LIMIT: f64 = 200.0;

const CHECKED_KEY: &str = "room.desks.checked_at";
const MOVED_KEY: &str = "room.desks.moved_at";
const HOLD_KEY: &str = "room.desks.hold_until";

/// A session's desk as `room who --json` shows it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Desk {
    pub x: f64,
    pub z: f64,
    pub pinned: bool,
}

/// A session in the room and its desk.
#[derive(Clone, Debug, PartialEq)]
pub struct Seated {
    pub handle: String,
    pub session_id: String,
    /// `busy`, `idle`, `live` (no turn seen) or `quiet`, as `room who` says.
    pub status: String,
    pub at: Spot,
    pub pinned: bool,
    /// Its desk is recorded; otherwise this is where loom would seat it now.
    pub stored: bool,
}

impl Seated {
    pub fn desk(&self) -> Desk {
        Desk { x: self.at.x, z: self.at.z, pinned: self.pinned }
    }
}

/// Everyone's desk, the ties between them and the floor's spots.
#[derive(Clone, Debug)]
pub struct Layout {
    pub seats: Vec<Seated>,
    pub spots: Vec<Spot>,
    ties: BTreeMap<(String, String), Sources>,
    seating: Seating,
}

impl Layout {
    pub fn seat(&self, handle: &str) -> Option<&Seated> {
        self.seats.iter().find(|s| s.handle.eq_ignore_ascii_case(handle))
    }

    pub fn seat_of_session(&self, session_id: &str) -> Option<&Seated> {
        self.seats.iter().find(|s| s.session_id == session_id)
    }

    /// What ties two handles, when anything does.
    pub fn sources(&self, a: &str, b: &str) -> Option<&Sources> {
        let (a, b) = (a.to_lowercase(), b.to_lowercase());
        self.ties.get(&if a < b { (a, b) } else { (b, a) })
    }

    pub fn w(&self, a: &str, b: &str) -> f64 {
        self.sources(a, b).map_or(0.0, Sources::w)
    }

    /// The floor distance between two desks, in metres.
    pub fn distance(&self, a: &Seated, b: &Seated) -> f64 {
        a.at.distance(b.at)
    }

    /// Who `handle` hears first: every other desk, nearest first, the stronger tie first at an equal distance.
    pub fn hearing_order(&self, handle: &str) -> Vec<&Seated> {
        let Some(me) = self.seat(handle) else { return Vec::new() };
        let mut others: Vec<&Seated> = self.seats.iter().filter(|s| s.session_id != me.session_id).collect();
        others.sort_by(|a, b| {
            even(self.distance(me, a))
                .cmp(&even(self.distance(me, b)))
                .then(self.w(handle, &b.handle).total_cmp(&self.w(handle, &a.handle)))
                .then(a.handle.cmp(&b.handle))
        });
        others
    }

    /// The nearest live desk to `handle` not in `skip`: idle before busy at an equal distance, quiet ones never.
    pub fn nearest(&self, handle: &str, skip: &BTreeSet<String>) -> Option<&Seated> {
        let me = self.seat(handle)?;
        let busy = |s: &Seated| s.status == "busy";
        self.seats
            .iter()
            .filter(|s| s.session_id != me.session_id && s.status != "quiet")
            .filter(|s| !skip.contains(&s.session_id))
            .min_by(|a, b| {
                even(self.distance(me, a))
                    .cmp(&even(self.distance(me, b)))
                    .then(busy(a).cmp(&busy(b)))
                    .then(self.w(handle, &b.handle).total_cmp(&self.w(handle, &a.handle)))
                    .then(a.handle.cmp(&b.handle))
            })
    }

    /// Every tied pair, the strongest first.
    pub fn pairs(&self) -> Vec<view::Pair> {
        let mut out: Vec<view::Pair> = Vec::new();
        for (i, a) in self.seats.iter().enumerate() {
            for b in &self.seats[i + 1..] {
                if let Some(s) = self.sources(&a.handle, &b.handle) {
                    out.push(view::Pair {
                        a: a.handle.clone(),
                        b: b.handle.clone(),
                        w: round(s.w()),
                        score: round(s.score()),
                        sources: s.clone(),
                    });
                }
            }
        }
        out.sort_by(|x, y| y.w.total_cmp(&x.w).then(x.a.cmp(&y.a)).then(x.b.cmp(&y.b)));
        out
    }
}

/// A distance in steps of `EVEN`, so near-equal ones compare equal.
fn even(d: f64) -> i64 {
    (d / EVEN).round() as i64
}

fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// The sessions that hold a desk: live, not a guest, and seen within a day; one per handle, oldest start first.
fn present(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<(Session, String, String)>> {
    let quiet_after = ctx.cfg.lost_after()?.as_secs() as i64;
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut out = Vec::new();
    // Newest sign of life first, so a handle two sessions share goes to the one seen last.
    for s in r.live_sessions()? {
        if s.is_guest() || super::room::gone(s.last_seen_at, ctx.now, false) {
            continue;
        }
        let handle = msg::session_label(&s);
        if !seen.insert(handle.to_lowercase()) {
            continue;
        }
        let status = match super::room::presence(r, &s.id)? {
            _ if ctx.now.secs_since(s.last_seen_at) > quiet_after => "quiet".to_string(),
            Some((state, _)) => state,
            None => "live".to_string(),
        };
        out.push((s, handle, status));
    }
    out.sort_by(|a, b| a.0.started_at.cmp(&b.0.started_at).then(a.0.id.cmp(&b.0.id)));
    Ok(out)
}

/// The room as it stands: recorded desks, and where loom would seat each session that has none yet.
pub fn layout(r: &dyn Reader, ctx: &Ctx) -> Result<Layout> {
    let people = present(r, ctx)?;
    let stored: BTreeMap<String, RoomDesk> =
        r.room_desks()?.into_iter().map(|d| (d.handle.to_lowercase(), d)).collect();
    let here: BTreeSet<String> = people.iter().map(|(_, h, _)| h.to_lowercase()).collect();
    // An absent session's pinned desk keeps its spot for when it comes back.
    let away: Vec<&RoomDesk> =
        stored.values().filter(|d| d.pinned && !here.contains(&d.handle.to_lowercase())).collect();
    let sessions: Vec<Session> = people.iter().map(|(s, _, _)| s.clone()).collect();
    let by_id = affinity::between(r, ctx, &sessions)?;
    let handle_of: BTreeMap<&str, String> = people.iter().map(|(s, h, _)| (s.id.as_str(), h.to_lowercase())).collect();
    let mut ties: BTreeMap<(String, String), Sources> = BTreeMap::new();
    for ((a, b), s) in by_id {
        if let (Some(ha), Some(hb)) = (handle_of.get(a.as_str()), handle_of.get(b.as_str())) {
            let k = if ha < hb { (ha.clone(), hb.clone()) } else { (hb.clone(), ha.clone()) };
            ties.insert(k, s);
        }
    }
    let n = people.len() + away.len();
    let mut w = vec![vec![0.0; n]; n];
    for (i, (_, a, _)) in people.iter().enumerate() {
        for (j, (_, b, _)) in people.iter().enumerate() {
            let (a, b) = (a.to_lowercase(), b.to_lowercase());
            if let Some(s) = ties.get(&if a < b { (a, b) } else { (b, a) }) {
                w[i][j] = s.w();
            }
        }
    }
    let row = |h: &str| stored.get(&h.to_lowercase());
    let mut at: Vec<Option<Spot>> = people.iter().map(|(_, h, _)| row(h).map(|d| Spot { x: d.x, z: d.z })).collect();
    let mut pinned: Vec<bool> = people.iter().map(|(_, h, _)| row(h).is_some_and(|d| d.pinned)).collect();
    at.extend(away.iter().map(|d| Some(Spot { x: d.x, z: d.z })));
    pinned.extend(away.iter().map(|_| true));
    let spots = place::spots(n);
    let mut seating = Seating { at, pinned, w, spots: spots.clone(), centre: place::centre(n) };
    seating.seat_new();
    let seats = people
        .into_iter()
        .enumerate()
        .map(|(i, (s, handle, status))| Seated {
            stored: row(&handle).is_some(),
            pinned: seating.pinned[i],
            at: seating.at[i].expect("seat_new seats everyone"),
            handle,
            session_id: s.id,
            status,
        })
        .collect();
    Ok(Layout { seats, spots, ties, seating })
}

/// What one `settle` changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settled {
    /// Handles given their first desk.
    pub placed: Vec<String>,
    /// Handles loom moved nearer their peers.
    pub moved: Vec<String>,
}

/// `settle` when the last look is older than `CHECK_EVERY`: what the hooks call on each tool call.
pub fn settle_if_due(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Settled> {
    if since(&*tx, CHECKED_KEY)?.is_some_and(|t| ctx.now.secs_since(t) < CHECK_EVERY.as_secs() as i64) {
        return Ok(Settled::default());
    }
    settle(tx, ctx)
}

/// Records a desk for each session that has none where the map already seats it (nobody moves for it), forgets the unpinned desks of sessions
/// gone for a day, and, at most every `MOVE_EVERY` and never while held, moves up to two unpinned desks when
/// that cuts the seating's cost by `MIN_DROP`.
pub fn settle(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Settled> {
    let lay = layout(&*tx, ctx)?;
    let mut out = Settled::default();
    // A first desk is only recorded: the map already drew it there, so nothing moved.
    for s in lay.seats.iter().filter(|s| !s.stored) {
        put(tx, &s.handle, s.at, None, ctx.now)?;
        out.placed.push(s.handle.clone());
    }
    let here: BTreeSet<String> = lay.seats.iter().map(|s| s.handle.to_lowercase()).collect();
    for d in tx.room_desks()? {
        if !d.pinned && !here.contains(&d.handle.to_lowercase()) {
            tx.delete_room_desk(&d.handle)?;
        }
    }
    tx.set_meta(CHECKED_KEY, &ctx.now.to_string())?;
    let moved_recently = since(&*tx, MOVED_KEY)?.is_some_and(|t| ctx.now.secs_since(t) < MOVE_EVERY.as_secs() as i64);
    if !out.placed.is_empty() || moved_recently || held(&*tx, ctx.now)? {
        return Ok(out);
    }
    let cost = lay.seating.cost();
    let Some(step) = lay.seating.best_step() else { return Ok(out) };
    if step.cost > cost * (1.0 - MIN_DROP) || cost - step.cost < MIN_GAIN {
        return Ok(out);
    }
    let loom = super::overlap::as_loom(tx, ctx)?;
    for (i, spot) in step.moves {
        let s = &lay.seats[i];
        put(tx, &s.handle, spot, None, ctx.now)?;
        moved(tx, &loom, &s.handle, spot)?;
        out.moved.push(s.handle.clone());
    }
    tx.set_meta(MOVED_KEY, &ctx.now.to_string())?;
    Ok(out)
}

/// Holds the seating still for `for_` (a drag on the map, the pointer over it): loom moves no desk until then.
pub fn hold(tx: &mut dyn Tx, ctx: &Ctx, for_: Duration) -> Result<Ts> {
    owner_only(ctx)?;
    let until = ctx.now.plus(for_.min(HOLD_MAX));
    tx.set_meta(HOLD_KEY, &until.to_string())?;
    Ok(until)
}

fn held(r: &dyn Reader, now: Ts) -> Result<bool> {
    Ok(since(r, HOLD_KEY)?.is_some_and(|until| until > now))
}

fn since(r: &dyn Reader, key: &str) -> Result<Option<Ts>> {
    Ok(r.meta(key)?.and_then(|v| v.parse().ok()))
}

fn owner_only(ctx: &Ctx) -> Result<()> {
    match ctx.is_human() {
        true => Ok(()),
        false => Err(Error::refused(
            "only the owner places desks: drag the roommate on the room map, or run `loom room desk` in a terminal",
        )),
    }
}

/// Records a desk; `pin` is who pinned it, none for a desk loom placed.
fn put(tx: &mut dyn Tx, handle: &str, at: Spot, pin: Option<&str>, now: Ts) -> Result<()> {
    tx.put_room_desk(&RoomDesk {
        handle: handle.to_string(),
        x: at.x,
        z: at.z,
        pinned: pin.is_some(),
        pinned_by: pin.map(str::to_string),
        pinned_at: pin.map(|_| now),
        placed_at: now,
    })
}

fn moved(tx: &mut dyn Tx, loom: &Ctx, handle: &str, at: Spot) -> Result<()> {
    let ev = loom.event(ty::ROOM_DESK_PLACED).subject(handle.to_string()).data(json!({"x": at.x, "z": at.z}));
    emit(tx, loom, ev)?;
    Ok(())
}

/// What a pin did: the desk's new place, and the desk it swapped with when the spot was taken.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pinned {
    pub handle: String,
    pub desk: Desk,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swapped: Option<Swapped>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Swapped {
    pub handle: String,
    pub desk: Desk,
}

/// The owner puts `session`'s desk at (x, z) and pins it. A desk already on that spot takes the pinned desk's old
/// place, keeping its own pin.
pub fn pin(tx: &mut dyn Tx, ctx: &Ctx, session: &str, x: f64, z: f64) -> Result<Pinned> {
    owner_only(ctx)?;
    if !(x.is_finite() && z.is_finite() && x.abs() <= FLOOR_LIMIT && z.abs() <= FLOOR_LIMIT) {
        return Err(Error::usage(format!("a desk stands on the floor: x and z within ±{FLOOR_LIMIT} m")));
    }
    let lay = layout(&*tx, ctx)?;
    let me = seat_named(tx, ctx, &lay, session)?;
    let to = Spot { x, z };
    let other = lay
        .seats
        .iter()
        .filter(|s| s.session_id != me.session_id)
        .find(|s| s.at.distance(to) < place::SAME_SPOT)
        .cloned();
    let swapped = match other {
        Some(o) => {
            let by = match o.pinned {
                true => Some(pinned_by(&*tx, &o.handle)?.unwrap_or_else(|| ctx.actor.id.clone())),
                false => None,
            };
            put(tx, &o.handle, me.at, by.as_deref(), ctx.now)?;
            Some(Swapped { handle: o.handle.clone(), desk: Desk { x: me.at.x, z: me.at.z, pinned: o.pinned } })
        }
        None => None,
    };
    put(tx, &me.handle, to, Some(&ctx.actor.id), ctx.now)?;
    let data = json!({"x": x, "z": z, "swapped": swapped});
    emit(tx, ctx, ctx.event(ty::ROOM_DESK_PINNED).subject(me.handle.clone()).data(data))?;
    Ok(Pinned { handle: me.handle, desk: Desk { x, z, pinned: true }, swapped })
}

/// The owner lets loom place `session`'s desk again: it stays where it is until a better seating moves it.
pub fn unpin(tx: &mut dyn Tx, ctx: &Ctx, session: &str) -> Result<Desk> {
    owner_only(ctx)?;
    let lay = layout(&*tx, ctx)?;
    let me = seat_named(tx, ctx, &lay, session)?;
    put(tx, &me.handle, me.at, None, ctx.now)?;
    emit(tx, ctx, ctx.event(ty::ROOM_DESK_UNPINNED).subject(me.handle.clone()))?;
    Ok(Desk { x: me.at.x, z: me.at.z, pinned: false })
}

fn pinned_by(r: &dyn Reader, handle: &str) -> Result<Option<String>> {
    Ok(r.room_desks()?.into_iter().find(|d| d.handle.eq_ignore_ascii_case(handle)).and_then(|d| d.pinned_by))
}

/// The seat of the session `spec` names (a name, an id or its prefix).
fn seat_named(tx: &mut dyn Tx, ctx: &Ctx, lay: &Layout, spec: &str) -> Result<Seated> {
    let id = msg::resolve_session(&*tx, ctx, spec)?;
    lay.seat_of_session(&id).cloned().ok_or_else(|| {
        Error::usage(format!("{spec} has no desk: only live sessions seen in the last day sit in the room"))
    })
}
