//! The measured side of heavy runs, kept in events and meta so every session and the board read the same
//! numbers: what each repo's runs cost (`lock.released` data), the runs going now with their expected peaks, the runs
//! waiting on the machine (they hold no slot, so the lock queue alone hides them), the last measured room for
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
/// How many finished heavy runs costs are learned from.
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

/// What a run of `repo` costs now, into the warm shared folder `shared` when it builds into one.
pub fn cost(r: &dyn Reader, repo: &str, shared: Option<&str>, now: Ts) -> Result<BuildCost> {
    Ok(estimate(&samples(r)?, repo, shared, now))
}

/// What one more builder's build is taken to cost: the largest growth of a warm shared folder when any was measured
/// (a new builder's worktree builds into its repo's shared folder), else the largest fresh build of any repo.
pub fn per_builder(r: &dyn Reader, now: Ts) -> Result<BuildCost> {
    let samples = samples(r)?;
    let shared: Vec<Sample> = samples.iter().filter(|s| s.shared.is_some()).cloned().collect();
    let largest = shared
        .iter()
        .max_by_key(|s| s.disk_peak)
        .map(|s| estimate(&shared, s.repo(), s.shared.as_deref(), now))
        .filter(|c| c.is_known());
    Ok(largest.unwrap_or_else(|| estimate(&samples, "a builder's build", None, now)))
}

fn key(prefix: &str, pid: i64, host: &str) -> String {
    format!("{prefix}{pid}@{host}")
}

/// A heavy run admitted: its cost, reserved whole from the moment it is admitted until it ends (written in the
/// transaction that admits it, so the next waiter's admission already counts it, before its command even starts).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunningRun {
    pub pid: i64,
    pub host: String,
    /// The command's process group; 0 until it started.
    pub child_pid: i64,
    pub cost: BuildCost,
    /// When it was admitted. Old records have none and count as the earliest.
    #[serde(default)]
    pub since: Option<Ts>,
}

/// Reserves an admitted run.
pub fn start_running(tx: &mut dyn Tx, run: &RunningRun) -> Result<()> {
    tx.set_meta(&key(RUNNING, run.pid, &run.host), &serde_json::to_string(run)?)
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

/// The run ended: its reservation goes.
pub fn stop_running(tx: &mut dyn Tx, pid: i64, host: &str) -> Result<()> {
    tx.delete_meta(&key(RUNNING, pid, host))
}

/// The heavy runs admitted and not ended, earliest first: those whose loom or command `alive` says is alive and whose
/// lease is held, or ran out on this host (`here`) while the command still runs. A run whose loom and command are both
/// gone stops counting at once, not when its lease runs out.
pub fn running(r: &dyn Reader, now: Ts, here: &str, alive: &dyn Fn(&RunningRun) -> bool) -> Result<Vec<RunningRun>> {
    let leases: Vec<_> = super::lock::held_live(r, "heavy", now, &|l| l.host == here)?;
    let mut out: Vec<RunningRun> = r
        .meta_prefix(RUNNING)?
        .into_iter()
        .filter_map(|(_, v)| serde_json::from_str::<RunningRun>(&v).ok())
        .filter(|run| leases.iter().any(|l| l.pid == run.pid && l.host == run.host) && alive(run))
        .collect();
    out.sort_by_key(|run| run.since);
    Ok(out)
}

/// Deletes the records a killed loom left: admitted runs whose lease is no longer held or whose processes are gone,
/// and machine waiters quiet for longer than `WAIT_STALE`. Reads skip them already; this keeps them from piling up.
pub fn sweep(tx: &mut dyn Tx, now: Ts, here: &str, alive: &dyn Fn(&RunningRun) -> bool) -> Result<usize> {
    let live: Vec<(i64, String)> = running(&*tx, now, here, alive)?.into_iter().map(|r| (r.pid, r.host)).collect();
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
    /// builder.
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
/// waits only for another worktree's run to leave its target folder holds back none.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::build_cost::Basis;

    fn run(pid: i64, cost: BuildCost, since: Ts) -> RunningRun {
        RunningRun { pid, host: "h".into(), child_pid: pid + 100, cost, since: Some(since) }
    }

    fn temp_db(name: &str) -> (std::path::PathBuf, crate::store::Db) {
        let dir = std::env::temp_dir().join(format!("loom-heavy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        (dir, db)
    }

    /// A new builder's build is priced by a warm shared folder's growth once one was measured, else by the largest
    /// fresh build of any repo.
    #[test]
    fn a_new_builder_costs_a_warm_shared_build_once_one_was_measured() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("per-builder");
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let released = |db: &mut crate::store::Db, s: Sample| {
            db.write(|tx| {
                let ctx = caller.resolve(&*tx, &cfg, now, crate::domain::model::Source::Cli)?;
                let claim = super::super::lock::Claim {
                    domain: "heavy",
                    ttl: Duration::from_secs(60),
                    pid: 7,
                    host: "h",
                    command: "cargo test",
                };
                super::super::lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
                super::super::lock::release(tx, &ctx, "heavy", 7, "h", Some(0), Some(serde_json::to_value(&s).unwrap()))
            })
            .unwrap()
        };
        let gb = 1u64 << 30;
        released(&mut db, Sample { repo: "loom".into(), disk_peak: 6 * gb, ..Default::default() });
        let fresh = db.read(|r| per_builder(r, now)).unwrap();
        assert_eq!((fresh.disk_peak, matches!(fresh.basis, Basis::Machine { .. })), (6 * gb, true));
        released(
            &mut db,
            Sample { repo: "loom".into(), disk_peak: gb, shared: Some("/c/loom".into()), ..Default::default() },
        );
        let warm = db.read(|r| per_builder(r, now)).unwrap();
        assert_eq!((warm.disk_peak, matches!(warm.basis, Basis::Shared { .. })), (gb, true));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A run whose loom and command are gone stops counting at once, before its lease runs out, and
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
                start_running(tx, &run(1, cost.clone(), now))?;
                let alive_all = running(&*tx, now, "h", &|_| true)?.len();
                let dead = |r: &RunningRun| r.pid != 1;
                let counted = (alive_all, running(&*tx, now, "h", &dead)?.len());
                let swept = sweep(tx, now, "h", &dead)?;
                Ok((counted, swept, tx.meta_prefix(RUNNING)?.len()))
            })
            .unwrap();
        assert_eq!(counted, (1, 0), "held lease, dead processes: not counted");
        assert_eq!((swept, kept), (1, 0));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A killed loom renews nothing, but while its command runs its reservation still counts, past the lease, up to
    /// the ceiling; once the command is gone, or the ceiling passed, it stops.
    #[test]
    fn a_killed_looms_running_command_keeps_its_reservation() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("killed");
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        db.write(|tx| {
            let ctx = caller.resolve(&*tx, &cfg, now, crate::domain::model::Source::Cli)?;
            let claim = super::super::lock::Claim {
                domain: "heavy",
                ttl: Duration::from_secs(60),
                pid: 1,
                host: "h",
                command: "cargo test",
            };
            super::super::lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
            super::super::lock::set_child(tx, "heavy", 1, "h", 101)?;
            start_running(tx, &run(1, BuildCost::unknown("k"), now))
        })
        .unwrap();
        let mut counted = |at: Ts, alive: bool| db.read(|r| running(r, at, "h", &|_| alive)).unwrap().len();
        let later = now.plus(Duration::from_secs(600));
        assert_eq!(counted(later, true), 1, "the lease ran out, but the command runs: it still reserves");
        assert_eq!(counted(later, false), 0, "its command is gone");
        let past = now.plus(super::super::lock::COMMAND_CEILING + Duration::from_secs(60));
        assert_eq!(counted(past, true), 0, "past the ceiling it no longer counts");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The records a killed loom left are deleted, not only skipped; a live waiter's stays.
    #[test]
    fn a_killed_looms_records_are_swept() {
        use crate::store::Store;
        let (dir, mut db) = temp_db("sweep");
        let now: Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let cost = BuildCost::unknown("k");
        let run = run(7, cost.clone(), now);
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
                sweep(tx, now, "h", &|_| true)
            })
            .unwrap();
        assert_eq!(swept, 2, "the run with no lease and the quiet waiter");
        let left = db.read(|r| r.meta_prefix("heavy.")).unwrap();
        assert_eq!(left.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), vec!["heavy.waiting.2@h"]);
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A run waiting for another worktree's target folder is shown, but holds back no builder.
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
            cost: BuildCost { repo: "k".into(), disk_peak: 1, memory_peak: 2, basis: Basis::Repo { runs: 1 } },
            why: "swap".into(),
            since: at,
            seen_at: at,
            target_busy: true,
        };
        let back: MachineWait = serde_json::from_str(&serde_json::to_string(&w).unwrap()).unwrap();
        assert_eq!(back, w);
    }
}
