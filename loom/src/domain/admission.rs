//! Whether a heavy run, or one more builder, may start, from what the machine measures and what builds measurably
//! cost. A fixed "4 builders, 2 heavy runs" was a copied number: slots were never the limit, disk and memory
//! were. A run is admitted when free disk is at the owner's floor (`guard.min_disk_gb`), free disk less its measured
//! peak and the running builds' peaks stays above the hard floor (`health::run_floor_gb`), and free memory covers the
//! same peaks, with the owner's swap, memory and load limits as before. The builder count is what fits after that,
//! not a setting.

use serde::{Deserialize, Serialize};

use super::build_cost::{BuildCost, gb};
use super::health::{Facts, GuardConfig, Need, Verdict, admit_needing};

/// A heavy run admitted and not ended: its measured cost, and its process tree's memory now (0 before its command
/// started).
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub cost: BuildCost,
    pub memory_used: u64,
}

/// What the running builds keep reserved on top of what the machine shows now. Each keeps its whole disk peak until it
/// ends: what it already wrote is counted twice, which only means a wait, while any credit for progress has to know
/// who wrote which bytes, and free disk can't say. Memory is per process group: each run's own tree counts against
/// its own peak.
fn still_needed(running: &[Running]) -> Need {
    Need {
        disk: running.iter().map(|r| r.cost.disk_peak).sum(),
        memory: running.iter().map(|r| r.cost.memory_peak.saturating_sub(r.memory_used)).sum(),
    }
}

/// Whether a heavy run of `cost` may start while `running` go: free disk is at the owner's floor, and after its peak
/// and the running builds' peaks stays above the hard floor, alone or not (loom frees disk first). While nothing
/// prices a run, it goes alone: an unmeasured run starts only while no other heavy run goes, and nothing starts beside
/// one that is still unmeasured, since it reserves nothing.
pub fn admit(f: &Facts, g: &GuardConfig, running: &[Running], cost: &BuildCost) -> Verdict {
    let left = still_needed(running);
    let need = Need { disk: left.disk + cost.disk_peak, memory: left.memory + cost.memory_peak };
    let mut v = admit_needing(f, g, running.len() as u32, need);
    let unmeasured_running = running.iter().filter(|r| !r.cost.is_known()).count();
    if !running.is_empty() && (!cost.is_known() || unmeasured_running > 0) {
        let text = if cost.is_known() {
            format!("{unmeasured_running} heavy run(s) going with no measured cost: nothing starts beside one")
        } else {
            format!("no heavy run measured yet: one at a time until one is, and {} already going", running.len())
        };
        v.checks.push(crate::domain::health::Check {
            name: "unmeasured".into(),
            value: None,
            limit: 0.0,
            ok: false,
            text: text.clone(),
        });
        v.ok = false;
        v.why = if v.why.is_empty() { text } else { format!("{}, {text}", v.why) };
    }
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
/// above the hard floor and free memory hold another `per_builder` build on top of what the running builds still take.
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
        let why = format!(
            "{machine_waiters} heavy run(s) already wait for the machine; another builder only queues behind them"
        );
        return Some(BuilderRoom { extra: 0, why });
    }
    let left = still_needed(running);
    let limits = admit_needing(f, g, 0, Need::default());
    if !limits.ok {
        return Some(BuilderRoom { extra: 0, why: limits.why });
    }
    let floor = (super::health::run_floor_gb(g) * (1u64 << 30) as f64) as u64;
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
    let rooms: Vec<String> =
        [room(disk_room, "disk above the floor"), room(memory_room, "free memory")].into_iter().flatten().collect();
    let why = format!("{} after the running builds; per build {}", rooms.join(", "), per_builder.describe());
    Some(BuilderRoom { extra: extra.min(u32::MAX as u64) as u32, why })
}

#[cfg(test)]
mod tests;
