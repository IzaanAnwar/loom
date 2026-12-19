//! What a heavy run costs, learned from the runs before it (CER-919). Each `lock run heavy` records how much disk it
//! took at most (its peak) and left taken (its growth), and its process tree's largest resident memory. A run that held
//! its Cargo target folder is measured by the folder's growth: only its own runs write there. Any other is measured by
//! free disk's fall less what the swap files grew meanwhile, and marked `volume`: less exact, since anything else
//! writing to the disk counts too. A kind's cost is the largest peak of its latest runs from the last week. A run whose
//! numbers may hold another run's bytes (`overlapped`) counts for disk only when no clean run is known; memory is the
//! run's own tree and always counts.
//!
//! R-135, the largest and not a percentile: admission keeps room for one run's peak, and the run that fills the disk
//! is the one at its peak; a p80 would leave one run in five without room. What keeps one bad sample from holding a
//! kind out for good is that samples age out (`MAX_AGE`), that a folder's growth holds no outside fill and swap growth
//! is not booked as a run's disk, and that a run that does not fit has loom reclaim first. A run never starts below the
//! owner's floor, alone or not (C16 of review r2): the floor is his.

use serde::{Deserialize, Serialize};

use crate::clock::Ts;

/// How many of a kind's latest runs its cost is taken from.
const RECENT: usize = 5;
/// Samples older than this are dropped: the code and its dependencies move in a week, and a sample taken while
/// something else filled the disk must not hold a kind out for longer than that.
pub const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// One finished heavy run's measurements.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub kind: String,
    /// Bytes of free disk the run took at its lowest, below where it started.
    pub disk_peak: u64,
    /// Bytes of free disk still taken when it ended.
    pub disk_growth: u64,
    /// The largest resident memory of the run's process tree, in bytes.
    pub memory_peak: u64,
    /// Another heavy command ran meanwhile, so the disk numbers include its share.
    pub overlapped: bool,
    /// The disk numbers are free disk's fall less swap-file growth, not the growth of a target folder the run held
    /// alone: a run that holds none (a `go test`, a `pnpm build`). Less exact, since anything else writing to the
    /// volume meanwhile counts too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub volume: bool,
    /// When the run ended (its event's time); None counts as now.
    #[serde(skip)]
    pub at: Option<Ts>,
}

/// Where a cost comes from, so every number loom shows says how it knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "basis", rename_all = "snake_case")]
pub enum Basis {
    /// The kind's own latest runs; `less_exact` when its disk numbers come from free disk, not a target folder.
    Measured {
        runs: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        less_exact: bool,
    },
    /// No run of this kind yet: the largest peaks any kind has shown.
    LargestKind { disk_from: String, memory_from: String },
    /// No heavy run measured at all.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuildCost {
    pub kind: String,
    pub disk_peak: u64,
    pub disk_growth: u64,
    pub memory_peak: u64,
    #[serde(flatten)]
    pub basis: Basis,
}

impl BuildCost {
    pub fn unknown(kind: &str) -> BuildCost {
        BuildCost { kind: kind.to_string(), disk_peak: 0, disk_growth: 0, memory_peak: 0, basis: Basis::Unknown }
    }

    pub fn is_known(&self) -> bool {
        self.basis != Basis::Unknown
    }

    /// "loom cargo test warm: 1.4 GB disk, 3.3 GB memory (5 runs)".
    pub fn describe(&self) -> String {
        let basis = match &self.basis {
            Basis::Measured { runs, less_exact } => format!(
                "{runs} run{}{}",
                if *runs == 1 { "" } else { "s" },
                if *less_exact { ", disk from free disk: less exact" } else { "" }
            ),
            Basis::LargestKind { disk_from, memory_from } if disk_from == memory_from => {
                format!("no run of this kind yet; the largest kind, {disk_from}")
            }
            Basis::LargestKind { disk_from, memory_from } => {
                format!("no run of this kind yet; the largest kinds, {disk_from} and {memory_from}")
            }
            Basis::Unknown => return format!("{}: cost unknown, no heavy run measured yet", self.kind),
        };
        format!("{}: {} disk, {} memory ({basis})", self.kind, gb(self.disk_peak), gb(self.memory_peak))
    }
}

pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// The cost of `kind` at `now` from `samples`, newest first; samples older than `MAX_AGE` count for nothing.
pub fn estimate(samples: &[Sample], kind: &str, now: Ts) -> BuildCost {
    let oldest = now.minus(MAX_AGE);
    let fresh: Vec<Sample> = samples.iter().filter(|s| s.at.is_none_or(|at| at >= oldest)).cloned().collect();
    if let Some(cost) = measured(&fresh, kind) {
        return cost;
    }
    largest(&fresh, kind).unwrap_or_else(|| BuildCost::unknown(kind))
}

fn measured(samples: &[Sample], kind: &str) -> Option<BuildCost> {
    let own: Vec<&Sample> = samples.iter().filter(|s| s.kind == kind).take(RECENT).collect();
    if own.is_empty() {
        return None;
    }
    let clean: Vec<&&Sample> = own.iter().filter(|s| !s.overlapped).collect();
    let disk: Vec<&Sample> = if clean.is_empty() { own.clone() } else { clean.into_iter().copied().collect() };
    let mut growth: Vec<u64> = disk.iter().map(|s| s.disk_growth).collect();
    growth.sort_unstable();
    Some(BuildCost {
        kind: kind.to_string(),
        disk_peak: disk.iter().map(|s| s.disk_peak).max().unwrap_or(0),
        disk_growth: growth[growth.len() / 2],
        memory_peak: own.iter().map(|s| s.memory_peak).max().unwrap_or(0),
        basis: Basis::Measured { runs: own.len(), less_exact: disk.iter().any(|s| s.volume) },
    })
}

/// The largest disk and memory peaks of any measured kind, for a kind with no run of its own.
fn largest(samples: &[Sample], kind: &str) -> Option<BuildCost> {
    let mut kinds: Vec<&str> = samples.iter().map(|s| s.kind.as_str()).collect();
    kinds.sort_unstable();
    kinds.dedup();
    let costs: Vec<BuildCost> = kinds.iter().filter_map(|k| measured(samples, k)).collect();
    let disk = costs.iter().max_by_key(|c| c.disk_peak)?;
    let memory = costs.iter().max_by_key(|c| c.memory_peak)?;
    Some(BuildCost {
        kind: kind.to_string(),
        disk_peak: disk.disk_peak,
        disk_growth: disk.disk_growth,
        memory_peak: memory.memory_peak,
        basis: Basis::LargestKind { disk_from: disk.kind.clone(), memory_from: memory.kind.clone() },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn now() -> Ts {
        "2026-12-19T12:00:00Z".parse().unwrap()
    }

    fn estimate(samples: &[Sample], kind: &str) -> BuildCost {
        super::estimate(samples, kind, now())
    }

    fn sample(kind: &str, disk_peak: f64, growth: f64, memory: f64, overlapped: bool) -> Sample {
        let b = |g: f64| (g * GB as f64) as u64;
        Sample { kind: kind.into(), disk_peak: b(disk_peak), disk_growth: b(growth), memory_peak: b(memory), overlapped, at: None, volume: false }
    }

    /// C3 (review r1): one bad sample (the swap file grew during the run, Docker pulled an image) must not hold a kind
    /// out for good. Past `MAX_AGE` it counts for nothing, and the kind falls back to its newer runs or to none.
    #[test]
    fn a_sample_past_its_age_counts_for_nothing() {
        let day = |d: u64| Some(now().minus(std::time::Duration::from_secs(d * 24 * 3600)));
        let old = Sample { at: day(8), ..sample("k", 9.0, 9.0, 9.0, false) };
        let recent = Sample { at: day(1), ..sample("k", 1.0, 0.2, 1.0, false) };
        let c = estimate(&[recent, old.clone()], "k");
        assert_eq!((c.disk_peak, c.basis), (GB, Basis::Measured { runs: 1, less_exact: false }), "only the run of a day ago");
        assert!(!estimate(&[old], "k").is_known(), "a kind with only stale runs is unmeasured again");
    }

    #[test]
    fn a_kind_costs_its_largest_recent_peak() {
        let samples = [
            sample("loom cargo test warm", 1.2, 0.4, 3.0, false),
            sample("loom cargo test warm", 1.6, 0.6, 3.3, false),
            sample("loom cargo test warm", 1.0, 0.5, 2.8, false),
        ];
        let c = estimate(&samples, "loom cargo test warm");
        assert_eq!(c.disk_peak, sample("", 1.6, 0.0, 0.0, false).disk_peak);
        assert_eq!(c.disk_growth, sample("", 0.0, 0.5, 0.0, false).disk_growth, "median growth");
        assert_eq!(c.memory_peak, sample("", 0.0, 0.0, 3.3, false).memory_peak);
        assert_eq!(c.basis, Basis::Measured { runs: 3, less_exact: false });
        assert_eq!(c.describe(), "loom cargo test warm: 1.6 GB disk, 3.3 GB memory (3 runs)");
    }

    /// Only the latest runs count: the code grows, and a build from weeks ago says little about today's.
    #[test]
    fn only_the_latest_runs_count() {
        let mut samples: Vec<Sample> = (0..RECENT).map(|_| sample("k", 1.0, 0.2, 1.0, false)).collect();
        samples.push(sample("k", 9.0, 9.0, 9.0, false));
        let c = estimate(&samples, "k");
        assert_eq!((c.disk_peak, c.memory_peak), (GB, GB));
    }

    /// Disk is the volume's: a run that overlapped another counts only when no clean run is known. Memory is the run's
    /// own process tree, so it always counts.
    #[test]
    fn overlapped_runs_count_for_disk_only_without_a_clean_one() {
        let mixed = [sample("k", 4.0, 2.0, 5.0, true), sample("k", 1.0, 0.3, 2.0, false)];
        let c = estimate(&mixed, "k");
        assert_eq!(c.disk_peak, GB, "the clean run's disk");
        assert_eq!(c.memory_peak, 5 * GB, "the overlapped run's memory still counts");
        let only = [sample("k", 4.0, 2.0, 5.0, true)];
        assert_eq!(estimate(&only, "k").disk_peak, 4 * GB, "no clean run: the overlapped one, rather than nothing");
    }

    #[test]
    fn cold_and_warm_are_different_kinds() {
        let samples = [sample("loom cargo test cold", 6.0, 4.0, 3.5, false), sample("loom cargo test warm", 1.0, 0.2, 3.0, false)];
        assert_eq!(estimate(&samples, "loom cargo test warm").disk_peak, GB);
        assert_eq!(estimate(&samples, "loom cargo test cold").disk_peak, 6 * GB);
    }

    #[test]
    fn a_new_kind_takes_the_largest_peaks_and_says_so() {
        let samples = [sample("app pnpm build warm", 0.5, 0.1, 4.0, false), sample("loom cargo test warm", 1.5, 0.2, 3.0, false)];
        let c = estimate(&samples, "columnar cargo test cold");
        assert_eq!((c.disk_peak, c.memory_peak), (sample("", 1.5, 0.0, 0.0, false).disk_peak, 4 * GB));
        assert_eq!(
            c.basis,
            Basis::LargestKind { disk_from: "loom cargo test warm".into(), memory_from: "app pnpm build warm".into() }
        );
        assert!(c.describe().contains("no run of this kind yet"), "{}", c.describe());
    }

    #[test]
    fn with_no_history_the_cost_is_unknown_and_says_so() {
        let c = estimate(&[], "loom cargo test warm");
        assert!(!c.is_known());
        assert_eq!((c.disk_peak, c.memory_peak), (0, 0));
        assert_eq!(c.describe(), "loom cargo test warm: cost unknown, no heavy run measured yet");
    }
}
