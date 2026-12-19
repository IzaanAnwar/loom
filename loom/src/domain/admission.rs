//! Whether a heavy run, or one more builder, may start, from what the machine measures and what builds measurably
//! cost (CER-919). A fixed "4 builders, 2 heavy runs" was a copied number: on 19 Dec slots were never the limit, disk
//! and memory were. A run is admitted when free disk, less its measured peak and what the running builds still have to
//! take, stays above the owner's floor (`guard.min_disk_gb`), and free memory covers the same peaks, with the owner's
//! swap, memory and load limits as before. The builder count is what fits after that, not a setting.

use serde::{Deserialize, Serialize};

use super::build_cost::{BuildCost, gb};
use super::health::{Facts, GuardConfig, Need, Verdict, admit_needing};

/// A heavy run going now: its kind's measured cost and what it has taken so far.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub cost: BuildCost,
    /// Free disk the run has taken since it started.
    pub disk_used: u64,
    /// Its process tree's resident memory now.
    pub memory_used: u64,
}

impl Running {
    fn disk_left(&self) -> u64 {
        self.cost.disk_peak.saturating_sub(self.disk_used)
    }

    fn memory_left(&self) -> u64 {
        self.cost.memory_peak.saturating_sub(self.memory_used)
    }
}

/// What the running builds have yet to take on top of what the machine shows now.
fn still_needed(running: &[Running]) -> Need {
    Need {
        disk: running.iter().map(Running::disk_left).sum(),
        memory: running.iter().map(Running::memory_left).sum(),
    }
}

/// Whether a heavy run of `cost` may start while `running` go.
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
