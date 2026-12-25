//! The Mac app's health strip: free disk against the floor heavy runs wait for, memory and swap, load, each model
//! account's week and the heavy-run slots in use, each with the limit loom holds it to. Whether a reading is near its
//! limit is the app's to show; whether one is over it, and whether a heavy run may start, is loom's own gate
//! (`admission::admit`, as `loom lock run heavy` asks it).

use serde::Serialize;

use super::Ctx;
use crate::clock::Ts;
use crate::domain::admission::{self, Running};
use crate::domain::health::{Check, Facts};
use crate::domain::model::AccountUsage;
use crate::error::Result;
use crate::store::Reader;

/// `[guard]` limits are in GiB.
const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Health {
    pub at: Ts,
    pub disk: Disk,
    pub memory: Memory,
    pub load: Load,
    /// Each model account's newest weekly sample.
    pub accounts: Vec<AccountUsage>,
    /// The weekly use at which loom stops starting work on an account.
    pub weekly_stop_pct: f64,
    pub heavy: Slots,
    /// Whether one more heavy run would start now, priced as the next build on this Mac (`heavy::per_builder`) beside
    /// the runs going and what they still reserve; `why` names what holds it back when not.
    pub ok: bool,
    pub why: String,
    /// The gate's check of each reading (disk, memory, swap, load, and the builds' memory or an unmeasured run when they
    /// hold it back): the strip shows these as over.
    pub checks: Vec<Check>,
    /// loom's own processes left running with nobody waiting on them (`host::idle`).
    pub idle: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Disk {
    pub path: Option<String>,
    pub free_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    /// Heavy runs wait while less than this is free (`guard.min_disk_gb`).
    pub floor_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Memory {
    pub free_pct: Option<f64>,
    pub min_free_pct: f64,
    pub total_bytes: Option<u64>,
    pub swap_used_bytes: Option<u64>,
    pub max_swap_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Load {
    pub one_minute: Option<f64>,
    pub max: f64,
    pub cpus: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Slots {
    pub held: u32,
    pub slots: u32,
}

/// The strip for `facts` read from the host, the disk's size, how many leftover processes it found, and the heavy runs
/// going (`heavy::running_now`).
pub fn view(
    r: &dyn Reader,
    ctx: &Ctx,
    facts: &Facts,
    disk_total: Option<u64>,
    idle: usize,
    running: &[Running],
) -> Result<Health> {
    let guard = &ctx.cfg.guard;
    let held = super::lock::held(r, "heavy", ctx.now)?.len() as u32;
    let mut next = super::heavy::per_builder(r, ctx.now)?;
    next.repo = "the next heavy run".into();
    let v = admission::admit(facts, guard, running, &next);
    Ok(Health {
        at: ctx.now,
        disk: Disk {
            path: facts.disk_path.clone(),
            free_bytes: facts.disk_free_bytes,
            total_bytes: disk_total,
            floor_bytes: (guard.min_disk_gb * GIB) as u64,
        },
        memory: Memory {
            free_pct: facts.free_memory_pct,
            min_free_pct: guard.min_free_memory_pct,
            total_bytes: facts.memory_total_bytes,
            swap_used_bytes: facts.swap_used_bytes,
            max_swap_bytes: (guard.max_swap_gb * GIB) as u64,
        },
        load: Load { one_minute: facts.load_1m, max: guard.max_load_1m, cpus: facts.cpus },
        accounts: super::capacity::accounts(r, ctx)?,
        weekly_stop_pct: ctx.cfg.capacity.model.weekly_stop_pct,
        heavy: Slots { held, slots: super::lock::holders(r, ctx.cfg, "heavy")? },
        ok: v.ok,
        why: v.why,
        checks: v.checks,
        idle,
    })
}
