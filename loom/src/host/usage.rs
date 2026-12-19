//! What one heavy run uses while it runs (CER-919): free disk on the build volume and the resident memory of the
//! run's process tree, sampled every few seconds, so its peak is measured and the next run of its kind is admitted
//! by what it really costs. And which files are open now, so nothing in use is ever reclaimed.

use std::collections::BTreeSet;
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
    let t = super::run("ps", &["-A", "-o", "pgid=,rss="])?;
    Some(sum_group_rss(&t, pgid))
}

fn sum_group_rss(ps: &str, pgid: u32) -> u64 {
    ps.lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            Some((w.next()?.parse::<u32>().ok()?, w.next()?.parse::<u64>().ok()?))
        })
        .filter(|(g, _)| *g == pgid)
        .map(|(_, kb)| kb * 1024)
        .sum()
}

/// Every path any process this user can see holds open under `root` (one `lsof` over the machine). An error when
/// `lsof` gives nothing: without the list nothing can be proven unused.
pub fn open_under(root: &Path) -> Result<BTreeSet<PathBuf>, String> {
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
    Ok(open_paths_under(&text, root))
}

fn open_paths_under(lsof: &str, root: &Path) -> BTreeSet<PathBuf> {
    lsof.lines().filter_map(|l| l.strip_prefix('n')).map(PathBuf::from).filter(|p| p.starts_with(root)).collect()
}

/// One run's measurements.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub disk_free_start: u64,
    pub disk_free_min: u64,
    pub disk_free_end: u64,
    pub memory_peak: u64,
}

impl Usage {
    pub fn disk_peak(&self) -> u64 {
        self.disk_free_start.saturating_sub(self.disk_free_min)
    }

    pub fn disk_growth(&self) -> u64 {
        self.disk_free_start.saturating_sub(self.disk_free_end)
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
            let mut u = Usage { disk_free_start: first, disk_free_min: first, disk_free_end: first, memory_peak: 0 };
            let sample = |u: &mut Usage| {
                if let Some(free) = disk_free(&disk) {
                    u.disk_free_min = u.disk_free_min.min(free);
                    u.disk_free_end = free;
                }
                if let Some(rss) = group_rss(pgid) {
                    u.memory_peak = u.memory_peak.max(rss);
                }
            };
            sample(&mut u);
            while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(SAMPLE_EVERY) {
                sample(&mut u);
            }
            if let Some(free) = disk_free(&disk) {
                u.disk_free_min = u.disk_free_min.min(free);
                u.disk_free_end = free;
            }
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
        assert_eq!(sum_group_rss(ps, 100), 3072 * 1024);
        assert_eq!(sum_group_rss(ps, 300), 0);
    }

    #[test]
    fn open_paths_are_kept_only_under_the_root() {
        let lsof = "p12\nn/t/target/debug/deps/loom-aa\nn/other/file\np13\nn/t/target/debug/deps/loom-bb\nf4\n";
        let open = open_paths_under(lsof, Path::new("/t/target"));
        assert_eq!(open.len(), 2);
        assert!(open.contains(Path::new("/t/target/debug/deps/loom-aa")));
    }

    #[test]
    fn peak_and_growth_come_from_free_disk() {
        let u = Usage { disk_free_start: 10, disk_free_min: 4, disk_free_end: 8, memory_peak: 1 };
        assert_eq!((u.disk_peak(), u.disk_growth()), (6, 2));
        let freed = Usage { disk_free_start: 10, disk_free_min: 10, disk_free_end: 12, memory_peak: 0 };
        assert_eq!((freed.disk_peak(), freed.disk_growth()), (0, 0), "a run during which space was freed cost nothing");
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
