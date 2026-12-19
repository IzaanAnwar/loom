//! What one heavy run uses while it runs (CER-919): free disk on the build volume and the resident memory of the
//! run's process tree, sampled every few seconds, so its peak is measured and the next run of its kind is admitted
//! by what it really costs. And which files are open now, so nothing in use is ever reclaimed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// How often a running heavy command is sampled: a peak shorter than this can be missed, and a build's disk and
/// memory peaks last tens of seconds (the link of a test binary, rustc on the biggest crate).
const SAMPLE_EVERY: Duration = Duration::from_secs(2);

/// Free bytes on the volume holding `path`; under `LOOM_HOST_FACTS` the pinned value, as `host::facts` gives it.
pub fn disk_free(path: &Path) -> Option<u64> {
    if std::env::var_os("LOOM_HOST_FACTS").is_some_and(|p| !p.is_empty()) {
        return super::facts(path).disk_free_bytes;
    }
    statvfs_free(path).or_else(|| super::df(path).map(|(free, _)| free))
}

#[cfg(unix)]
fn statvfs_free(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid NUL-terminated path and `st` a writable statvfs the call fills.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    Some(st.f_bavail as u64 * st.f_frsize as u64)
}

#[cfg(not(unix))]
fn statvfs_free(_: &Path) -> Option<u64> {
    None
}

/// Resident bytes of every process in group `pgid` (a heavy command runs in its own group, so this is its whole
/// tree: cargo, rustc, the linker, the test binaries).
pub fn group_rss(pgid: u32) -> Option<u64> {
    Some(rss_by_group()?.get(&pgid).copied().unwrap_or(0))
}

/// Resident bytes per process group, from one `ps`.
pub fn rss_by_group() -> Option<BTreeMap<u32, u64>> {
    let t = super::run("ps", &["-A", "-o", "pgid=,rss="])?;
    Some(sum_rss_by_group(&t))
}

fn sum_rss_by_group(ps: &str) -> BTreeMap<u32, u64> {
    let mut out = BTreeMap::new();
    for (g, kb) in ps.lines().filter_map(|l| {
        let mut w = l.split_whitespace();
        Some((w.next()?.parse::<u32>().ok()?, w.next()?.parse::<u64>().ok()?))
    }) {
        *out.entry(g).or_default() += kb * 1024;
    }
    out
}

/// Every path any process this user can see holds open (one `lsof` over the machine, 0.2 s and ~20k lines on the
/// owner's laptop, so it is read once per scan and filtered per folder: C8 of review r1). An error when `lsof` gives
/// nothing: without the list nothing can be proven unused.
pub fn open_files() -> Result<OpenFiles, String> {
    let out = std::process::Command::new("lsof")
        .args(["-nP", "-Fn"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run lsof: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    if text.trim().is_empty() {
        return Err("lsof listed no open files".into());
    }
    Ok(OpenFiles(text.lines().filter_map(|l| l.strip_prefix('n')).map(PathBuf::from).collect()))
}

/// The machine's open files at one moment.
#[derive(Clone, Debug, Default)]
pub struct OpenFiles(BTreeSet<PathBuf>);

impl OpenFiles {
    pub fn of(paths: impl IntoIterator<Item = PathBuf>) -> OpenFiles {
        OpenFiles(paths.into_iter().collect())
    }

    /// The open paths under `root`.
    pub fn under(&self, root: &Path) -> BTreeSet<PathBuf> {
        self.0.range(root.to_path_buf()..).take_while(|p| p.starts_with(root)).cloned().collect()
    }
}

/// Every path open under `root`, from its own `lsof`.
pub fn open_under(root: &Path) -> Result<BTreeSet<PathBuf>, String> {
    Ok(open_files()?.under(root))
}

/// On macOS the swap files live in the same APFS container as the data volume, so a growing swap file takes free
/// disk (19 Dec: 2 GB of it). That is memory pressure, not the build's files, and it is taken out of the build's disk
/// numbers. Elsewhere swap is usually its own partition and leaves free disk alone.
const SWAP_TAKES_DISK: bool = cfg!(target_os = "macos");

/// One run's measurements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub disk_free_start: u64,
    pub disk_free_min: u64,
    pub disk_free_end: u64,
    pub memory_peak: u64,
    /// Swap used when the run started, when it could be read.
    pub swap_start: Option<u64>,
    /// How far free disk fell for the build itself at its lowest: the fall less what swap grew at that moment.
    pub build_peak: u64,
    /// The same at the end.
    pub build_growth: u64,
    /// The most swap grew over its start while the run went.
    pub swap_grew: u64,
}

impl Usage {
    fn new(free: u64, swap: Option<u64>) -> Usage {
        Usage { disk_free_start: free, disk_free_min: free, disk_free_end: free, swap_start: swap, ..Default::default() }
    }

    /// Takes one reading of free disk and swap.
    fn see(&mut self, free: Option<u64>, swap: Option<u64>, swap_takes_disk: bool) {
        let grew = match (self.swap_start, swap) {
            (Some(start), Some(now)) => now.saturating_sub(start),
            _ => 0,
        };
        self.swap_grew = self.swap_grew.max(grew);
        if let Some(free) = free {
            let own = self.disk_free_start.saturating_sub(free).saturating_sub(if swap_takes_disk { grew } else { 0 });
            self.disk_free_min = self.disk_free_min.min(free);
            self.disk_free_end = free;
            self.build_peak = self.build_peak.max(own);
            self.build_growth = own;
        }
    }

    pub fn disk_peak(&self) -> u64 {
        self.build_peak
    }

    pub fn disk_growth(&self) -> u64 {
        self.build_growth
    }
}

/// Samples a running command until stopped; `stop` returns what it saw.
pub struct Sampler {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<Usage>,
}

impl Sampler {
    /// Starts sampling the volume of `disk` and process group `pgid`; None when free disk can't be read at all.
    pub fn start(disk: PathBuf, pgid: u32) -> Option<Sampler> {
        let first = disk_free(&disk)?;
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let mut u = Usage::new(first, super::swap_used());
            let sample = |u: &mut Usage| {
                u.see(disk_free(&disk), super::swap_used(), SWAP_TAKES_DISK);
                if let Some(rss) = group_rss(pgid) {
                    u.memory_peak = u.memory_peak.max(rss);
                }
            };
            sample(&mut u);
            while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(SAMPLE_EVERY) {
                sample(&mut u);
            }
            u.see(disk_free(&disk), super::swap_used(), SWAP_TAKES_DISK);
            u
        });
        Some(Sampler { stop, thread })
    }

    pub fn stop(self) -> Option<Usage> {
        drop(self.stop);
        self.thread.join().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_groups_memory_is_the_sum_of_its_processes() {
        let ps = "  100   2048\n  100  1024\n  200 999999\n garbage\n";
        let by = sum_rss_by_group(ps);
        assert_eq!(by.get(&100), Some(&(3072 * 1024)));
        assert_eq!(by.get(&300), None);
    }

    #[test]
    fn open_paths_are_kept_only_under_the_root() {
        let files = OpenFiles(
            ["/t/target/debug/deps/loom-aa", "/other/file", "/t/target/debug/deps/loom-bb", "/t/target2/x", "/t/s"]
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        );
        let open = files.under(Path::new("/t/target"));
        assert_eq!(open.len(), 2, "{open:?}");
        assert!(open.contains(Path::new("/t/target/debug/deps/loom-aa")));
    }

    fn run(readings: &[(u64, Option<u64>)], swap_takes_disk: bool) -> Usage {
        let mut u = Usage::new(readings[0].0, readings[0].1);
        for (free, swap) in &readings[1..] {
            u.see(Some(*free), *swap, swap_takes_disk);
        }
        u
    }

    #[test]
    fn peak_and_growth_come_from_free_disk() {
        let u = run(&[(10, Some(0)), (4, Some(0)), (8, Some(0))], true);
        assert_eq!((u.disk_peak(), u.disk_growth(), u.disk_free_min), (6, 2, 4));
        let freed = run(&[(10, None), (10, None), (12, None)], true);
        assert_eq!((freed.disk_peak(), freed.disk_growth()), (0, 0), "a run during which space was freed cost nothing");
    }

    /// C3 (review r1): on macOS the swap file grows into free disk (19 Dec, 2 GB). That fall is not the build's: its
    /// peak is the fall less what swap grew at that moment. Where swap is its own partition, nothing comes off.
    #[test]
    fn swap_growth_is_not_booked_as_the_builds_disk() {
        let gb = 1u64 << 30;
        let readings = [(20 * gb, Some(gb)), (17 * gb, Some(3 * gb)), (18 * gb, Some(3 * gb))];
        let u = run(&readings, true);
        assert_eq!((u.disk_peak(), u.disk_growth(), u.swap_grew), (gb, 0, 2 * gb), "{u:?}");
        assert_eq!(u.disk_free_min, 17 * gb, "the raw reading is kept for the record");
        assert_eq!(run(&readings, false).disk_peak(), 3 * gb, "swap on its own partition takes no disk");
    }

    /// The sampler measures this test's own process group: a real reading, not a fixture.
    #[cfg(unix)]
    #[test]
    fn the_sampler_reads_this_machine() {
        let pgid = unsafe { libc::getpgrp() } as u32;
        let s = Sampler::start(std::env::temp_dir(), pgid).expect("free disk reads");
        let u = s.stop().unwrap();
        assert!(u.disk_free_start > 0 && u.memory_peak > 0, "{u:?}");
    }
}
