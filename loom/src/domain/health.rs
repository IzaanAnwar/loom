//! Whether the laptop can take a heavy run: two crashes came from builds piled on a machine already
//! swapping. The facts are read by `host` (memory_pressure, sysctl, df); the verdict is a rule over them and the
//! `[guard]` limits in loom.toml.

use serde::{Deserialize, Serialize};

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// `[guard]`: a heavy run waits while any limit is crossed.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct GuardConfig {
    #[serde(default = "default_free")]
    pub min_free_memory_pct: f64,
    #[serde(default = "default_swap")]
    pub max_swap_gb: f64,
    /// Swap over `max_swap_gb` counts only while free memory is below this: macOS keeps swap allocated long after
    /// the pressure that filled it is gone, so swap alone would hold heavy runs for hours on an idle machine.
    #[serde(default = "default_swap_free")]
    pub swap_counts_below_free_pct: f64,
    #[serde(default = "default_disk")]
    pub min_disk_gb: f64,
    #[serde(default = "default_load")]
    pub max_load_1m: f64,
    /// How long `lock run heavy` waits for the machine before giving up (exit 3).
    #[serde(default = "default_wait")]
    pub wait: String,
    /// A lock directory or `lockf` file builders take around heavy runs outside loom (`~/` allowed): the machine
    /// strip shows when it is held. Unset, there is none.
    #[serde(default)]
    pub shared_heavy_lock: Option<String>,
    /// Heavy commands that need a running Docker (Testcontainers): `lock run heavy` refuses them while `docker info`
    /// fails, so a stopped Docker isn't read as failing tests. Patterns as `[domain.*] commands`; a Gradle run
    /// with `-x test` runs no tests.
    #[serde(default = "default_docker_commands")]
    pub docker_commands: Vec<String>,
}

fn default_docker_commands() -> Vec<String> {
    let skip = "!-DskipTests !-Dmaven.test.skip";
    let mut out: Vec<String> = ["mvn", "mvnw"]
        .iter()
        .flat_map(|p| ["test", "verify", "install", "package"].map(|goal| format!("{p} {goal} {skip}")))
        .collect();
    out.extend(["gradle test", "gradlew test"].map(String::from));
    out
}

fn default_free() -> f64 {
    15.0
}
fn default_swap() -> f64 {
    6.0
}
fn default_swap_free() -> f64 {
    30.0
}
fn default_disk() -> f64 {
    10.0
}
fn default_load() -> f64 {
    20.0
}
fn default_wait() -> String {
    "20m".into()
}

impl Default for GuardConfig {
    fn default() -> GuardConfig {
        GuardConfig {
            min_free_memory_pct: default_free(),
            max_swap_gb: default_swap(),
            swap_counts_below_free_pct: default_swap_free(),
            min_disk_gb: default_disk(),
            max_load_1m: default_load(),
            wait: default_wait(),
            shared_heavy_lock: None,
            docker_commands: default_docker_commands(),
        }
    }
}

/// What the host said; a fact it couldn't read is None and never refuses.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Facts {
    pub free_memory_pct: Option<f64>,
    pub swap_used_bytes: Option<u64>,
    pub disk_free_bytes: Option<u64>,
    pub disk_path: Option<String>,
    pub load_1m: Option<f64>,
    pub cpus: Option<u32>,
    /// Physical memory, so free memory in percent becomes bytes a build's measured peak can be held against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_total_bytes: Option<u64>,
}

impl Facts {
    /// Free memory in bytes, when both the percentage and the total were read.
    pub fn memory_free_bytes(&self) -> Option<u64> {
        Some((self.free_memory_pct? / 100.0 * self.memory_total_bytes? as f64) as u64)
    }
}

/// What the builds about to run still need on top of what the machine shows now: the candidate's measured peaks plus
/// what the running builds have yet to take (`admission`). Zero is today's question: is the machine past a limit now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Need {
    pub disk: u64,
    pub memory: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Check {
    /// memory, swap, disk, load.
    pub name: String,
    pub value: Option<f64>,
    pub limit: f64,
    pub ok: bool,
    /// "free memory 12% (needs 15%)".
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Verdict {
    pub ok: bool,
    pub checks: Vec<Check>,
    /// The crossed limits as one line, empty when ok.
    pub why: String,
}

fn one(f: f64) -> String {
    let s = format!("{f:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

pub fn verdict(f: &Facts, g: &GuardConfig) -> Verdict {
    admit(f, g, 0)
}

/// `admit` with what the builds about to run still need held against free disk and memory (`admission`).
pub fn admit_needing(f: &Facts, g: &GuardConfig, others: u32, need: Need) -> Verdict {
    let mut v = checks(f, g, others > 0, need);
    if others > 0 && !v.ok {
        v.why = format!("{} (another heavy run is going: a second starts only with room for both)", v.why);
    }
    v
}

/// Whether a heavy run may start while `others` already run. A lone run gets `verdict`'s limits; one that
/// would join another must also find swap under its limit however much memory is free, and the 1-minute load under
/// the number of cores: two runs that each fit once grew together into a crash (load 70, swap near 6 GB, 2026-11-21).
pub fn admit(f: &Facts, g: &GuardConfig, others: u32) -> Verdict {
    admit_needing(f, g, others, Need::default())
}

fn checks(f: &Facts, g: &GuardConfig, joining: bool, need: Need) -> Verdict {
    let max_load = match (joining, f.cpus) {
        (true, Some(n)) => g.max_load_1m.min(f64::from(n)),
        _ => g.max_load_1m,
    };
    let gb = |b: Option<u64>| b.map(|b| b as f64 / GB);
    let rows = [
        ("memory", f.free_memory_pct, g.min_free_memory_pct, true, "free memory", "%"),
        ("swap", gb(f.swap_used_bytes), g.max_swap_gb, false, "swap used", " GB"),
        ("disk", gb(f.disk_free_bytes), g.min_disk_gb, true, "free disk", " GB"),
        ("load", f.load_1m, max_load, false, "1-min load", ""),
    ];
    let mut checks: Vec<Check> = rows
        .into_iter()
        .map(|(name, value, limit, at_least, label, unit)| {
            let roomy =
                !joining && name == "swap" && f.free_memory_pct.is_some_and(|m| m >= g.swap_counts_below_free_pct);
            let ok = roomy || value.is_none_or(|v| if at_least { v >= limit } else { v <= limit });
            let need = if at_least { "needs" } else { "limit" };
            let text = match value {
                Some(v) => format!("{label} {}{unit} ({need} {}{unit})", one(v), one(limit)),
                None => format!("{label} unknown"),
            };
            Check { name: name.into(), value: value.map(|v| (v * 10.0).round() / 10.0), limit, ok, text }
        })
        .collect();
    if need.disk > 0 {
        checks.insert(3, disk_after_builds(f.disk_free_bytes, need.disk, run_floor_gb(g)));
    }
    if need.memory > 0 {
        checks.push(memory_for_builds(f.memory_free_bytes(), need.memory));
    }
    let why = checks.iter().filter(|c| !c.ok).map(|c| c.text.clone()).collect::<Vec<_>>().join(", ");
    Verdict { ok: checks.iter().all(|c| c.ok), checks, why }
}

/// What must stay free once the builds took their measured peak: `HARD_DISK_FLOOR_GB`, or the owner's floor when it is
/// lower. The owner's floor holds free disk before a run starts; stacking it on top of every peak as well kept a
/// 5.5 GB disk out of a 1.5 GB build, while the volume only fills at the peak.
pub fn run_floor_gb(g: &GuardConfig) -> f64 {
    g.min_disk_gb.min(HARD_DISK_FLOOR_GB)
}

/// The free disk no build's peak may take: below it macOS itself starts failing writes.
pub const HARD_DISK_FLOOR_GB: f64 = 2.0;

/// The disk a run's peak leaves, against the floor builds may not cross (a growing swap file takes it too).
fn disk_after_builds(free: Option<u64>, need: u64, floor_gb: f64) -> Check {
    let left = free.map(|f| (f as f64 - need as f64) / GB);
    let ok = left.is_none_or(|l| l >= floor_gb);
    let text = match free {
        Some(f) => format!(
            "free disk {} GB less {} GB for builds leaves {} GB (needs {} GB)",
            one(f as f64 / GB),
            one(need as f64 / GB),
            one(left.unwrap_or_default()),
            one(floor_gb)
        ),
        None => "free disk unknown".into(),
    };
    Check { name: "disk".into(), value: left.map(|l| (l * 10.0).round() / 10.0), limit: floor_gb, ok, text }
}

/// Free memory must cover the measured peaks of the builds about to run: rustc alone peaked at 3.3 GB, and two
/// builds that fit the percentage each pushed the laptop into swap together.
fn memory_for_builds(free: Option<u64>, need: u64) -> Check {
    let need_gb = need as f64 / GB;
    let ok = free.is_none_or(|f| f >= need);
    let text = match free {
        Some(f) => format!("free memory {} GB (builds need {} GB)", one(f as f64 / GB), one(need_gb)),
        None => "free memory in bytes unknown".into(),
    };
    let value = free.map(|f| ((f as f64 / GB) * 10.0).round() / 10.0);
    Check { name: "memory_room".into(), value, limit: (need_gb * 10.0).round() / 10.0, ok, text }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(free: f64, swap_gb: f64, disk_gb: f64, load: f64) -> Facts {
        Facts {
            free_memory_pct: Some(free),
            swap_used_bytes: Some((swap_gb * GB) as u64),
            disk_free_bytes: Some((disk_gb * GB) as u64),
            disk_path: None,
            load_1m: Some(load),
            cpus: Some(10),
            memory_total_bytes: None,
        }
    }

    #[test]
    fn each_limit_refuses_on_its_own() {
        let g = GuardConfig::default();
        assert!(verdict(&facts(66.0, 3.1, 23.0, 1.9), &g).ok);
        let low = verdict(&facts(12.0, 3.0, 23.0, 1.0), &g);
        assert!(!low.ok);
        assert_eq!(low.why, "free memory 12% (needs 15%)");
        assert_eq!(verdict(&facts(20.0, 6.5, 23.0, 1.0), &g).why, "swap used 6.5 GB (limit 6 GB)");
        assert!(verdict(&facts(32.0, 8.2, 23.0, 1.0), &g).ok, "swap left over with memory free is no pressure");
        assert_eq!(verdict(&facts(50.0, 1.0, 9.5, 1.0), &g).why, "free disk 9.5 GB (needs 10 GB)");
        assert_eq!(verdict(&facts(50.0, 1.0, 50.0, 21.0), &g).why, "1-min load 21 (limit 20)");
        assert!(verdict(&facts(15.0, 6.0, 10.0, 20.0), &g).ok, "at the limit is fine");
        let two = verdict(&facts(10.0, 7.0, 50.0, 1.0), &g);
        assert_eq!(two.checks.iter().filter(|c| !c.ok).count(), 2);
    }

    /// A second heavy run waits on swap or load a lone run is let through with.
    #[test]
    fn a_second_heavy_run_needs_room_for_both() {
        let g = GuardConfig::default();
        let swapped = facts(40.0, 6.5, 50.0, 3.0);
        assert!(admit(&swapped, &g, 0).ok, "alone, swap with memory free is no pressure");
        let v = admit(&swapped, &g, 1);
        assert!(!v.ok);
        assert!(v.why.starts_with("swap used 6.5 GB (limit 6 GB) (another heavy run is going"), "{}", v.why);
        let busy = facts(40.0, 1.0, 50.0, 12.0);
        assert!(admit(&busy, &g, 0).ok);
        assert_eq!(admit(&busy, &g, 1).checks[3].text, "1-min load 12 (limit 10)", "joining: load under the cores");
        assert!(admit(&facts(40.0, 2.0, 50.0, 3.0), &g, 1).ok, "recovered: it starts");
    }

    #[test]
    fn an_unread_fact_never_refuses() {
        let v = verdict(&Facts::default(), &GuardConfig::default());
        assert!(v.ok);
        assert_eq!(v.checks[0].text, "free memory unknown");
    }
}
