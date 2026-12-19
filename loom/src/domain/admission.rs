//! Whether a heavy run, or one more builder, may start, from what the machine measures and what builds measurably
//! cost (CER-919). A fixed "4 builders, 2 heavy runs" was a copied number: on 19 Dec slots were never the limit, disk
//! and memory were. A run is admitted when free disk, less its measured peak and what the running builds still have to
//! take, stays above the owner's floor (`guard.min_disk_gb`), and free memory covers the same peaks, with the owner's
//! swap, memory and load limits as before. The builder count is what fits after that, not a setting.

use serde::{Deserialize, Serialize};

use super::build_cost::{BuildCost, gb};
use super::health::{Facts, GuardConfig, Need, Verdict, admit_needing};

/// A heavy run admitted and not ended: its kind's measured cost, the free disk when it was admitted, and its process
/// tree's memory now (0 before its command started). Listed earliest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Running {
    pub cost: BuildCost,
    pub disk_free_start: u64,
    pub memory_used: u64,
}

/// What the running builds have yet to take on top of what the machine shows now (C2 of review r1). Disk is one
/// volume, so the drop is counted once for all of them: their peaks together, less how far free disk fell since the
/// earliest of them was admitted. Crediting each run with the whole drop since its own start counted every run's
/// bytes once per run and let the next one in with room for less than it needs. Memory is per process group, so each
/// run's own tree counts against its own peak.
fn still_needed(running: &[Running], free_now: Option<u64>) -> Need {
    let peaks: u64 = running.iter().map(|r| r.cost.disk_peak).sum();
    let fell = match (running.first(), free_now) {
        (Some(first), Some(free)) => first.disk_free_start.saturating_sub(free),
        _ => 0,
    };
    Need {
        disk: peaks.saturating_sub(fell),
        memory: running.iter().map(|r| r.cost.memory_peak.saturating_sub(r.memory_used)).sum(),
    }
}

/// Whether a heavy run of `cost` may start while `running` go. A run alone on the machine is judged on the owner's
/// limits only, as before CER-919 (C3 of review r1): its measured cost may be stale or inflated by something else that
/// filled the disk meanwhile, and a run that never starts is never measured again, so the kind would wait for good.
/// It goes, and the verdict's note says what its cost would have refused.
pub fn admit(f: &Facts, g: &GuardConfig, running: &[Running], cost: &BuildCost) -> Verdict {
    let left = still_needed(running, f.disk_free_bytes);
    let need = Need { disk: left.disk + cost.disk_peak, memory: left.memory + cost.memory_peak };
    let mut v = admit_needing(f, g, running.len() as u32, need);
    if !v.ok && running.is_empty() {
        let alone = admit_needing(f, g, 0, Need::default());
        if alone.ok {
            let note = format!(
                "alone on the machine, so it starts on the owner's limits although its measured cost does not fit ({}; {}); \
                 this run measures the kind again",
                v.why,
                cost.describe()
            );
            return Verdict { note: Some(note), ..alone };
        }
        v = alone;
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
