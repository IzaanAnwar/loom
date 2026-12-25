//! What one heavy run uses while it runs: free disk on the build volume and the resident memory of the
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
/// owner's laptop, so it is read once per scan and filtered per folder), except this process's own working folder:
/// loom checking a folder it was started in is not a holder of it. An error when `lsof` gives nothing: without the
/// list nothing can be proven unused.
pub fn open_files() -> Result<OpenFiles, String> {
    open_files_within(LSOF_DEADLINE)
}

/// `open_files`, given up after `limit` (at most `LSOF_DEADLINE`).
pub fn open_files_within(limit: std::time::Duration) -> Result<OpenFiles, String> {
    // `-b` and `-w` keep it off calls that can hang on a stale network mount; past the deadline it can't list.
    let mut lsof = std::process::Command::new("lsof");
    lsof.args(["-b", "-w", "-nP", "-Fpfn"]);
    let text = output_within(lsof, limit.min(LSOF_DEADLINE))?;
    if text.trim().is_empty() {
        return Err("lsof listed no open files".into());
    }
    Ok(OpenFiles(parse_lsof(&text, std::process::id())))
}

/// What `cmd` prints, or an error when it can't run or is still running at `deadline` (it is killed then).
fn output_within(mut cmd: std::process::Command, deadline: std::time::Duration) -> Result<String, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {name}: {e}"))?;
    let mut stdout = child.stdout.take().ok_or_else(|| format!("cannot read {name}"))?;
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut text);
        text
    });
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} gave no answer within {} s", deadline.as_secs_f32()));
            }
        }
    }
    let text = reader.join().unwrap_or_default();
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// How long one listing of open files may take.
const LSOF_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

/// The paths of `lsof -Fpfn` output, but `me`'s own working folder.
fn parse_lsof(text: &str, me: u32) -> BTreeSet<PathBuf> {
    let (mut pid, mut fd) = (0u32, "");
    let mut out = BTreeSet::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            pid = p.parse().unwrap_or(0);
        } else if let Some(f) = line.strip_prefix('f') {
            fd = f;
        } else if let Some(name) = line.strip_prefix('n')
            && !(pid == me && fd == "cwd")
        {
            out.insert(PathBuf::from(name));
        }
    }
    out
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

/// On macOS the swap files (`/System/Volumes/VM/swapfile*`) live in the same APFS container as the data volume, so a
/// new swap file takes free disk (2 GB at a time). That is memory pressure, not the run's files, and it is taken
/// out of a run's disk numbers when they come from free disk. What takes disk is the files' total size (`vm.swapusage`
/// total), not the swap in use inside them. Elsewhere swap is usually its own partition.
const SWAP_TAKES_DISK: bool = cfg!(target_os = "macos");
/// Bytes a folder takes on disk: the allocated size of every file under it, each hard link once (Cargo links
/// `deps/<bin>` to `<profile>/<bin>`), never through a symlink. A folder that isn't there takes 0.
pub fn dir_bytes(root: &Path) -> u64 {
    let mut seen: BTreeSet<(u64, u64)> = BTreeSet::new();
    let mut total = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() && first_link(&meta, &mut seen) {
                total += allocated(&meta);
            }
        }
    }
    total
}

#[cfg(unix)]
fn first_link(meta: &std::fs::Metadata, seen: &mut BTreeSet<(u64, u64)>) -> bool {
    use std::os::unix::fs::MetadataExt;
    meta.nlink() < 2 || seen.insert((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn first_link(_: &std::fs::Metadata, _: &mut BTreeSet<(u64, u64)>) -> bool {
    true
}

#[cfg(unix)]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}

#[cfg(not(unix))]
fn allocated(meta: &std::fs::Metadata) -> u64 {
    meta.len()
}

/// One run's measurements. Its disk cost is free disk's fall less swap-file growth: anything else writing to the
/// volume meanwhile counts too, which only over-reserves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub disk_free_start: u64,
    pub disk_free_min: u64,
    pub disk_free_end: u64,
    pub memory_peak: u64,
    /// The swap files' total size when the run started, when it could be read.
    pub swap_files_start: Option<u64>,
    /// The most the swap files grew over their start while the run went.
    pub swap_grew: u64,
    /// Free disk's largest fall, less swap-file growth at that moment.
    pub disk_peak: u64,
    /// The same at the end.
    pub disk_growth: u64,
}

impl Usage {
    fn new(free: u64, swap_files: Option<u64>) -> Usage {
        Usage {
            disk_free_start: free,
            disk_free_min: free,
            disk_free_end: free,
            swap_files_start: swap_files,
            ..Default::default()
        }
    }

    /// Takes one reading of free disk and the swap files' total size.
    fn see(&mut self, free: Option<u64>, swap_files: Option<u64>, swap_takes_disk: bool) {
        let grew = match (self.swap_files_start, swap_files) {
            (Some(start), Some(now)) => now.saturating_sub(start),
            _ => 0,
        };
        self.swap_grew = self.swap_grew.max(grew);
        if let Some(free) = free {
            let own = self.disk_free_start.saturating_sub(free).saturating_sub(if swap_takes_disk { grew } else { 0 });
            self.disk_free_min = self.disk_free_min.min(free);
            self.disk_free_end = free;
            self.disk_peak = self.disk_peak.max(own);
            self.disk_growth = own;
        }
    }
}

/// Samples a running command until stopped; `stop` returns what it saw.
pub struct Sampler {
    stop: mpsc::Sender<()>,
    thread: JoinHandle<Usage>,
}

impl Sampler {
    /// Starts sampling the volume of `disk` and process group `pgid`. None when free disk can't be read at all.
    pub fn start(disk: PathBuf, pgid: u32) -> Option<Sampler> {
        let first = disk_free(&disk)?;
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let mut u = Usage::new(first, super::swap_files());
            let sample = |u: &mut Usage| {
                u.see(disk_free(&disk), super::swap_files(), SWAP_TAKES_DISK);
                if let Some(rss) = group_rss(pgid) {
                    u.memory_peak = u.memory_peak.max(rss);
                }
            };
            sample(&mut u);
            while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(SAMPLE_EVERY) {
                sample(&mut u);
            }
            sample(&mut u);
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

    /// A listing that hangs (lsof on a stale network mount) is killed at its deadline and read as "can't list", so
    /// nothing is freed on it and no waiter hangs with it.
    #[cfg(unix)]
    #[test]
    fn a_listing_past_its_deadline_is_killed_and_lists_nothing() {
        let mut hang = std::process::Command::new("sh");
        hang.args(["-c", "echo started; exec sleep 30"]);
        let started = std::time::Instant::now();
        let err = output_within(hang, std::time::Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("gave no answer within 0.3 s"), "{err}");
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "killed, not waited out");
        let mut quick = std::process::Command::new("sh");
        quick.args(["-c", "echo listed"]);
        assert_eq!(output_within(quick, std::time::Duration::from_secs(10)).unwrap(), "listed\n");
    }

    #[test]
    fn a_groups_memory_is_the_sum_of_its_processes() {
        let ps = "  100   2048\n  100  1024\n  200 999999\n garbage\n";
        let by = sum_rss_by_group(ps);
        assert_eq!(by.get(&100), Some(&(3072 * 1024)));
        assert_eq!(by.get(&300), None);
    }

    /// Another process's working folder holds a folder; the checker's own does not.
    #[test]
    fn the_checkers_own_working_folder_is_no_holder() {
        let text = "p10\nfcwd\nn/t/target\nftxt\nn/bin/zsh\np20\nfcwd\nn/t/target/debug\nf3\nn/t/target/debug/x\n";
        let open = OpenFiles(parse_lsof(text, 20));
        assert_eq!(
            open.under(Path::new("/t/target")),
            BTreeSet::from([PathBuf::from("/t/target"), PathBuf::from("/t/target/debug/x")])
        );
        assert_eq!(OpenFiles(parse_lsof(text, 99)).under(Path::new("/t/target")).len(), 3, "another checker sees both");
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
        assert_eq!((u.disk_peak, u.disk_growth, u.disk_free_min), (6, 2, 4));
        let freed = run(&[(10, None), (10, None), (12, None)], true);
        assert_eq!((freed.disk_peak, freed.disk_growth), (0, 0), "a run during which space was freed cost nothing");
    }

    /// What takes disk is the swap files' total size, not the swap in use inside them. Free disk falls
    /// 3 GB while macOS adds a 1 GiB swap file: the run took 2. The swap in use rising inside files already there takes
    /// no disk, so nothing comes off for it.
    #[test]
    fn the_swap_files_growth_is_not_booked_as_the_runs_disk() {
        let gb = 1u64 << 30;
        let readings = [(20 * gb, Some(2 * gb)), (17 * gb, Some(3 * gb)), (18 * gb, Some(3 * gb))];
        let u = run(&readings, true);
        assert_eq!((u.disk_peak, u.disk_growth, u.swap_grew), (2 * gb, gb, gb), "{u:?}");
        assert_eq!(u.disk_free_min, 17 * gb, "the raw reading is kept for the record");
        assert_eq!(run(&readings, false).disk_peak, 3 * gb, "swap on its own partition takes no disk");
        let p = crate::host::parse_swap_files("total = 2048.00M  used = 994.25M  free = 1053.75M  (encrypted)");
        assert_eq!(p, Some(2048 << 20), "the files' total, not what is used in them");
    }

    /// A folder's size counts each hard link once, and a missing folder is 0.
    #[cfg(unix)]
    #[test]
    fn a_folders_size_counts_hard_links_once() {
        let dir = std::env::temp_dir().join(format!("loom-usage-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(dir_bytes(&dir), 0);
        std::fs::create_dir_all(dir.join("deps")).unwrap();
        std::fs::write(dir.join("deps/bin-1"), vec![1u8; 64 * 1024]).unwrap();
        let one = dir_bytes(&dir);
        assert!(one >= 64 * 1024, "{one}");
        std::fs::hard_link(dir.join("deps/bin-1"), dir.join("bin")).unwrap();
        assert_eq!(dir_bytes(&dir), one, "the link takes no more disk");
        let _ = std::fs::remove_dir_all(&dir);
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
