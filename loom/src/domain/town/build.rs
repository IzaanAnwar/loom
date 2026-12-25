//! Reads the town from loom's tables: residents from the room and their names, districts from repos, the hall's
//! standing grants, and every count from loom's own reads. Nothing here writes.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use super::layout::{self, Ring};
use super::ties::Ties;
use super::view::{self, *};
use super::{blocks, letters, plaque};
use crate::clock::Ts;
use crate::domain::health::Facts;
use crate::domain::model::{ExecState, Resident, ResidentKind, Session, Stage};
use crate::domain::ops::resident::{self as res, Life, pool};
use crate::domain::ops::room::{self, RoomMember};
use crate::domain::ops::{Ctx, cards, msg, throttle};
use crate::error::Result;
use crate::store::{Reader, RunQuery, WorkQuery};

/// Where a session's home stands when its repo is none loom knows.
pub const ELSEWHERE: &str = "elsewhere";
/// A district's street has room for at least this many homes.
const MIN_LOTS: u32 = 8;
/// Shipped items count on the tower for this long.
const SHIPPED_FOR: Duration = Duration::from_secs(30 * 24 * 3600);
/// What landed in this window rises with a ribbon.
const LANDED_FOR: Duration = Duration::from_secs(24 * 3600);

/// What the core keeps between reads: the ring, the ties and the reads that only change with their facts.
#[derive(Clone, Debug, Default)]
pub struct Cache {
    pub ring: Ring,
    pub ties: Ties,
    /// Each session's district, read once: a session's working folder does not move.
    pub district_of: BTreeMap<String, String>,
    /// District counts and their newest items, read again only when an item or PR moved.
    pub stats: BTreeMap<String, Stats>,
    pub stats_fresh: bool,
    /// Plaques of residents already retired: their record is final.
    pub plaques: BTreeMap<String, PlaqueView>,
    /// Each district's anchor on the room map (`layout::anchor`).
    pub anchors: BTreeMap<String, (f64, f64)>,
    /// How far each transcript was read for delivered letters.
    pub transcripts: letters::Transcripts,
    /// When free disk fell under the start floor, while it stays under.
    pub disk_low_since: Option<crate::clock::Ts>,
}

impl Cache {
    /// Takes in the events after `seq`: a letter between two districts ties them.
    pub fn note(&mut self, r: &dyn Reader, seq: i64) -> Result<()> {
        let q = crate::store::EventQuery {
            kinds: vec![crate::domain::event::ty::MSG_SENT.into()],
            after_seq: Some(seq),
            limit: Some(2000),
            ..Default::default()
        };
        for e in r.events(&q)? {
            let m = msg::outgoing(&e);
            let Some(from) = m.from_session.as_deref().and_then(|s| self.district_of.get(s)).cloned() else { continue };
            for rcp in &m.recipients {
                let session = rcp.split_once('/').map_or(rcp.as_str(), |(s, _)| s);
                if let Some(to) = self.district_of.get(session).filter(|to| **to != from).cloned() {
                    self.ties.add(&from, &to, 1.0, e.ts);
                }
            }
        }
        Ok(())
    }
}

/// The town now.
pub fn state(r: &dyn Reader, ctx: &Ctx, cache: &mut Cache, facts: Option<&Facts>) -> Result<State> {
    let room = room::who(r, ctx, false)?;
    let cards = cards::cards_of(r, ctx, &room)?;
    let mut st = State::default();

    // Sessions first: their districts place their helpers.
    let mut sessions: BTreeMap<String, Session> = BTreeMap::new();
    for m in room.members.iter().filter(|m| m.parent.is_none()) {
        if let Some(s) = r.session(&m.session_id)? {
            sessions.insert(m.session_id.clone(), s);
        }
    }
    for (id, s) in &sessions {
        if !cache.district_of.contains_key(id) {
            let d = s.cwd.as_deref().and_then(|c| ctx.cfg.gh.repo_for_path(c)).unwrap_or_else(|| ELSEWHERE.into());
            cache.district_of.insert(id.clone(), d);
        }
    }
    let asks = room::owner_asks_by_session(&room);

    let mut helpers_of: BTreeMap<String, u32> = BTreeMap::new();
    let mut shown: BTreeSet<String> = BTreeSet::new();
    for m in &room.members {
        let district = cache.district_of.get(&m.session_id).cloned().unwrap_or_else(|| ELSEWHERE.into());
        let card = cards.iter().find(|c| c.session_id == m.session_id);
        let v = match &m.agent_id {
            None => {
                let mut v = session_view(m, sessions.get(&m.session_id), district);
                v.action = card.map(|c| c.bare.clone()).filter(|d| !d.is_empty());
                v.action_at = card.and_then(|c| c.action_at).map(secs);
                v.needs_you = asks.get(&m.session_id).map(|ids| ids.len() as u32).filter(|n| *n > 0);
                v
            }
            Some(agent) => {
                let seat = helpers_of.entry(m.session_id.clone()).or_default();
                let named = r.resident_by_agent(agent)?;
                let mut v = helper_view(m, named.as_ref(), district, *seat);
                *seat += 1;
                let sub = card.and_then(|c| c.subs.iter().find(|s| s.handle == m.handle));
                v.action = sub.map(|s| s.doing.clone()).filter(|d| !d.is_empty());
                v.action_at = sub.and_then(|s| s.action_at).map(secs);
                v
            }
        };
        shown.insert(v.id.clone());
        st.residents.insert(v.id.clone(), v);
    }

    // Parked helpers wait on their benches; the retired leave plaques.
    for sid in sessions.keys() {
        for named in r.residents_of_session(sid)? {
            if shown.contains(&named.id) {
                continue;
            }
            match res::life(r, &named, ctx.now)? {
                Life::Parked { since } => {
                    let district = cache.district_of.get(sid).cloned().unwrap_or_else(|| ELSEWHERE.into());
                    let seat = helpers_of.entry(sid.clone()).or_default();
                    let mut v = parked_view(&named, district, *seat, since);
                    *seat += 1;
                    v.parent = Some(res::session_id(sid));
                    st.residents.insert(v.id.clone(), v);
                }
                Life::Live | Life::Retired { .. } => {}
            }
        }
    }
    st.plaques = plaque::recent(r, ctx, &mut cache.plaques)?;

    districts(r, ctx, cache, &mut st)?;
    st.letters = letters::open(r, ctx, &mut cache.transcripts)?;
    for l in st.letters.values().filter(|l| !l.state.settled()) {
        if let Some(v) = st.residents.get_mut(&l.to) {
            v.letters = Some(v.letters.unwrap_or(0) + 1);
        }
    }
    st.hall = hall(r, ctx)?;
    st.yard = super::yard::plots(r, ctx)?;
    let low = facts.and_then(|f| f.disk_free_bytes).is_some_and(|b| (b as f64 / 1e9) < ctx.cfg.guard.min_disk_gb);
    cache.disk_low_since = if low { Some(cache.disk_low_since.unwrap_or(ctx.now)) } else { None };
    st.blocks = blocks::derive(r, ctx, &room, &st, facts, cache.disk_low_since.unwrap_or(ctx.now))?;
    for b in st.blocks.values() {
        for id in &b.stops {
            if let Some(v) = st.residents.get_mut(id) {
                if v.block.is_none() || b.root == b.id {
                    v.block = Some(b.id.clone());
                }
                if matches!(v.status, Status::Busy | Status::Idle) && b.severity == Severity::Stops {
                    v.status = Status::Waiting;
                }
            }
        }
    }
    st.summary = Summary {
        homes: st.residents.values().filter(|v| v.kind == view::ResidentKind::Session).count() as u32,
        helpers: st.residents.values().filter(|v| v.kind == view::ResidentKind::Helper).count() as u32,
        need_you: crate::domain::ops::needs_you::list(r, ctx.cfg, ctx.now)?.count as u32,
        letters: st.letters.values().filter(|l| !l.state.settled()).count() as u32,
        laws: st.hall.laws.iter().filter(|l| l.revoked_at.is_none()).count() as u32,
        plaques: st.plaques.len() as u32,
        yard: st.yard.values().filter(|p| p.state == "open").count() as u32,
        disk_free_gb: facts.and_then(|f| f.disk_free_bytes).map(|b| (b as f64 / 1e9 * 10.0).round() / 10.0),
        everyone: everyone(r, ctx)?,
        light: light(ctx),
    };
    Ok(st)
}

fn secs(t: Ts) -> i64 {
    t.unix_ms().div_euclid(1000)
}

fn session_view(m: &RoomMember, s: Option<&Session>, district: String) -> ResidentView {
    let status = match (m.status.as_str(), s.and_then(|s| s.rest_since)) {
        (_, Some(_)) => Status::Resting,
        ("busy", _) => Status::Busy,
        ("quiet", _) => Status::Dark,
        _ => Status::Idle,
    };
    ResidentView {
        id: res::session_id(&m.session_id),
        kind: view::ResidentKind::Session,
        name: m.handle.clone(),
        full_name: m.handle.clone(),
        handle: m.handle.clone(),
        role: None,
        runtime: m.runtime.clone(),
        parent: None,
        district,
        lot: None,
        seat: None,
        status,
        since: m.since,
        action: None,
        action_at: None,
        work: m.work.first().cloned(),
        needs_you: None,
        letters: None,
        block: None,
        look_seed: pool::hash(&m.handle),
    }
}

/// A helper's status from its run's state as the room words it (`busy` is a running run).
fn helper_status(word: &str) -> Status {
    let state = match word {
        "busy" => Ok(ExecState::Running),
        w => w.parse::<ExecState>(),
    };
    match state {
        Ok(ExecState::Running | ExecState::Validating) => Status::Busy,
        Ok(ExecState::AwaitingOwner) => Status::Waiting,
        Ok(ExecState::Stalled) => Status::Dark,
        _ => Status::Idle,
    }
}

fn helper_view(m: &RoomMember, named: Option<&Resident>, district: String, seat: u32) -> ResidentView {
    let (name, full) = match named {
        Some(n) => (n.name.clone(), n.full_name.clone()),
        None => {
            let tail = m.handle.rsplit('/').next().unwrap_or(&m.handle).to_string();
            (tail, m.handle.clone())
        }
    };
    let status = helper_status(&m.status);
    ResidentView {
        id: m.agent_id.as_deref().map(res::helper_id).unwrap_or_default(),
        kind: view::ResidentKind::Helper,
        look_seed: pool::hash(&full),
        name,
        full_name: full,
        handle: m.handle.clone(),
        role: Some(m.kind.clone()),
        runtime: m.runtime.clone(),
        parent: Some(res::session_id(&m.session_id)),
        district,
        lot: None,
        seat: Some(seat),
        status,
        since: m.since,
        action: None,
        action_at: None,
        work: m.work.first().cloned(),
        needs_you: None,
        letters: None,
        block: None,
    }
}

fn parked_view(n: &Resident, district: String, seat: u32, since: Ts) -> ResidentView {
    ResidentView {
        id: n.id.clone(),
        kind: view::ResidentKind::Helper,
        name: n.name.clone(),
        full_name: n.full_name.clone(),
        handle: n.handle.clone(),
        role: n.role.clone(),
        runtime: None,
        parent: None,
        district,
        lot: None,
        seat: Some(seat),
        status: Status::Parked,
        since: Some(since),
        action: None,
        action_at: None,
        work: None,
        needs_you: None,
        letters: None,
        block: None,
        look_seed: pool::hash(&n.full_name),
    }
}

/// A session's home: its resident id, its room-map desk if it has one, and whether that desk is pinned.
type Home = (String, Option<(f64, f64)>, bool);

/// The districts: every repo loom knows plus where a session lives, on the ring, with their homes and towers.
fn districts(r: &dyn Reader, ctx: &Ctx, cache: &mut Cache, st: &mut State) -> Result<()> {
    let mut ids: BTreeSet<String> = ctx.cfg.gh.repo_names().into_iter().map(str::to_string).collect();
    ids.extend(st.residents.values().map(|v| v.district.clone()));
    let ids: Vec<String> = ids.into_iter().collect();
    cache.ring.settle(&ids, &cache.ties, ctx.now);
    let centres = cache.ring.centres();
    if !cache.stats_fresh {
        cache.stats = stats(r, ctx, &ids)?;
        cache.stats_fresh = true;
    }
    let desks: BTreeMap<String, (f64, f64, bool)> =
        r.room_desks()?.into_iter().map(|d| (d.handle.to_lowercase(), (d.x, d.z, d.pinned))).collect();
    for id in &ids {
        let centre = centres.get(id).copied().unwrap_or((0.0, 0.0));
        let homes: Vec<Home> = st
            .residents
            .values()
            .filter(|v| v.kind == view::ResidentKind::Session && &v.district == id)
            .map(|v| {
                let d = desks.get(&v.handle.to_lowercase());
                (v.id.clone(), d.map(|d| (d.0, d.1)), d.is_some_and(|d| d.2))
            })
            .collect();
        let desks_of: Vec<(String, Option<(f64, f64)>)> = homes.iter().map(|(i, d, _)| (i.clone(), *d)).collect();
        if let Some(a) = layout::anchor(&desks_of) {
            cache.anchors.entry(id.clone()).or_insert(a);
        }
        let anchor = cache.anchors.get(id).copied().unwrap_or((0.0, 0.0));
        let placed = layout::homes(centre, anchor, &desks_of);
        for (rid, _, pinned) in &homes {
            if let (Some(v), Some((x, z))) = (st.residents.get_mut(rid), placed.get(rid)) {
                v.lot = Some(Lot { x: *x, z: *z, pinned: *pinned });
            }
        }
        let Stats { shipped, review, landed, items, last } = cache.stats.get(id).cloned().unwrap_or_default();
        let lots = MIN_LOTS.max(homes.len() as u32 + 2);
        st.districts.insert(
            id.clone(),
            DistrictView {
                id: id.clone(),
                name: id.clone(),
                hue: layout::hue(id),
                x: centre.0,
                z: centre.1,
                pinned: false,
                lots,
                shipped,
                review,
                landed,
                items,
                last,
            },
        );
    }
    Ok(())
}

/// A district's counts: items shipped in the last 30 days, in review now, landed in the last day; the newest of
/// those items, and the last work in the repo.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    shipped: u32,
    review: u32,
    landed: u32,
    items: Vec<DistrictItem>,
    last: Option<LastWork>,
}

fn stats(r: &dyn Reader, ctx: &Ctx, ids: &[String]) -> Result<BTreeMap<String, Stats>> {
    let mut out = BTreeMap::new();
    for id in ids {
        let q = WorkQuery { repo: Some(id.clone()), ..Default::default() };
        let mut st = Stats::default();
        let (mut shipped, mut review) = (Vec::new(), Vec::new());
        let mut latest: Option<(Ts, String)> = None;
        for w in r.works(&q)? {
            let since = w.stage_since.unwrap_or(w.created_at);
            let touched = w.state_since.unwrap_or(since).max(since);
            if latest.as_ref().is_none_or(|(at, _)| touched > *at) {
                latest = Some((touched, w.id.clone()));
            }
            let item = |state: &str| DistrictItem { id: w.id.clone(), title: w.title.clone(), state: state.into(), at: since };
            if w.stage.is_shipped() && w.stage != Stage::Cancelled && since >= ctx.now.minus(SHIPPED_FOR) {
                st.shipped += 1;
                if since >= ctx.now.minus(LANDED_FOR) {
                    st.landed += 1;
                }
                shipped.push(item("shipped"));
            }
            if w.stage == Stage::InPr {
                st.review += 1;
                review.push(item("review"));
            }
        }
        for list in [&mut review, &mut shipped] {
            list.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
            list.truncate(view::DISTRICT_ITEMS);
        }
        st.items = review.into_iter().chain(shipped).collect();
        st.last = match latest {
            Some((at, item)) => Some(last_work(r, at, item)?),
            None => None,
        };
        out.insert(id.clone(), st);
    }
    Ok(out)
}

/// The last work on `item`: its newest run's session names who, and a later run moves the time on.
fn last_work(r: &dyn Reader, at: Ts, item: String) -> Result<LastWork> {
    let q = RunQuery { work_id: Some(item.clone()), newest_first: true, limit: Some(1), ..Default::default() };
    let Some(run) = r.runs(&q)?.into_iter().next() else { return Ok(LastWork { at, item, by: None }) };
    // the town's name for that session when it had one, else the session's own name
    let by = match &run.session_id {
        Some(s) => match r.residents_of_session(s)?.into_iter().find(|v| v.kind == ResidentKind::Session) {
            Some(v) => Some(v.name),
            None => r.session(s)?.and_then(|s| s.name),
        },
        None => None,
    };
    Ok(LastWork { at: at.max(run.last_seen_at), item, by })
}

fn hall(r: &dyn Reader, ctx: &Ctx) -> Result<HallView> {
    let throttle =
        throttle::active(r, ctx.now)?.map(|t| view::Throttle { on: true, until: t.until }).unwrap_or_default();
    let cap = crate::domain::ops::capacity::compute(r, ctx)?;
    let builders = cap
        .limits
        .iter()
        .find(|l| l.name == "builders")
        .map(|l| Builders { live: l.load, limit: l.limit.unwrap_or(0), ..Builders::default() })
        .unwrap_or_default();
    let queued = crate::domain::ops::queue::queued(r, ctx)?.len() as u32;
    Ok(HallView {
        laws: super::law_views(r, ctx)?,
        throttle,
        builders: Builders { queued, ceiling: crate::domain::ops::capacity::builders_limit(r, ctx.cfg)?, ..builders },
        yard: super::yard::budget(r, ctx)?,
    })
}

/// The last letter to everyone: the plaza's board.
fn everyone(r: &dyn Reader, ctx: &Ctx) -> Result<Option<Everyone>> {
    let q = crate::store::EventQuery {
        kinds: vec![crate::domain::event::ty::MSG_SENT.into()],
        since: Some(ctx.now.minus(Duration::from_secs(7 * 24 * 3600))),
        newest_first: true,
        limit: Some(200),
        ..Default::default()
    };
    for e in r.events(&q)? {
        let m = msg::outgoing(&e);
        if m.to.eq_ignore_ascii_case("all") {
            let from = m.from_name.clone().unwrap_or_else(|| m.from_actor.clone());
            return Ok(Some(Everyone { from, text: super::bubble(&m.text), at: m.at }));
        }
    }
    Ok(None)
}

/// The light at the owner's local hour: dawn from 5, day from 8, dusk from 17, night from 20.
pub fn light(ctx: &Ctx) -> view::Light {
    let secs = ctx.now.unix_ms().div_euclid(1000);
    let offset = ctx.cfg.today.utc_offset_minutes.unwrap_or_else(|| crate::sys::local_offset_minutes(secs));
    let hour = (secs + offset as i64 * 60).rem_euclid(86_400) / 3600;
    match hour {
        5..=7 => view::Light::Dawn,
        8..=16 => view::Light::Day,
        17..=19 => view::Light::Dusk,
        _ => view::Light::Night,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_helpers_status_follows_its_run() {
        for (word, status) in [
            ("busy", Status::Busy),
            ("running", Status::Busy),
            ("validating", Status::Busy),
            ("awaiting_owner", Status::Waiting),
            ("stalled", Status::Dark),
            ("queued", Status::Idle),
        ] {
            assert_eq!(helper_status(word), status, "{word}");
        }
    }
}
