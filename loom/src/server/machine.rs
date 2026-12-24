//! The machine strip: free disk where the clones live, memory, swap and load against the `[guard]` limits,
//! and who holds the heavy-run lock (loom's lease and the builders' shared lock directory). The disk filled up twice
//! in one week and two builds piled on a swapping laptop crashed it; both kill work silently.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::clock::Ts;
use crate::domain::health::{Facts, GuardConfig, Verdict, verdict};
use crate::domain::model::{Grant, Lock};

#[derive(Clone, Debug, Serialize)]
pub struct Machine {
    pub disk_path: String,
    pub disk_free_bytes: Option<u64>,
    pub disk_total_bytes: Option<u64>,
    /// loom's leases (`loom lock run heavy|qa`).
    pub locks: Vec<Lock>,
    /// The shared heavy lock (a directory or a `lockf` file), when held: since when (its mtime).
    pub heavy_dir: Option<HeavyDir>,
    /// The active full-access grant: agents pass the owner-only checks while it lasts.
    pub full_access: Option<Grant>,
    pub facts: Facts,
    /// Whether a heavy run may start now (`loom health`).
    pub health: Verdict,
}

#[derive(Clone, Debug, Serialize)]
pub struct HeavyDir {
    pub path: String,
    pub since: Option<Ts>,
}

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

pub fn read(cfg: &crate::config::Config, locks: Vec<Lock>, full_access: Option<Grant>) -> Machine {
    let disk = work_dir(cfg);
    let (free, total) = crate::host::df(&disk).unzip();
    let mut facts = crate::host::facts(&disk);
    facts.disk_free_bytes = facts.disk_free_bytes.or(free);
    let health = verdict(&facts, &cfg.guard);
    let shared = cfg.guard.shared_heavy_lock.as_deref().map(crate::search::index::expand_home);
    let heavy_dir = shared.filter(|d| shared_lock_held(d)).map(|dir| HeavyDir {
        path: dir.display().to_string(),
        since: std::fs::metadata(&dir)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| Ts::from_unix_ms(d.as_millis() as i64)),
    });
    Machine {
        disk_path: disk.display().to_string(),
        disk_free_bytes: free,
        disk_total_bytes: total,
        locks,
        heavy_dir,
        full_access,
        facts,
        health,
    }
}

/// Where the clones live (`[gh] clones`), whose volume the disk limit is about; the home directory without one.
pub fn work_dir(cfg: &crate::config::Config) -> PathBuf {
    cfg.gh.clone_dir("").ok().filter(|d| d.exists()).unwrap_or_else(home)
}

/// The machine's facts and whether a heavy run may start, for `loom health` and `lock run heavy`.
pub fn health(cfg: &crate::config::Config) -> (Facts, Verdict) {
    let facts = crate::host::facts(&work_dir(cfg));
    let v = verdict(&facts, &cfg.guard);
    (facts, v)
}

/// `health` for a heavy run that would join `others` already running (`health::admit`).
pub fn admit(cfg: &crate::config::Config, others: u32) -> (Facts, Verdict) {
    let facts = crate::host::facts(&work_dir(cfg));
    let v = crate::domain::health::admit(&facts, &cfg.guard, others);
    (facts, v)
}

pub fn guard_wait(g: &GuardConfig) -> std::time::Duration {
    crate::clock::parse_duration(&g.wait).unwrap_or(std::time::Duration::from_secs(1200))
}

/// Builders take the shared lock as a directory (`mkdir`) or as a `lockf` file; a file is held when a
/// zero-wait `lockf -k` (which keeps the file) can't take it.
pub(crate) fn shared_lock_held(path: &Path) -> bool {
    if path.is_dir() {
        return true;
    }
    path.is_file()
        && Command::new("lockf")
            .args(["-k", "-s", "-t", "0"])
            .arg(path)
            .arg("true")
            .status()
            .is_ok_and(|s| !s.success())
}
