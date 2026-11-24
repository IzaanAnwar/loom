//! Whether the laptop can take a heavy run (CER-200): two crashes came from builds piled on a machine already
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

/// Whether a heavy run may start while `others` already run (CER-484). A lone run gets `verdict`'s limits; one that
/// would join another must also find swap under its limit however much memory is free, and the 1-minute load under
/// the number of cores: two runs that each fit once grew together into a crash (load 70, swap near 6 GB, 2026-11-21).
pub fn admit(f: &Facts, g: &GuardConfig, others: u32) -> Verdict {
    let mut v = checks(f, g, others > 0);
    if others > 0 && !v.ok {
        v.why = format!("{} (another heavy run is going: a second starts only with room for both)", v.why);
    }
    v
}

fn checks(f: &Facts, g: &GuardConfig, joining: bool) -> Verdict {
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
    let checks: Vec<Check> = rows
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
    let why = checks.iter().filter(|c| !c.ok).map(|c| c.text.clone()).collect::<Vec<_>>().join(", ");
    Verdict { ok: checks.iter().all(|c| c.ok), checks, why }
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

    /// CER-484: a second heavy run waits on swap or load a lone run is let through with.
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
