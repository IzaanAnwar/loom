//! The town: loom drawn as a place. A projection of the event log and a little owner state, reduced in the app's
//! core while its page reads it, never in an agent's hook; every number on it is loom's own.
//!
//! The feed: `snapshot` gives the whole town and a cursor; `next(cursor)` gives the ops since that cursor, the
//! diff of two reductions, so applying them gives exactly the core's town. A cursor too old, from another core or
//! from another wire version gets a whole snapshot instead (`resync`).

pub mod blocks;
pub mod build;
pub mod diff;
pub mod layout;
pub mod letters;
pub mod plaque;
pub mod ties;
pub mod view;
pub mod yard;

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use serde_json::Value;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::health::Facts;
use crate::domain::ops::{Ctx, law, msg};
use crate::error::Result;
use crate::store::{EventQuery, Reader};
use view::{Cue, Cursor, Delta, Dropped, LawView, Op, Snapshot, State, VERSION};

/// Ticks the core keeps ops for; an older cursor gets a snapshot.
const RING: usize = 4096;
/// A page that fell this many ops behind gets a snapshot: it is cheaper than the ops.
const MAX_OPS: usize = 4000;
/// A cue older than this is news no longer: it is counted, not shown.
const CUE_FRESH: Duration = Duration::from_secs(5);
/// Rings (letters to everyone) shown at most per tick.
const RINGS: usize = 3;
/// Events read for cues at most per tick.
const CUE_READ: usize = 500;
/// A bubble's length in characters.
const BUBBLE: usize = 80;
/// The town's clock and ages move once a minute, so with nothing else moving it is read again this often.
const MINUTE_MS: i64 = 60_000;
/// Free disk as the town shows it, in bytes per step.
const DISK_STEP: u64 = 100_000_000;

/// What the town was last read from: the newest event, the database's commits, the free disk as shown, and the
/// minute. While none of them moves, a pull reads nothing.
type Mark = (i64, (i64, i64), Option<u64>, i64);

/// The town as the core keeps it between reads.
pub struct Town {
    epoch: String,
    tick: u64,
    seq: i64,
    state: State,
    cache: build::Cache,
    ring: VecDeque<(u64, Vec<Op>)>,
    dropped: BTreeMap<u64, u32>,
    mark: Option<Mark>,
}

impl Town {
    /// A new core's town: its epoch names the database and this core, so a page from before a restart resyncs.
    pub fn new(r: &dyn Reader, started: Ts) -> Result<Town> {
        let first = r.events(&EventQuery { limit: Some(1), ..Default::default() })?.pop();
        let epoch = format!("{}.{}", first.map(|e| e.id).unwrap_or_default(), started.unix_ms());
        Ok(Town {
            epoch,
            tick: 0,
            seq: r.last_seq()?,
            state: State::default(),
            cache: build::Cache::default(),
            ring: VecDeque::new(),
            dropped: BTreeMap::new(),
            mark: None,
        })
    }

    fn cursor(&self) -> Cursor {
        Cursor { epoch: self.epoch.clone(), seq: self.seq, tick: self.tick, v: VERSION }
    }

    /// Reads the town again and keeps what changed as the next tick's ops.
    fn refresh(&mut self, r: &dyn Reader, ctx: &Ctx, facts: Option<&Facts>) -> Result<()> {
        let last = r.last_seq()?;
        let disk = facts.and_then(|f| f.disk_free_bytes).map(|b| b / DISK_STEP);
        let mark = (last, r.data_mark()?, disk, ctx.now.unix_ms() / MINUTE_MS);
        if self.mark == Some(mark) {
            return Ok(());
        }
        self.mark = Some(mark);
        if last != self.seq {
            self.cache.stats_fresh = false;
            self.cache.note(r, self.seq)?;
        }
        let new = build::state(r, ctx, &mut self.cache, facts)?;
        let mut ops = diff::diff(&self.state, &new);
        let (cues, dropped) = cues(r, ctx, self.seq, &new)?;
        ops.extend(cues.into_iter().map(|c| Op::Cue { c }));
        self.seq = last;
        self.state = new;
        if ops.is_empty() && dropped == 0 {
            return Ok(());
        }
        self.tick += 1;
        if dropped > 0 {
            self.dropped.insert(self.tick, dropped);
        }
        self.ring.push_back((self.tick, ops));
        while self.ring.len() > RING {
            if let Some((t, _)) = self.ring.pop_front() {
                self.dropped.remove(&t);
            }
        }
        Ok(())
    }

    /// `town.snapshot`: the whole town now.
    pub fn snapshot(&mut self, r: &dyn Reader, ctx: &Ctx, facts: Option<&Facts>) -> Result<Snapshot> {
        self.refresh(r, ctx, facts)?;
        Ok(self.state.snapshot(self.cursor()))
    }

    /// `town.next`: the ops since `cursor`, merged into one answer however many ticks the page missed.
    pub fn next(&mut self, r: &dyn Reader, ctx: &Ctx, cursor: &Cursor, facts: Option<&Facts>) -> Result<Delta> {
        self.refresh(r, ctx, facts)?;
        let oldest = self.ring.front().map_or(self.tick, |(t, _)| t.saturating_sub(1));
        let stale =
            cursor.v != VERSION || cursor.epoch != self.epoch || cursor.tick > self.tick || cursor.tick < oldest;
        let mut ops: Vec<Op> = Vec::new();
        let mut lost = 0;
        if !stale {
            for (t, o) in self.ring.iter().filter(|(t, _)| *t > cursor.tick) {
                ops.extend(o.iter().cloned());
                lost += self.dropped.get(t).copied().unwrap_or(0);
            }
        }
        if stale || ops.len() > MAX_OPS {
            let snap = self.state.snapshot(self.cursor());
            return Ok(Delta { cursor: self.cursor(), ops: Vec::new(), resync: Some(Box::new(snap)), dropped: None });
        }
        // A cue a page receives late is old news: only the newest tick's cues stay.
        let newest = self.tick;
        let last_ops = self.ring.back().filter(|(t, _)| *t == newest).map_or(0, |(_, o)| o.len());
        let keep_from = ops.len() - last_ops.min(ops.len());
        let mut i = 0;
        ops.retain(|op| {
            let keep = !matches!(op, Op::Cue { .. }) || i >= keep_from;
            if !keep {
                lost += 1;
            }
            i += 1;
            keep
        });
        let dropped = (lost > 0).then_some(Dropped { cues: lost });
        Ok(Delta { cursor: self.cursor(), ops, resync: None, dropped })
    }

    /// `town.pin`: the room desk a session's new lot stands for. A home stays in its repo's district.
    pub fn desk_for(&self, resident: &str, district: &str, x: f64, z: f64) -> Result<(String, f64, f64)> {
        let v = self
            .state
            .residents
            .get(resident)
            .filter(|v| v.kind == view::ResidentKind::Session)
            .ok_or_else(|| crate::error::Error::not_found("session's home", resident))?;
        if v.district != district {
            return Err(crate::error::Error::usage(format!(
                "{}'s home stands in {}, where its repo is: a home moves along its own street only",
                v.name, v.district
            )));
        }
        let d =
            self.state.districts.get(district).ok_or_else(|| crate::error::Error::not_found("district", district))?;
        let anchor = self.cache.anchors.get(district).copied().unwrap_or((0.0, 0.0));
        let (dx, dz) = layout::desk_for((d.x, d.z), anchor, (x, z));
        Ok((v.handle.clone(), dx, dz))
    }

    /// `town.unpin`: the session's room handle.
    pub fn handle_of(&self, resident: &str) -> Result<String> {
        self.state
            .residents
            .get(resident)
            .filter(|v| v.kind == view::ResidentKind::Session)
            .map(|v| v.handle.clone())
            .ok_or_else(|| crate::error::Error::not_found("session's home", resident))
    }

    /// The core's town as the last read left it (for tests and the plaque lane).
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Ops kept, for the cost check.
    pub fn kept(&self) -> usize {
        self.ring.iter().map(|(_, o)| o.len()).sum()
    }
}

/// The cues of the events after `seq`: one talk per sender, three rings, nothing older than five seconds.
fn cues(r: &dyn Reader, ctx: &Ctx, seq: i64, st: &State) -> Result<(Vec<Cue>, u32)> {
    let q = EventQuery {
        kinds: vec![ty::MSG_SENT.into(), ty::PR_MERGED.into()],
        after_seq: Some(seq),
        limit: Some(CUE_READ),
        ..Default::default()
    };
    let (mut out, mut dropped): (Vec<Cue>, u32) = (Vec::new(), 0);
    let mut talked: BTreeMap<String, usize> = BTreeMap::new();
    let mut rings = 0;
    for e in r.events(&q)? {
        if e.ts < ctx.now.minus(CUE_FRESH) {
            dropped += 1;
            continue;
        }
        let cue = match e.kind.as_str() {
            ty::PR_MERGED => {
                let pr = e.subject.clone().unwrap_or_default();
                let who = st.residents.values().find(|v| v.work.is_some() && v.work == e.work_id).map(|v| v.id.clone());
                match who {
                    Some(who) => Cue::Shipped { who, pr },
                    None => continue,
                }
            }
            _ => {
                let m = msg::outgoing(&e);
                let from = match (&m.from_agent, &m.from_session) {
                    (Some(a), _) => crate::domain::ops::resident::helper_id(a),
                    (None, Some(s)) => crate::domain::ops::resident::session_id(s),
                    (None, None) => "owner".into(),
                };
                let text = bubble(&m.text);
                if m.to.eq_ignore_ascii_case("all") {
                    rings += 1;
                    if rings > RINGS {
                        dropped += 1;
                        continue;
                    }
                    Cue::Ring { from, id: m.id, text }
                } else {
                    let to = m.recipients.first().map(|rcp| match rcp.split_once('/') {
                        Some((_, a)) => crate::domain::ops::resident::helper_id(a),
                        None => crate::domain::ops::resident::session_id(rcp),
                    });
                    let kind = serde_json::to_value(m.kind).ok().and_then(|v| v.as_str().map(str::to_string));
                    Cue::Talk { from, to: to.unwrap_or_default(), id: m.id, kind: kind.unwrap_or_default(), text }
                }
            }
        };
        // One bubble per sender: a newer one replaces the older.
        match talked.get(cue.sender()).copied() {
            Some(i) => {
                out[i] = cue;
                dropped += 1;
            }
            None => {
                talked.insert(cue.sender().to_string(), out.len());
                out.push(cue);
            }
        }
    }
    Ok((out, dropped))
}

/// A bubble: the first line, credentials withheld, at most 80 characters.
pub fn bubble(text: &str) -> String {
    let safe = crate::domain::mask::withhold_lines(text);
    let line = safe.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if line.chars().count() <= BUBBLE {
        return line.to_string();
    }
    let cut: String = line.chars().take(BUBBLE - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The town hall's laws, newest first, revoked ones last.
pub fn law_views(r: &dyn Reader, _ctx: &Ctx) -> Result<Vec<LawView>> {
    let mut laws: Vec<LawView> = law::all(r)?
        .into_iter()
        .map(|l| LawView {
            id: l.id,
            kind: l.kind.as_string(),
            label: l.label,
            made_at: l.made_at,
            uses: l.uses,
            last_used: l.last_used,
            revoked_at: l.revoked_at,
        })
        .collect();
    laws.sort_by(|a, b| a.revoked_at.is_some().cmp(&b.revoked_at.is_some()).then(b.made_at.cmp(&a.made_at)));
    Ok(laws)
}

/// The receipts of a law: each use, what it did and when.
pub fn receipts(r: &dyn Reader, id: &str) -> Result<Vec<(Ts, String)>> {
    let q = EventQuery { kinds: vec![ty::LAW_USED.into()], subject: Some(id.to_string()), ..Default::default() };
    Ok(r.events(&q)?
        .into_iter()
        .map(|e| (e.ts, e.data.get("what").and_then(Value::as_str).unwrap_or_default().to_string()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bubble_is_one_short_line() {
        assert_eq!(bubble("\n  hello there\nsecond"), "hello there");
        let long = "a".repeat(200);
        assert_eq!(bubble(&long).chars().count(), BUBBLE);
        assert!(bubble(&long).ends_with('…'));
    }
}
