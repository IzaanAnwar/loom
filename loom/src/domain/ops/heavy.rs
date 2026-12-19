//! The measured side of heavy runs (CER-919), kept in events and meta so every session and the board read the same
//! numbers: what each kind of run cost (`lock.released` data), the runs going now with their expected peaks, the runs
//! waiting on the machine (they hold no slot, so the lock queue alone hid them on 19 Dec), the last measured room for
//! builders, and the last reclaim scan.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::domain::build_cost::{BuildCost, Sample, estimate};
use crate::domain::event::ty;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

const RUNNING: &str = "heavy.running.";
const WAITING: &str = "heavy.waiting.";
const ROOM: &str = "capacity.room";
const RECLAIM: &str = "capacity.reclaim";
const TARGETS: &str = "heavy.targets";
/// Cargo target folders remembered; the oldest drops out past this.
const MAX_TARGETS: usize = 64;
/// How many finished heavy runs costs are learned from (a kind uses its latest few of them).
const HISTORY: usize = 200;
/// A machine waiter refreshes its record every few seconds; one this quiet is gone.
const WAIT_STALE: Duration = Duration::from_secs(120);
/// A builder room older than this was measured on a machine that has moved on: it limits nothing.
const ROOM_FRESH: Duration = Duration::from_secs(600);

/// The finished heavy runs' measurements, newest first.
pub fn samples(r: &dyn Reader) -> Result<Vec<Sample>> {
    let q = EventQuery {
        kinds: vec![ty::LOCK_RELEASED.into()],
        subject: Some("heavy".into()),
        newest_first: true,
        limit: Some(HISTORY),
        ..Default::default()
    };
    Ok(r.events(&q)?
        .into_iter()
        .filter_map(|e| {
            let s: Sample = serde_json::from_value(e.data.get("usage")?.clone()).ok()?;
            Some(Sample { at: Some(e.ts), ..s })
        })
        .collect())
}

pub fn cost(r: &dyn Reader, kind: &str, now: Ts) -> Result<BuildCost> {
    Ok(estimate(&samples(r)?, kind, now))
}

/// What one more builder's build is taken to cost: the largest measured kind of any repo, cold ones included. The
/// plan said the largest warm kind; a new builder usually works in a new worktree whose first build is cold, so the
/// cold peak is the one it meets (conservative by design, C10 of review r1).
pub fn per_builder(r: &dyn Reader, now: Ts) -> Result<BuildCost> {
    Ok(estimate(&samples(r)?, "a builder's build", now))
}

fn key(prefix: &str, pid: i64, host: &str) -> String {
    format!("{prefix}{pid}@{host}")
}

/// A heavy run admitted: its kind's cost, reserved from the moment it is admitted (C2 of review r1: written in the
/// transaction that admits it, so the next waiter's admission already counts it, before its command even starts), and
/// the free disk then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunningRun {
    pub pid: i64,
    pub host: String,
    /// The command's process group; 0 until it started.
    pub child_pid: i64,
    pub cost: BuildCost,
    pub disk_free_start: u64,
    /// When it was admitted. Old records have none and count as the earliest.
    #[serde(default)]
    pub since: Option<Ts>,
}

pub fn start_running(tx: &mut dyn Tx, run: &RunningRun) -> Result<()> {
    tx.set_meta(&key(RUNNING, run.pid, &run.host), &serde_json::to_string(run)?)
}

/// The run's command started as process group `child_pid`.
pub fn started(tx: &mut dyn Tx, pid: i64, host: &str, child_pid: i64) -> Result<()> {
    let k = key(RUNNING, pid, host);
    let Some(mut run) = tx.meta(&k)?.and_then(|v| serde_json::from_str::<RunningRun>(&v).ok()) else { return Ok(()) };
    run.child_pid = child_pid;
    tx.set_meta(&k, &serde_json::to_string(&run)?)
}

pub fn stop_running(tx: &mut dyn Tx, pid: i64, host: &str) -> Result<()> {
    tx.delete_meta(&key(RUNNING, pid, host))
}

/// The heavy runs admitted and not ended, earliest first: only those whose lease is still held, so one whose loom died
/// counts no longer.
pub fn running(r: &dyn Reader, now: Ts) -> Result<Vec<RunningRun>> {
    let held = super::lock::held(r, "heavy", now)?;
    let mut out: Vec<RunningRun> = r
        .meta_prefix(RUNNING)?
        .into_iter()
        .filter_map(|(_, v)| serde_json::from_str::<RunningRun>(&v).ok())
        .filter(|run| held.iter().any(|l| l.pid == run.pid && l.host == run.host))
        .collect();
    out.sort_by_key(|run| run.since);
    Ok(out)
}

/// Deletes the records a killed loom left (C11 of review r1): admitted runs whose lease is no longer held, and machine
/// waiters quiet for longer than `WAIT_STALE`. Reads skip them already; this keeps them from piling up.
pub fn sweep(tx: &mut dyn Tx, now: Ts) -> Result<usize> {
    let held = super::lock::held(&*tx, "heavy", now)?;
    let mut gone = Vec::new();
    for (k, v) in tx.meta_prefix(RUNNING)? {
        let live = serde_json::from_str::<RunningRun>(&v)
            .is_ok_and(|run| held.iter().any(|l| l.pid == run.pid && l.host == run.host));
        if !live {
            gone.push(k);
        }
    }
    for (k, v) in tx.meta_prefix(WAITING)? {
        if serde_json::from_str::<MachineWait>(&v).map_or(true, |w| w.seen_at < now.minus(WAIT_STALE)) {
            gone.push(k);
        }
    }
    for k in &gone {
        tx.delete_meta(k)?;
    }
    Ok(gone.len())
}

/// A heavy run waiting for the machine, and the measurement that holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MachineWait {
    pub pid: i64,
    pub host: String,
    pub command: String,
    pub cost: BuildCost,
    pub why: String,
    pub since: Ts,
    pub seen_at: Ts,
}

pub fn wait_on_machine(tx: &mut dyn Tx, w: &MachineWait) -> Result<()> {
    tx.set_meta(&key(WAITING, w.pid, &w.host), &serde_json::to_string(w)?)
}

pub fn stop_waiting(tx: &mut dyn Tx, pid: i64, host: &str) -> Result<()> {
    tx.delete_meta(&key(WAITING, pid, host))
}

/// The runs waiting on the machine now, longest waiting first.
pub fn machine_waiters(r: &dyn Reader, now: Ts) -> Result<Vec<MachineWait>> {
    let mut out: Vec<MachineWait> = r
        .meta_prefix(WAITING)?
        .into_iter()
        .filter_map(|(_, v)| serde_json::from_str::<MachineWait>(&v).ok())
        .filter(|w| w.seen_at >= now.minus(WAIT_STALE))
        .collect();
    out.sort_by_key(|w| w.since);
    Ok(out)
}

/// The builders the machine had room for when last measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    pub at: Ts,
    /// Builders live on the laptop then.
    pub live: u32,
    /// How many more fit then.
    pub extra: u32,
    pub why: String,
}

impl Room {
    /// Builders the laptop takes in all.
    pub fn limit(&self) -> u32 {
        self.live + self.extra
    }
}

pub fn set_room(tx: &mut dyn Tx, room: Option<&Room>) -> Result<()> {
    match room {
        Some(room) => tx.set_meta(ROOM, &serde_json::to_string(room)?),
        None => tx.delete_meta(ROOM),
    }
}

/// The measured room, while it is fresh.
pub fn room(r: &dyn Reader, now: Ts) -> Result<Option<Room>> {
    let room = r.meta(ROOM)?.and_then(|v| serde_json::from_str::<Room>(&v).ok());
    Ok(room.filter(|room| room.at >= now.minus(ROOM_FRESH)))
}

/// What the last reclaim scan found in loom's build folders.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReclaimScan {
    pub at: Option<Ts>,
    /// Bytes loom can prove unused, by owning worktree.
    pub reclaimable: BTreeMap<String, u64>,
    /// Bytes of build units no ledger names: kept, and shown so the owner sees them.
    pub owner_unknown: u64,
}

pub fn set_reclaim_scan(tx: &mut dyn Tx, scan: &ReclaimScan) -> Result<()> {
    tx.set_meta(RECLAIM, &serde_json::to_string(scan)?)
}

pub fn reclaim_scan(r: &dyn Reader) -> Result<Option<ReclaimScan>> {
    Ok(r.meta(RECLAIM)?.and_then(|v| serde_json::from_str(&v).ok()))
}

/// Remembers a Cargo target folder a heavy run built into, so reclaim knows the folders that hold loom's builds.
pub fn note_target(tx: &mut dyn Tx, path: &str) -> Result<()> {
    let mut known = targets(&*tx)?;
    if known.first().is_some_and(|p| p == path) {
        return Ok(());
    }
    known.retain(|p| p != path);
    known.insert(0, path.to_string());
    known.truncate(MAX_TARGETS);
    tx.set_meta(TARGETS, &serde_json::to_string(&known)?)
}

/// The target folders heavy runs built into, most recent first.
pub fn targets(r: &dyn Reader) -> Result<Vec<String>> {
    Ok(r.meta(TARGETS)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::build_cost::Basis;

    /// C11 (review r1): the records a killed loom left are deleted, not only skipped; a live waiter's stays.
    #[test]
    fn a_killed_looms_records_are_swept() {
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-heavy-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let cost = BuildCost::unknown("k");
        let run = RunningRun { pid: 7, host: "h".into(), child_pid: 8, cost: cost.clone(), disk_free_start: 1, since: Some(now) };
        let wait = |pid: i64, seen_at: Ts| MachineWait {
            pid,
            host: "h".into(),
            command: "cargo test".into(),
            cost: cost.clone(),
            why: "disk".into(),
            since: seen_at,
            seen_at,
        };
        let swept = db
            .write(|tx| {
                start_running(tx, &run)?;
                wait_on_machine(tx, &wait(1, now.minus(Duration::from_secs(600))))?;
                wait_on_machine(tx, &wait(2, now))?;
                sweep(tx, now)
            })
            .unwrap();
        assert_eq!(swept, 2, "the run with no lease and the quiet waiter");
        let left = db.read(|r| r.meta_prefix("heavy.")).unwrap();
        assert_eq!(left.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["heavy.waiting.2@h"]);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_room_counts_the_builders_live_when_it_was_measured() {
        let at: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let room = Room { at, live: 2, extra: 3, why: String::new() };
        assert_eq!(room.limit(), 5);
        let w = MachineWait {
            pid: 1,
            host: "h".into(),
            command: "cargo test".into(),
            cost: BuildCost { kind: "k".into(), disk_peak: 1, disk_growth: 0, memory_peak: 2, basis: Basis::Measured { runs: 1 } },
            why: "swap".into(),
            since: at,
            seen_at: at,
        };
        let back: MachineWait = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back, w);
    }
}
