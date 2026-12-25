//! What a heavy run costs, learned from the runs before it. Each `lock run heavy` records its repo, how much free disk
//! it took at most (its peak: free disk's fall less what the swap files grew meanwhile), what it left taken, and its
//! process tree's largest resident memory. A run into a shared Cargo folder that already held a build also records
//! the folder: there a run takes only the folder's growth (the workspace's own crates), not a fresh build's peak.
//!
//! One cost per repo and the largest peak: admission keeps room for a run's whole peak, and the run that fills
//! the disk is the one at its peak, whatever its command. Pricing by command lumped a targeted `--lib` run and a full
//! `--release` one together, and five cheap runs priced an expensive one. What keeps one bad sample from holding a repo
//! out for good is that the last `RECENT` runs price it when there are any (the code and its builds change within
//! days), samples older than `FRESH` give way to newer ones, and that a run that does not fit has loom free disk first.

use serde::{Deserialize, Serialize};

use crate::clock::Ts;

/// Samples from this window price a run; older ones only when none is this fresh. The code and its dependencies move
/// within a month, and a stale cost is still a better guess than none.
pub const FRESH: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);
/// Samples from this window price a run before any older one: what the disk really lost in this week's runs, not a
/// month-old worst case.
pub const RECENT: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// One finished heavy run's measurements.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    /// The repo's name (its main clone's folder).
    #[serde(default)]
    pub repo: String,
    /// Older records named a kind (`loom cargo test warm`) instead: its first word is the repo.
    #[serde(default, skip_serializing)]
    pub kind: String,
    /// Bytes of free disk the run took at its lowest, below where it started, less swap-file growth.
    pub disk_peak: u64,
    /// Bytes of free disk still taken when it ended.
    pub disk_growth: u64,
    /// The largest resident memory of the run's process tree, in bytes.
    pub memory_peak: u64,
    /// Another heavy command ran meanwhile, so the disk numbers include its share.
    pub overlapped: bool,
    /// The shared Cargo folder the run built into, when it already held a build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<String>,
    /// When the run ended (its event's time); None counts as now.
    #[serde(skip)]
    pub at: Option<Ts>,
}

impl Sample {
    pub fn repo(&self) -> &str {
        if self.repo.is_empty() { self.kind.split_whitespace().next().unwrap_or_default() } else { &self.repo }
    }
}

/// Where a cost comes from, so every number loom shows says how it knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "basis", rename_all = "snake_case")]
pub enum Basis {
    /// The repo's runs into this warm shared folder: what the folder grows by.
    Shared { runs: usize },
    /// The repo's own runs.
    Repo { runs: usize },
    /// No run of this repo yet: the largest peak of any repo on this machine.
    Machine { from: String },
    /// No heavy run measured at all: the run goes only while no other heavy run does.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuildCost {
    pub repo: String,
    pub disk_peak: u64,
    pub memory_peak: u64,
    #[serde(flatten)]
    pub basis: Basis,
}

impl BuildCost {
    pub fn unknown(repo: &str) -> BuildCost {
        BuildCost { repo: repo.to_string(), disk_peak: 0, memory_peak: 0, basis: Basis::Unknown }
    }

    pub fn is_known(&self) -> bool {
        self.basis != Basis::Unknown
    }

    /// "loom: 1.4 GB disk, 3.3 GB memory (5 runs)".
    pub fn describe(&self) -> String {
        let runs = |n: usize| format!("{n} run{}", if n == 1 { "" } else { "s" });
        let basis = match &self.basis {
            Basis::Shared { runs: n } => format!("{} into its warm shared folder", runs(*n)),
            Basis::Repo { runs: n } => runs(*n),
            Basis::Machine { from } => format!("no run of this repo yet; the largest repo, {from}"),
            Basis::Unknown => return format!("{}: cost unknown, no heavy run measured yet", self.repo),
        };
        format!("{}: {} disk, {} memory ({basis})", self.repo, gb(self.disk_peak), gb(self.memory_peak))
    }
}

pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// The cost of a run of `repo` at `now` from `samples`: into the warm shared folder `shared`, what runs into it grew it
/// by; else the repo's largest peak outside shared folders; else the largest peak of any repo; else unknown.
pub fn estimate(samples: &[Sample], repo: &str, shared: Option<&str>, now: Ts) -> BuildCost {
    if let Some(folder) = shared
        && let Some((peak, memory, runs, _)) =
            largest(samples, now, |s| s.repo() == repo && s.shared.as_deref() == Some(folder))
    {
        return BuildCost { repo: repo.into(), disk_peak: peak, memory_peak: memory, basis: Basis::Shared { runs } };
    }
    if let Some((peak, memory, runs, _)) = largest(samples, now, |s| s.repo() == repo && s.shared.is_none()) {
        return BuildCost { repo: repo.into(), disk_peak: peak, memory_peak: memory, basis: Basis::Repo { runs } };
    }
    match largest(samples, now, |s| s.shared.is_none()) {
        Some((peak, memory, _, from)) => {
            BuildCost { repo: repo.into(), disk_peak: peak, memory_peak: memory, basis: Basis::Machine { from } }
        }
        None => BuildCost::unknown(repo),
    }
}

/// The largest disk and memory peaks of the samples `of` picks, with how many runs and the repo of the disk peak: the
/// `RECENT` ones when any is, else the `FRESH` ones, else every age. Disk counts a run that overlapped another only
/// when no clean one is known; memory is the run's own process tree and always counts.
fn largest(samples: &[Sample], now: Ts, of: impl Fn(&Sample) -> bool) -> Option<(u64, u64, usize, String)> {
    let picked: Vec<&Sample> = samples.iter().filter(|s| of(s)).collect();
    let since = |window| {
        let oldest = now.minus(window);
        picked.iter().copied().filter(|s| s.at.is_none_or(|at| at >= oldest)).collect::<Vec<&Sample>>()
    };
    let group = [since(RECENT), since(FRESH), picked.clone()].into_iter().find(|g| !g.is_empty()).unwrap_or_default();
    let clean: Vec<&Sample> = group.iter().copied().filter(|s| !s.overlapped).collect();
    let disk = if clean.is_empty() { &group } else { &clean };
    let top = disk.iter().max_by_key(|s| s.disk_peak)?;
    let memory = group.iter().map(|s| s.memory_peak).max().unwrap_or(0);
    Some((top.disk_peak, memory, group.len(), top.repo().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn now() -> Ts {
        "2026-12-19T12:00:00Z".parse().unwrap()
    }

    fn days_ago(d: u64) -> Option<Ts> {
        Some(now().minus(std::time::Duration::from_secs(d * 24 * 3600)))
    }

    fn sample(repo: &str, disk_peak: f64, memory: f64, overlapped: bool) -> Sample {
        let b = |g: f64| (g * GB as f64) as u64;
        Sample { repo: repo.into(), disk_peak: b(disk_peak), memory_peak: b(memory), overlapped, ..Default::default() }
    }

    fn shared(s: Sample, folder: &str) -> Sample {
        Sample { shared: Some(folder.into()), ..s }
    }

    fn estimate(samples: &[Sample], repo: &str, folder: Option<&str>) -> BuildCost {
        super::estimate(samples, repo, folder, now())
    }

    /// A repo costs its largest peak whatever the command: five targeted runs never price a full one.
    #[test]
    fn a_repo_costs_its_largest_peak_whatever_the_command() {
        let mut samples: Vec<Sample> = (0..5).map(|_| sample("loom", 0.3, 2.0, false)).collect();
        samples.push(sample("loom", 4.5, 3.5, false));
        let c = estimate(&samples, "loom", None);
        assert_eq!((c.disk_peak, c.basis.clone()), (sample("", 4.5, 0.0, false).disk_peak, Basis::Repo { runs: 6 }));
        assert_eq!(c.describe(), "loom: 4.5 GB disk, 3.5 GB memory (6 runs)");
    }

    /// Past `FRESH` a sample gives way to newer ones, and is still used when nothing newer exists: a stale cost is a
    /// better guess than none.
    #[test]
    fn a_stale_sample_counts_only_while_nothing_is_fresh() {
        let old = Sample { at: days_ago(40), ..sample("loom", 9.0, 9.0, false) };
        let recent = Sample { at: days_ago(1), ..sample("loom", 1.0, 1.0, false) };
        assert_eq!(estimate(&[recent, old.clone()], "loom", None).disk_peak, GB, "only the fresh run");
        let c = estimate(&[old], "loom", None);
        assert_eq!((c.disk_peak, c.basis), (9 * GB, Basis::Repo { runs: 1 }), "the stale one, rather than nothing");
    }

    /// This week's runs price a repo before older ones: an older worst case gives way to what the disk lost since.
    #[test]
    fn this_weeks_runs_price_before_older_ones() {
        let old = Sample { at: days_ago(12), ..sample("loom", 6.0, 3.0, false) };
        let recent = Sample { at: days_ago(2), ..sample("loom", 1.5, 3.0, false) };
        let c = estimate(&[old.clone(), recent], "loom", None);
        assert_eq!((c.disk_peak, c.basis), (sample("", 1.5, 0.0, false).disk_peak, Basis::Repo { runs: 1 }));
        assert_eq!(estimate(&[old], "loom", None).disk_peak, 6 * GB, "with nothing this week, the month's");
    }

    /// Disk counts an overlapped run only when no clean one is known; memory is the run's own and always counts.
    #[test]
    fn overlapped_runs_count_for_disk_only_without_a_clean_one() {
        let c = estimate(&[sample("k", 4.0, 5.0, true), sample("k", 1.0, 2.0, false)], "k", None);
        assert_eq!((c.disk_peak, c.memory_peak), (GB, 5 * GB));
        assert_eq!(estimate(&[sample("k", 4.0, 5.0, true)], "k", None).disk_peak, 4 * GB);
    }

    /// A run into a warm shared folder costs what runs into it grew it by, not a fresh build's peak. Any other run of
    /// the repo (a `pr prove` export, a folder of its own) is priced by the fresh builds alone.
    #[test]
    fn a_warm_shared_folder_costs_its_growth_and_a_fresh_build_its_peak() {
        let samples = [
            shared(sample("loom", 1.2, 3.0, false), "/c/loom"),
            shared(sample("loom", 0.4, 3.1, false), "/c/loom"),
            sample("loom", 4.6, 3.4, false),
        ];
        let c = estimate(&samples, "loom", Some("/c/loom"));
        assert_eq!((c.disk_peak, c.basis), (sample("", 1.2, 0.0, false).disk_peak, Basis::Shared { runs: 2 }));
        assert_eq!(estimate(&samples, "loom", None).disk_peak, sample("", 4.6, 0.0, false).disk_peak);
        let other = estimate(&samples, "loom", Some("/c/other"));
        assert_eq!(other.basis, Basis::Repo { runs: 1 }, "a shared folder with no run of its own yet: a fresh build");
        let only_shared = [shared(sample("loom", 0.4, 3.0, false), "/c/loom")];
        assert!(!estimate(&only_shared, "loom", None).is_known(), "growth never prices a fresh build");
    }

    #[test]
    fn a_new_repo_takes_the_largest_peak_and_says_so() {
        let samples = [sample("app", 0.5, 4.0, false), sample("loom", 1.5, 3.0, false)];
        let c = estimate(&samples, "columnar", None);
        assert_eq!((c.disk_peak, c.memory_peak), (sample("", 1.5, 0.0, false).disk_peak, 4 * GB));
        assert_eq!(c.basis, Basis::Machine { from: "loom".into() });
        assert!(c.describe().contains("no run of this repo yet"), "{}", c.describe());
    }

    #[test]
    fn with_no_history_the_cost_is_unknown_and_says_so() {
        let c = estimate(&[], "loom", None);
        assert!(!c.is_known());
        assert_eq!(c.describe(), "loom: cost unknown, no heavy run measured yet");
    }

    /// Records written before costs were per repo name a kind; its first word is the repo.
    #[test]
    fn an_old_record_names_its_repo_in_its_kind() {
        let old: Sample = serde_json::from_value(serde_json::json!({
            "kind": "loom cargo test warm", "disk_peak": GB, "disk_growth": 0, "memory_peak": 0, "overlapped": false
        }))
        .unwrap();
        assert_eq!(estimate(&[old], "loom", None).disk_peak, GB);
    }
}
