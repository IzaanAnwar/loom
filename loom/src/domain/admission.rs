//! Whether a heavy run, or one more builder, may start, from what the machine measures and what builds measurably
//! cost (CER-919). A fixed "4 builders, 2 heavy runs" was a copied number: on 19 Dec slots were never the limit, disk
//! and memory were. A run is admitted when free disk, less its measured peak and what the running builds still have to
//! take, stays above the owner's floor (`guard.min_disk_gb`), and free memory covers the same peaks, with the owner's
//! swap, memory and load limits as before. The builder count is what fits after that, not a setting.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::build_cost::{BuildCost, gb};
use super::health::{Facts, GuardConfig, Need, Verdict, admit_needing};

/// A heavy run admitted and not ended: its kind's measured cost, the Cargo target folder it writes (if it holds one)
/// with the folder's size when it was admitted and as last measured, and its process tree's memory now (0 before its
/// command started).
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub cost: BuildCost,
    pub target: Option<String>,
    pub target_start: u64,
    pub target_size: u64,
    pub memory_used: u64,
}

/// What the running builds have yet to take on top of what the machine shows now (review r2, C14/C15). Each run is
/// charged by what it wrote, never by how far free disk fell: free disk is the volume's, and an outside fill (Docker,
/// a download, the swap file) must lower the room at once, not be credited to a run. Runs of one target folder take
/// turns with every other worktree, so the folder's growth since the earliest of them was admitted is theirs together:
/// they still need their peaks less that growth. A run with no target folder keeps its whole peak until it ends.
/// Memory is per process group: each run's own tree counts against its own peak.
fn still_needed(running: &[Running]) -> Need {
    let mut by_target: BTreeMap<&str, (u64, u64, u64)> = BTreeMap::new();
    let mut disk = 0u64;
    for r in running {
        match &r.target {
            Some(t) => {
                let (peaks, start, size) = by_target.entry(t.as_str()).or_insert((0, u64::MAX, 0));
                *peaks += r.cost.disk_peak;
                *start = (*start).min(r.target_start);
                *size = (*size).max(r.target_size);
            }
            None => disk += r.cost.disk_peak,
        }
    }
    for (peaks, start, size) in by_target.into_values() {
        disk += peaks.saturating_sub(size.saturating_sub(start));
    }
    Need { disk, memory: running.iter().map(|r| r.cost.memory_peak.saturating_sub(r.memory_used)).sum() }
}

/// Whether a heavy run of `cost` may start while `running` go: free disk after its peak and the running builds'
/// remaining peaks stays above the owner's floor, alone or not (review r2, C16: the floor is his and a run never
/// starts below it; loom reclaims first, and a stale sample ages out after `build_cost::MAX_AGE`).
pub fn admit(f: &Facts, g: &GuardConfig, running: &[Running], cost: &BuildCost) -> Verdict {
    let left = still_needed(running);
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
    let left = still_needed(running);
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
