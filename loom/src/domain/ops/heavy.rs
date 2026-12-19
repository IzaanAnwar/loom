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
/// When loom last freed space in each target folder (review r3, D6).
const RECLAIMED: &str = "heavy.reclaimed";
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

/// A heavy run admitted: its kind's cost, reserved from the moment it is admitted (written in the transaction that
/// admits it, so the next waiter's admission already counts it, before its command even starts).
///
/// What it still needs is charged by what it writes, never by free disk (review r2, C14/C15): free disk is the whole
/// volume's, and every way of splitting its fall among runs either credited a run with another's bytes or with an
/// outside fill (Docker, a download, the swap file). A run that holds a Cargo target folder is charged its peak less
/// the folder's growth since it was admitted; runs that take turns in a folder are the only ones writing it. A run
/// with no target folder keeps its whole peak reserved until it ends.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunningRun {
    pub pid: i64,
    pub host: String,
    /// The command's process group; 0 until it started.
    pub child_pid: i64,
    pub cost: BuildCost,
    /// Free disk when it was admitted, for the record.
    pub disk_free_start: u64,
    /// When it was admitted. Old records have none and count as the earliest.
    #[serde(default)]
    pub since: Option<Ts>,
    /// The Cargo target folder it holds and writes, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// The folder's size in bytes when it was admitted, or when another run of the folder ended since (a run ending
    /// never credits another with what it wrote).
    #[serde(default)]
    pub target_start: u64,
    /// The folder's size as this run last measured it (every few seconds while it runs).
    #[serde(default)]
    pub target_size: u64,
    /// Another run of the same folder went while this one did, so its measured growth holds that run's bytes too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shared: bool,
}

/// Reserves an admitted run. Runs of the same target folder going now and this one mark each other `shared`.
pub fn start_running(tx: &mut dyn Tx, run: &RunningRun) -> Result<()> {
    let mut run = run.clone();
    if let Some(target) = run.target.clone() {
        for (k, v) in tx.meta_prefix(RUNNING)? {
            let Ok(mut other) = serde_json::from_str::<RunningRun>(&v) else { continue };
            if other.target.as_deref() == Some(target.as_str()) && !(other.pid == run.pid && other.host == run.host) {
                run.shared = true;
                other.shared = true;
                tx.set_meta(&k, &serde_json::to_string(&other)?)?;
            }
        }
    }
    tx.set_meta(&key(RUNNING, run.pid, &run.host), &serde_json::to_string(&run)?)
}

/// The earliest admission of the runs holding each target folder now (whatever their liveness: reclaim errs on
/// keeping).
pub fn admitted_by_target(r: &dyn Reader, now: Ts) -> Result<BTreeMap<String, Ts>> {
    let mut out: BTreeMap<String, Ts> = BTreeMap::new();
    for run in running(r, now, &|_| true)? {
        let (Some(t), Some(since)) = (run.target, run.since) else { continue };
        let e = out.entry(t).or_insert(since);
        *e = (*e).min(since);
    }
    Ok(out)
}

/// One admitted run's record.
pub fn get(r: &dyn Reader, pid: i64, host: &str) -> Result<Option<RunningRun>> {
    Ok(r.meta(&key(RUNNING, pid, host))?.and_then(|v| serde_json::from_str(&v).ok()))
}

fn update(tx: &mut dyn Tx, pid: i64, host: &str, f: impl FnOnce(&mut RunningRun)) -> Result<()> {
    let k = key(RUNNING, pid, host);
    let Some(mut run) = tx.meta(&k)?.and_then(|v| serde_json::from_str::<RunningRun>(&v).ok()) else { return Ok(()) };
    f(&mut run);
    tx.set_meta(&k, &serde_json::to_string(&run)?)
}

/// The run's command started as process group `child_pid`.
pub fn started(tx: &mut dyn Tx, pid: i64, host: &str, child_pid: i64) -> Result<()> {
    update(tx, pid, host, |run| run.child_pid = child_pid)
}

/// The run measured its target folder at `size` bytes.
pub fn note_size(tx: &mut dyn Tx, pid: i64, host: &str, size: u64) -> Result<()> {
    update(tx, pid, host, |run| run.target_size = size)
}

/// The run ended: its reservation goes. The other runs of its target folder start counting their writes again from
/// the folder's size now (`final_size` as the ending run measured it, or the largest size any of them saw): what the
/// ended run wrote after they were admitted is not theirs (C15 of review r2, the hand-off).
pub fn stop_running(tx: &mut dyn Tx, pid: i64, host: &str, final_size: Option<u64>) -> Result<()> {
    let k = key(RUNNING, pid, host);
    let ended = tx.meta(&k)?.and_then(|v| serde_json::from_str::<RunningRun>(&v).ok());
    tx.delete_meta(&k)?;
    let Some(target) = ended.as_ref().and_then(|r| r.target.clone()) else { return Ok(()) };
    let mut same: Vec<(String, RunningRun)> = tx
        .meta_prefix(RUNNING)?
        .into_iter()
        .filter_map(|(k, v)| Some((k, serde_json::from_str::<RunningRun>(&v).ok()?)))
        .filter(|(_, r)| r.target.as_deref() == Some(target.as_str()))
        .collect();
    let seen = same.iter().map(|(_, r)| r.target_size).chain(ended.map(|r| r.target_size)).max().unwrap_or(0);
    let now = final_size.unwrap_or(0).max(seen);
    for (k, run) in &mut same {
        run.target_start = run.target_start.max(now);
        run.target_size = run.target_size.max(now);
        tx.set_meta(k, &serde_json::to_string(run)?)?;
    }
    Ok(())
}

/// The heavy runs admitted and not ended, earliest first: only those whose lease is still held and whose loom or
/// command `alive` says is alive (C21 of review r2: a killed loom's reservation stops counting at once, not when its
/// lease runs out).
pub fn running(r: &dyn Reader, now: Ts, alive: &dyn Fn(&RunningRun) -> bool) -> Result<Vec<RunningRun>> {
    let held = super::lock::held(r, "heavy", now)?;
    let mut out: Vec<RunningRun> = r
        .meta_prefix(RUNNING)?
        .into_iter()
        .filter_map(|(_, v)| serde_json::from_str::<RunningRun>(&v).ok())
        .filter(|run| held.iter().any(|l| l.pid == run.pid && l.host == run.host) && alive(run))
        .collect();
    out.sort_by_key(|run| run.since);
    Ok(out)
}

/// Deletes the records a killed loom left: admitted runs whose lease is no longer held or whose processes are gone,
/// and machine waiters quiet for longer than `WAIT_STALE`. Reads skip them already; this keeps them from piling up.
pub fn sweep(tx: &mut dyn Tx, now: Ts, alive: &dyn Fn(&RunningRun) -> bool) -> Result<usize> {
    let live: Vec<(i64, String)> = running(&*tx, now, alive)?.into_iter().map(|r| (r.pid, r.host)).collect();
    let mut gone = Vec::new();
    for (k, v) in tx.meta_prefix(RUNNING)? {
        let kept = serde_json::from_str::<RunningRun>(&v).is_ok_and(|run| live.contains(&(run.pid, run.host)));
        if !kept {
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
    /// It waits for another worktree's run to leave its Cargo target folder, not for the machine: it holds back no
    /// builder (C20 of review r2).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub target_busy: bool,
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

/// How many heavy runs wait on the machine itself (disk, memory, swap): those hold back every new builder. A run that
/// waits only for another worktree's run to leave its target folder holds back none (C20 of review r2).
pub fn waiting_on_room(r: &dyn Reader, now: Ts) -> Result<usize> {
    Ok(machine_waiters(r, now)?.iter().filter(|w| !w.target_busy).count())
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
    /// The largest Cargo target folders loom knows and their bytes, largest first: named when a run waits for disk.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<(String, u64)>,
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

fn reclaims(r: &dyn Reader) -> Result<BTreeMap<String, Ts>> {
    Ok(r.meta(RECLAIMED)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

/// loom freed `freed` bytes per target folder in a reclaim that started at `started`. Each run admitted before it had
/// free disk lower by that much than the disk shows now, so its free disk at admission goes up by the total: what it
/// wrote since still shows as free disk's fall (`admission::still_needed`), and the room reclaim made goes to the
/// waiter. Each folder notes the time, so a run measured meanwhile is not taken as clean (review r3, D6).
pub fn reclaimed(tx: &mut dyn Tx, started: Ts, now: Ts, freed: &[(String, u64)]) -> Result<()> {
    let total: u64 = freed.iter().map(|(_, b)| b).sum();
    if total == 0 {
        return Ok(());
    }
    for (k, v) in tx.meta_prefix(RUNNING)? {
        let Ok(mut run) = serde_json::from_str::<RunningRun>(&v) else { continue };
        if run.since.is_none_or(|s| s < started) {
            run.disk_free_start = run.disk_free_start.saturating_add(total);
            tx.set_meta(&k, &serde_json::to_string(&run)?)?;
        }
    }
    let mut at = reclaims(&*tx)?;
    for (target, bytes) in freed {
        if *bytes > 0 {
            at.insert(target.clone(), now);
        }
    }
    let keep: Vec<String> = targets(&*tx)?;
    at.retain(|t, _| keep.contains(t) || freed.iter().any(|(f, _)| f == t));
    tx.set_meta(RECLAIMED, &serde_json::to_string(&at)?)
}

/// Whether loom freed space since `since` in `folder`, or in any folder when None.
pub fn reclaimed_since(r: &dyn Reader, folder: Option<&str>, since: Ts) -> Result<bool> {
    let at = reclaims(r)?;
    Ok(match folder {
        Some(f) => at.get(f).is_some_and(|t| *t >= since),
        None => at.values().any(|t| *t >= since),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::build_cost::Basis;

    const GB: u64 = 1 << 30;

    fn run(pid: i64, cost: BuildCost, target: Option<&str>, size: u64, since: Ts) -> RunningRun {
        RunningRun {
            pid,
            host: "h".into(),
            child_pid: pid + 100,
            cost,
            disk_free_start: 0,
            since: Some(since),
            target: target.map(str::to_string),
            target_start: size,
            target_size: size,
            shared: false,
        }
    }

    fn temp_db(name: &str) -> (std::path::PathBuf, crate::store::Db) {
        let dir = std::env::temp_dir().join(format!("loom-heavy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        (dir, db)
    }

    /// C15 (review r2), the hand-off: two runs of one target folder; A wrote the folder from 2 to 5 GB and ended. B is
    /// re-based to 5 GB, so A's 3 GB never count as B's progress, and a run of another folder is left alone.
    #[test]
    fn a_run_ending_never_credits_another_with_its_writes() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("handoff");
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let cost = BuildCost::unknown("k");
        let left = db
            .write(|tx| {
                start_running(tx, &run(1, cost.clone(), Some("/t"), 2 * GB, now))?;
                start_running(tx, &run(2, cost.clone(), Some("/t"), 2 * GB, now))?;
                start_running(tx, &run(3, cost.clone(), Some("/u"), GB, now))?;
                note_size(tx, 1, "h", 5 * GB)?;
                note_size(tx, 2, "h", 4 * GB)?;
                stop_running(tx, 1, "h", Some(5 * GB))?;
                let runs: Vec<RunningRun> = tx
                    .meta_prefix(RUNNING)?
                    .into_iter()
                    .map(|(_, v)| serde_json::from_str(&v).unwrap())
                    .collect();
                Ok(runs)
            })
            .unwrap();
        let by = |pid: i64| left.iter().find(|r| r.pid == pid).cloned().unwrap();
        assert!(left.iter().all(|r| r.pid != 1), "the ended run's reservation goes");
        assert_eq!((by(2).target_start, by(2).target_size), (5 * GB, 5 * GB), "re-based to the folder's size now");
        assert!(by(2).shared, "its growth held another run's bytes");
        assert_eq!((by(3).target_start, by(3).target_size, by(3).shared), (GB, GB, false), "another folder's run is untouched");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Review r3 (D6): loom freeing space in a folder marks it, so a run measured meanwhile by that folder (or by free
    /// disk, anywhere) is not taken as clean; and runs admitted before the reclaim have their free disk at admission
    /// raised by what it freed, so the room it made is the waiter's and not a running build's progress (D5's cap).
    #[test]
    fn a_reclaim_marks_its_folders_and_lifts_earlier_runs_free_disk() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("reclaimed");
        let t0: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let t1: Ts = "2026-12-19T09:05:00Z".parse().unwrap();
        let t2: Ts = "2026-12-19T09:06:00Z".parse().unwrap();
        let cost = BuildCost::unknown("k");
        let (before, after, marks) = db
            .write(|tx| {
                let mut early = run(1, cost.clone(), Some("/t"), GB, t0);
                early.disk_free_start = 10 * GB;
                start_running(tx, &early)?;
                let mut late = run(2, cost.clone(), Some("/u"), GB, t2);
                late.disk_free_start = 12 * GB;
                start_running(tx, &late)?;
                let before = (reclaimed_since(&*tx, Some("/t"), t0)?, reclaimed_since(&*tx, None, t0)?);
                reclaimed(tx, t1, t2, &[("/t".into(), 2 * GB), ("/u".into(), 0)])?;
                let after = (get(&*tx, 1, "h")?.unwrap().disk_free_start, get(&*tx, 2, "h")?.unwrap().disk_free_start);
                let marks = (
                    reclaimed_since(&*tx, Some("/t"), t0)?,
                    reclaimed_since(&*tx, Some("/u"), t0)?,
                    reclaimed_since(&*tx, None, t0)?,
                    reclaimed_since(&*tx, Some("/t"), "2026-12-19T09:07:00Z".parse().unwrap())?,
                );
                Ok((before, after, marks))
            })
            .unwrap();
        assert_eq!(before, (false, false), "nothing freed yet");
        assert_eq!(after, (12 * GB, 12 * GB), "the run admitted before the reclaim gains its 2 GB; the later one doesn't");
        assert_eq!(marks, (true, false, true, false), "only the folder it freed in, and only since");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C21 (review r2): a run whose loom and command are gone stops counting at once, before its lease runs out, and
    /// sweep deletes its record.
    #[test]
    fn a_dead_runs_reservation_stops_counting_before_its_lease_ends() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("dead");
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let cost = BuildCost::unknown("k");
        let (counted, swept, kept) = db
            .write(|tx| {
                let ctx = caller.resolve(&*tx, &cfg, now, crate::domain::model::Source::Cli)?;
                let claim = super::super::lock::Claim {
                    domain: "heavy",
                    ttl: Duration::from_secs(1800),
                    pid: 1,
                    host: "h",
                    command: "cargo test",
                };
                super::super::lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
                start_running(tx, &run(1, cost.clone(), None, 0, now))?;
                let alive_all = running(&*tx, now, &|_| true)?.len();
                let dead = |r: &RunningRun| r.pid != 1;
                let counted = (alive_all, running(&*tx, now, &dead)?.len());
                let swept = sweep(tx, now, &dead)?;
                Ok((counted, swept, tx.meta_prefix(RUNNING)?.len()))
            })
            .unwrap();
        assert_eq!(counted, (1, 0), "held lease, dead processes: not counted");
        assert_eq!((swept, kept), (1, 0));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C11 (review r1): the records a killed loom left are deleted, not only skipped; a live waiter's stays.
    #[test]
    fn a_killed_looms_records_are_swept() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("sweep");
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let cost = BuildCost::unknown("k");
        let run = run(7, cost.clone(), None, 0, now);
        let wait = |pid: i64, seen_at: Ts| MachineWait {
            pid,
            host: "h".into(),
            command: "cargo test".into(),
            cost: cost.clone(),
            why: "disk".into(),
            since: seen_at,
            seen_at,
            target_busy: false,
        };
        let swept = db
            .write(|tx| {
                start_running(tx, &run)?;
                wait_on_machine(tx, &wait(1, now.minus(Duration::from_secs(600))))?;
                wait_on_machine(tx, &wait(2, now))?;
                sweep(tx, now, &|_| true)
            })
            .unwrap();
        assert_eq!(swept, 2, "the run with no lease and the quiet waiter");
        let left = db.read(|r| r.meta_prefix("heavy.")).unwrap();
        assert_eq!(left.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["heavy.waiting.2@h"]);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C20 (review r2): a run waiting for another worktree's target folder is shown, but holds back no builder.
    #[test]
    fn a_target_wait_holds_back_no_builder() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("target-wait");
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let wait = |pid: i64, target_busy: bool| MachineWait {
            pid,
            host: "h".into(),
            command: "cargo test".into(),
            cost: BuildCost::unknown("k"),
            why: "in use".into(),
            since: now,
            seen_at: now,
            target_busy,
        };
        let (shown, holding) = db
            .write(|tx| {
                wait_on_machine(tx, &wait(1, true))?;
                let one = (machine_waiters(&*tx, now)?.len(), waiting_on_room(&*tx, now)?);
                wait_on_machine(tx, &wait(2, false))?;
                Ok((one, waiting_on_room(&*tx, now)?))
            })
            .unwrap();
        assert_eq!(shown, (1, 0), "listed for `loom coord`, not counted against builders");
        assert_eq!(holding, 1, "a run the disk holds back still counts");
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
            cost: BuildCost { kind: "k".into(), disk_peak: 1, disk_growth: 0, memory_peak: 2, basis: Basis::Measured { runs: 1, less_exact: false } },
            why: "swap".into(),
            since: at,
            seen_at: at,
            target_busy: true,
        };
        let back: MachineWait = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back, w);
    }
}
