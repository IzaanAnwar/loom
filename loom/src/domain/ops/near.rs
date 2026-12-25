//! The room map: each session's desk on a lot of the floor, and what nearness changes. Once a minute the ties are
//! worked out in a read and stored in a short write; every other read uses the stored desks and ties.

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
/// A pin of a session away this long lapses, freeing its lot.
const PIN_LAPSE: Duration = Duration::from_secs(7 * 86_400);
/// How stale a present desk's `seen_at` may get before settle renews it.
const SEEN_EVERY: Duration = Duration::from_secs(3600);
/// Distances closer than this are equal.
const EVEN: f64 = 0.05;
/// How far from the room a pin may point, in metres.
const FLOOR_LIMIT: f64 = 200.0;

const CHECKED_KEY: &str = "room.desks.checked_at";
const MOVED_KEY: &str = "room.desks.moved_at";
const HOLD_KEY: &str = "room.desks.hold_until";
/// The ties `settle` last worked out, by handle pair.
const TIES_KEY: &str = "room.desks.ties";

/// A desk as the map shows it: its lot's centre in metres.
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

/// The pinned desk of a session not in the room: its lot stays taken until the pin lapses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Away {
    pub handle: String,
    pub desk: Desk,
    pub seen_at: Ts,
}

type Ties = BTreeMap<(String, String), Sources>;

/// Everyone's desk, the ties between them and the floor's spots.
#[derive(Clone, Debug)]
pub struct Layout {
    pub seats: Vec<Seated>,
    pub away: Vec<Away>,
    pub spots: Vec<Spot>,
    ties: Ties,
    stored: BTreeMap<String, RoomDesk>,
    seating: Seating,
}

impl Layout {
    pub fn seat(&self, handle: &str) -> Option<&Seated> {
        self.seats.iter().find(|s| s.handle.eq_ignore_ascii_case(handle))
    }

    pub fn seat_of_session(&self, session_id: &str) -> Option<&Seated> {
        self.seats.iter().find(|s| s.session_id == session_id)
    }

    /// Who sits on the lot at `spot`, present or away.
    pub fn on_lot(&self, spot: Spot) -> Option<(&str, Spot)> {
        let here = self.seats.iter().map(|s| (s.handle.as_str(), s.at));
        let away = self.away.iter().map(|a| (a.handle.as_str(), Spot { x: a.desk.x, z: a.desk.z }));
        here.chain(away).find(|(_, at)| at.distance(spot) < place::SAME_SPOT)
    }

    /// What ties two handles, when anything does.
    pub fn sources(&self, a: &str, b: &str) -> Option<&Sources> {
        self.ties.get(&pair(a, b))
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

    /// Every tied pair in the room, the strongest first.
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

/// A handle pair as the ties key it: lowercase, the smaller first.
fn pair(a: &str, b: &str) -> (String, String) {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    if a < b { (a, b) } else { (b, a) }
}

/// A distance in steps of `EVEN`, so near-equal ones compare equal.
fn even(d: f64) -> i64 {
    (d / EVEN).round() as i64
}

fn round(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// A session in the room: the session, its handle and its turn state.
type Person = (Session, String, String);

/// The sessions that hold a desk: live, not a guest, and seen within a day; one per handle, oldest start first.
fn present(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Person>> {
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

/// The room as it stands: recorded desks and ties, and where loom would seat each session that has none yet.
pub fn layout(r: &dyn Reader, ctx: &Ctx) -> Result<Layout> {
    let people = present(r, ctx)?;
    Ok(arrange(people, r.room_desks()?, stored_ties(r)?))
}

/// A room with no desks: what views show when the map can't be read.
pub fn empty() -> Layout {
    arrange(Vec::new(), Vec::new(), Ties::new())
}

/// The ties `settle` stored; none when there are none yet or they don't read.
fn stored_ties(r: &dyn Reader) -> Result<Ties> {
    let Some(raw) = r.meta(TIES_KEY)? else { return Ok(Ties::new()) };
    let list: Vec<(String, String, Sources)> = serde_json::from_str(&raw).unwrap_or_default();
    Ok(list.into_iter().map(|(a, b, s)| (pair(&a, &b), s)).collect())
}

fn arrange(people: Vec<Person>, desks: Vec<RoomDesk>, ties: Ties) -> Layout {
    let stored: BTreeMap<String, RoomDesk> = desks.into_iter().map(|d| (d.handle.to_lowercase(), d)).collect();
    let here: BTreeSet<String> = people.iter().map(|(_, h, _)| h.to_lowercase()).collect();
    let away: Vec<Away> = stored
        .values()
        .filter(|d| d.pinned && !here.contains(&d.handle.to_lowercase()))
        .map(|d| Away { handle: d.handle.clone(), desk: Desk { x: d.x, z: d.z, pinned: true }, seen_at: d.seen_at })
        .collect();
    let n = people.len() + away.len();
    let mut w = vec![vec![0.0; n]; n];
    for (i, (_, a, _)) in people.iter().enumerate() {
        for (j, (_, b, _)) in people.iter().enumerate() {
            w[i][j] = ties.get(&pair(a, b)).map_or(0.0, Sources::w);
        }
    }
    let row = |h: &str| stored.get(&h.to_lowercase());
    let mut at: Vec<Option<Spot>> = people.iter().map(|(_, h, _)| row(h).map(|d| Spot { x: d.x, z: d.z })).collect();
    let mut pinned: Vec<bool> = people.iter().map(|(_, h, _)| row(h).is_some_and(|d| d.pinned)).collect();
    at.extend(away.iter().map(|a| Some(Spot { x: a.desk.x, z: a.desk.z })));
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
    Layout { seats, away, spots, ties, stored, seating }
}

/// What one `settle` changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settled {
    /// Handles given their first desk.
    pub placed: Vec<String>,
    /// Handles loom moved nearer their peers.
    pub moved: Vec<String>,
    /// Handles whose pin lapsed while they were away.
    pub lapsed: Vec<String>,
}

/// Whether the last look is older than `CHECK_EVERY`, so a settle is due.
pub fn due(r: &dyn Reader, ctx: &Ctx) -> Result<bool> {
    Ok(since(r, CHECKED_KEY)?.is_none_or(|t| ctx.now.secs_since(t) >= CHECK_EVERY.as_secs() as i64))
}

/// The ties between the sessions in the room, worked out from the week's records: the slow part of a settle,
/// done in a read so no writer waits on it.
pub struct Worked {
    ties: Ties,
}

/// The ties as the room's records give them now.
pub fn work_out(r: &dyn Reader, ctx: &Ctx) -> Result<Worked> {
    Ok(Worked { ties: work_out_ties(r, ctx, &present(r, ctx)?)? })
}

/// `settle_with` when it is still due: the hooks' once-a-minute look, after their reads.
pub fn settle_if_due(tx: &mut dyn Tx, ctx: &Ctx, worked: Worked) -> Result<Settled> {
    if !due(&*tx, ctx)? {
        return Ok(Settled::default());
    }
    settle_with(tx, ctx, worked)
}

/// Marks this minute's look as taken after it failed, so a broken settle costs one attempt a minute.
pub fn note_attempt(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    tx.set_meta(CHECKED_KEY, &ctx.now.to_string())
}

/// Works the ties out and settles in one write.
pub fn settle(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Settled> {
    let worked = work_out(&*tx, ctx)?;
    settle_with(tx, ctx, worked)
}

/// Stores the ties when they changed, records newcomers' desks, lets away pins lapse, and at most every
/// `MOVE_EVERY`, never while held, makes the one step that cuts the seating's cost by `MIN_DROP`. Reads only the
/// room's sessions and desks, so the write stays short.
pub fn settle_with(tx: &mut dyn Tx, ctx: &Ctx, worked: Worked) -> Result<Settled> {
    let ties = worked.ties;
    let list: Vec<(&String, &String, &Sources)> = ties.iter().map(|((a, b), s)| (a, b, s)).collect();
    let blob = serde_json::to_string(&list)?;
    if tx.meta(TIES_KEY)?.as_deref() != Some(blob.as_str()) {
        tx.set_meta(TIES_KEY, &blob)?;
    }
    let people = present(&*tx, ctx)?;
    let lay = arrange(people, tx.room_desks()?, ties);
    let loom = super::overlap::as_loom(tx, ctx)?;
    let mut out = Settled::default();
    for s in &lay.seats {
        match lay.stored.get(&s.handle.to_lowercase()) {
            None => {
                tx.put_room_desk(&new_row(&s.handle, s.at, ctx.now))?;
                placed(tx, &loom, &s.handle, s.at, "new")?;
                out.placed.push(s.handle.clone());
            }
            Some(d) if ctx.now.secs_since(d.seen_at) >= SEEN_EVERY.as_secs() as i64 => {
                tx.put_room_desk(&RoomDesk { seen_at: ctx.now, ..d.clone() })?;
            }
            Some(_) => {}
        }
    }
    let here: BTreeSet<String> = lay.seats.iter().map(|s| s.handle.to_lowercase()).collect();
    for d in lay.stored.values().filter(|d| !here.contains(&d.handle.to_lowercase())) {
        if !d.pinned {
            tx.delete_room_desk(&d.handle)?;
        } else if ctx.now.secs_since(d.seen_at) >= PIN_LAPSE.as_secs() as i64 {
            tx.delete_room_desk(&d.handle)?;
            let ev = loom.event(ty::ROOM_DESK_UNPINNED).subject(d.handle.clone()).data(json!({"why": "lapsed"}));
            emit(tx, &loom, ev)?;
            out.lapsed.push(d.handle.clone());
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
    for (i, spot) in step.moves {
        let s = &lay.seats[i];
        let row =
            lay.stored.get(&s.handle.to_lowercase()).cloned().unwrap_or_else(|| new_row(&s.handle, s.at, ctx.now));
        tx.put_room_desk(&RoomDesk { x: spot.x, z: spot.z, placed_at: ctx.now, ..row })?;
        placed(tx, &loom, &s.handle, spot, "nearer")?;
        out.moved.push(s.handle.clone());
    }
    tx.set_meta(MOVED_KEY, &ctx.now.to_string())?;
    Ok(out)
}

/// The ties between the sessions in the room, keyed by their handles.
fn work_out_ties(r: &dyn Reader, ctx: &Ctx, people: &[Person]) -> Result<Ties> {
    let sessions: Vec<Session> = people.iter().map(|(s, _, _)| s.clone()).collect();
    let handle_of: BTreeMap<&str, &str> = people.iter().map(|(s, h, _)| (s.id.as_str(), h.as_str())).collect();
    let mut ties = Ties::new();
    for ((a, b), s) in affinity::between(r, ctx, &sessions)? {
        if let (Some(ha), Some(hb)) = (handle_of.get(a.as_str()), handle_of.get(b.as_str())) {
            ties.insert(pair(ha, hb), s);
        }
    }
    Ok(ties)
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

/// Desks are the owner's: from a terminal with the owner's proof, or from the app.
fn owner_only(ctx: &Ctx) -> Result<()> {
    if !ctx.is_human() {
        return Err(Error::refused(
            "only the owner places desks: drag the roommate on the room map, or run `loom room desk` in a terminal",
        ));
    }
    ctx.prove_owner()
}

fn new_row(handle: &str, at: Spot, now: Ts) -> RoomDesk {
    RoomDesk {
        handle: handle.to_string(),
        x: at.x,
        z: at.z,
        pinned: false,
        pinned_by: None,
        pinned_at: None,
        placed_at: now,
        seen_at: now,
    }
}

fn placed(tx: &mut dyn Tx, loom: &Ctx, handle: &str, at: Spot, why: &str) -> Result<()> {
    let data = json!({"x": at.x, "z": at.z, "why": why});
    emit(tx, loom, loom.event(ty::ROOM_DESK_PLACED).subject(handle.to_string()).data(data))?;
    Ok(())
}

/// What a pin did: the desk's new place, and the desk it swapped with when the lot was taken.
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

/// A desk the owner names: a session in the room, or an away pin by its handle.
struct Named {
    handle: String,
    at: Spot,
    row: Option<RoomDesk>,
    away: bool,
}

fn named(tx: &mut dyn Tx, ctx: &Ctx, lay: &Layout, spec: &str) -> Result<Named> {
    let row = |h: &str| lay.stored.get(&h.to_lowercase()).cloned();
    if let Some(a) = lay.away.iter().find(|a| a.handle.eq_ignore_ascii_case(spec)) {
        let at = Spot { x: a.desk.x, z: a.desk.z };
        return Ok(Named { handle: a.handle.clone(), at, row: row(&a.handle), away: true });
    }
    let id = msg::resolve_session(&*tx, ctx, spec)?;
    let s = lay.seat_of_session(&id).ok_or_else(|| {
        Error::usage(format!("{spec} has no desk: only live sessions seen in the last day sit in the room"))
    })?;
    Ok(Named { handle: s.handle.clone(), at: s.at, row: row(&s.handle), away: false })
}

/// The owner puts `spec`'s desk on the lot nearest (x, z) and pins it. A desk already on that lot takes the pinned
/// desk's old lot, keeping its own pin.
pub fn pin(tx: &mut dyn Tx, ctx: &Ctx, spec: &str, x: f64, z: f64) -> Result<Pinned> {
    owner_only(ctx)?;
    if !(x.is_finite() && z.is_finite() && x.abs() <= FLOOR_LIMIT && z.abs() <= FLOOR_LIMIT) {
        return Err(Error::usage(format!("a desk stands on the floor: x and z within ±{FLOOR_LIMIT} m")));
    }
    let to = place::snap(x, z);
    let lay = layout(&*tx, ctx)?;
    let me = named(tx, ctx, &lay, spec)?;
    let other = lay.on_lot(to).filter(|(h, _)| !h.eq_ignore_ascii_case(&me.handle)).map(|(h, _)| h.to_string());
    let mut swapped = None;
    if let Some(o) = other {
        let row = lay.stored.get(&o.to_lowercase()).cloned().unwrap_or_else(|| new_row(&o, me.at, ctx.now));
        tx.put_room_desk(&RoomDesk { x: me.at.x, z: me.at.z, placed_at: ctx.now, ..row.clone() })?;
        swapped = Some(Swapped { handle: row.handle, desk: Desk { x: me.at.x, z: me.at.z, pinned: row.pinned } });
    }
    let base = me.row.unwrap_or_else(|| new_row(&me.handle, to, ctx.now));
    // A pin is news about its session: an away desk's week starts again.
    let row = RoomDesk {
        x: to.x,
        z: to.z,
        pinned: true,
        pinned_by: Some(ctx.actor.id.clone()),
        pinned_at: Some(ctx.now),
        placed_at: ctx.now,
        seen_at: ctx.now,
        ..base
    };
    tx.put_room_desk(&row)?;
    let data = json!({"x": to.x, "z": to.z, "swapped": swapped});
    emit(tx, ctx, ctx.event(ty::ROOM_DESK_PINNED).subject(me.handle.clone()).data(data))?;
    Ok(Pinned { handle: me.handle, desk: Desk { x: to.x, z: to.z, pinned: true }, swapped })
}

/// The owner lets loom place `spec`'s desk again: a desk in the room stays until a better seating moves it, an away
/// one frees its lot.
pub fn unpin(tx: &mut dyn Tx, ctx: &Ctx, spec: &str) -> Result<Desk> {
    owner_only(ctx)?;
    let lay = layout(&*tx, ctx)?;
    let me = named(tx, ctx, &lay, spec)?;
    if me.away {
        tx.delete_room_desk(&me.handle)?;
    } else {
        let base = me.row.unwrap_or_else(|| new_row(&me.handle, me.at, ctx.now));
        tx.put_room_desk(&RoomDesk { pinned: false, pinned_by: None, pinned_at: None, ..base })?;
    }
    let data = json!({"x": me.at.x, "z": me.at.z});
    emit(tx, ctx, ctx.event(ty::ROOM_DESK_UNPINNED).subject(me.handle.clone()).data(data))?;
    Ok(Desk { x: me.at.x, z: me.at.z, pinned: false })
}
