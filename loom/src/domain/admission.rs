//! Whether a heavy run, or one more builder, may start, from what the machine measures and what builds measurably
//! cost (CER-919). A fixed "4 builders, 2 heavy runs" was a copied number: on 19 Dec slots were never the limit, disk
//! and memory were. A run is admitted when free disk, less its measured peak and what the running builds still have to
//! take, stays above the owner's floor (`guard.min_disk_gb`), and free memory covers the same peaks, with the owner's
//! swap, memory and load limits as before. The builder count is what fits after that, not a setting.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::build_cost::{BuildCost, gb};
use super::health::{Facts, GuardConfig, Need, Verdict, admit_needing};

/// A heavy run admitted and not ended: its kind's measured cost, free disk when it was admitted (raised by what loom
/// reclaimed since), the Cargo target folder it is charged by (only one loom knows by construction is the run's) with
/// the folder's size when it was admitted and as last measured, and its process tree's memory now (0 before its
/// command started).
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub cost: BuildCost,
    pub disk_free_start: u64,
    pub target: Option<String>,
    pub target_start: u64,
    pub target_size: u64,
    pub memory_used: u64,
}

/// What the running builds have yet to take on top of what the machine shows now, `free_now` being its free disk.
///
/// loom is exact only where it knows by construction (review r3): a run is credited with what it already wrote only
/// when it is charged by a folder loom handed it and it alone writes (runs of one folder take turns with every other
/// worktree, so the folder's growth since the earliest of them was admitted is theirs together, counted once). Any
/// other run keeps its whole peak reserved until it ends: over-reserving costs a wait, under-reserving breaks the
/// owner's floor. Free disk is never split among runs: an outside fill (Docker, a download, the swap file) lowers the
/// room at once and is no run's progress (review r2, C15). And a run is never credited with more than free disk fell
/// since it was admitted: bytes the reading of free disk doesn't show yet are not in it to credit (review r3, D5).
/// Memory is per process group: each run's own tree counts against its own peak.
fn still_needed(running: &[Running], free_now: Option<u64>) -> Need {
    let fell = |r: &Running| free_now.map_or(0, |f| r.disk_free_start.saturating_sub(f));
    let mut by_target: BTreeMap<&str, (u64, u64, u64, u64)> = BTreeMap::new();
    let mut peaks = 0u64;
    for r in running {
        peaks += r.cost.disk_peak;
        if let Some(t) = &r.target {
            let (group, start, size, fall) = by_target.entry(t.as_str()).or_insert((0, u64::MAX, 0, 0));
            *group += r.cost.disk_peak;
            *start = (*start).min(r.target_start);
            *size = (*size).max(r.target_size);
            *fall = (*fall).max(fell(r));
        }
    }
    let widest = by_target.values().map(|g| g.3).max().unwrap_or(0);
    let credit: u64 = by_target.into_values().map(|(group, start, size, fall)| group.min(size.saturating_sub(start)).min(fall)).sum();
    Need {
        disk: peaks.saturating_sub(credit.min(widest)),
        memory: running.iter().map(|r| r.cost.memory_peak.saturating_sub(r.memory_used)).sum(),
    }
}

/// Whether a heavy run of `cost` may start while `running` go: free disk after its peak and the running builds'
/// remaining peaks stays above the owner's floor, alone or not (review r2, C16: the floor is his and a run never
/// starts below it; loom reclaims first, and a stale sample ages out after `build_cost::MAX_AGE`).
pub fn admit(f: &Facts, g: &GuardConfig, running: &[Running], cost: &BuildCost) -> Verdict {
    let left = still_needed(running, f.disk_free_bytes);
    let need = Need { disk: left.disk + cost.disk_peak, memory: left.memory + cost.memory_peak };
    let mut v = admit_needing(f, g, running.len() as u32, need);
    if !v.ok {
        v.why = format!("{}; {}", v.why, cost.describe());
    }
    v
}

/// How many more builders the machine has room for, and why not more.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuilderRoom {
    pub extra: u32,
    pub why: String,
}

/// More builders fit when the machine is inside the owner's limits, no heavy run already waits on it, and free disk
/// above the floor and free memory hold another `per_builder` build on top of what the running builds still take.
/// None until a build was measured: without a cost there is nothing to divide by, and the owner's ceiling alone holds.
pub fn builder_room(
    f: &Facts,
    g: &GuardConfig,
    running: &[Running],
    machine_waiters: usize,
    per_builder: &BuildCost,
) -> Option<BuilderRoom> {
    if !per_builder.is_known() {
        return None;
    }
    if machine_waiters > 0 {
        let why = format!("{machine_waiters} heavy run(s) already wait for the machine; another builder only queues behind them");
        return Some(BuilderRoom { extra: 0, why });
    }
    let left = still_needed(running, f.disk_free_bytes);
    let limits = admit_needing(f, g, 0, Need::default());
    if !limits.ok {
        return Some(BuilderRoom { extra: 0, why: limits.why });
    }
    let floor = (g.min_disk_gb * (1u64 << 30) as f64) as u64;
    let disk_room = f.disk_free_bytes.map(|d| d.saturating_sub(floor).saturating_sub(left.disk));
    let memory_room = f.memory_free_bytes().map(|m| m.saturating_sub(left.memory));
    let fits = |room: Option<u64>, per: u64| room.filter(|_| per > 0).map(|r| r / per);
    let (by_disk, by_memory) = (fits(disk_room, per_builder.disk_peak), fits(memory_room, per_builder.memory_peak));
    let extra = match (by_disk, by_memory) {
        (Some(d), Some(m)) => d.min(m),
        (Some(n), None) | (None, Some(n)) => n,
        (None, None) => return None,
    };
    let room = |r: Option<u64>, what: &str| r.map(|r| format!("{} {what}", gb(r)));
    let rooms: Vec<String> = [room(disk_room, "disk above the floor"), room(memory_room, "free memory")]
        .into_iter()
        .flatten()
        .collect();
    let why = format!("{} after the running builds; per build {}", rooms.join(", "), per_builder.describe());
    Some(BuilderRoom { extra: extra.min(u32::MAX as u64) as u32, why })
}

#[cfg(test)]
mod replay_tests;
#[cfg(test)]
mod tests;
