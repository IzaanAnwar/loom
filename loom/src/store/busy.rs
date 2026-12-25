//! A busy database: how a write waits for the lock (jittered backoff within a budget), who holds it (a marker
//! beside the database that every loom writer keeps), and which write transactions run long (a log beside it).

use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::panic::Location;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::ErrorCode as SqlCode;

use crate::clock::{Clock, SystemClock};
use crate::error::{Error, ErrorCode};

/// How long a write waits for the lock before it gives up.
pub const BUDGET: Duration = Duration::from_secs(30);
/// The first pause between tries; each later one doubles, up to `MAX_PAUSE`.
const FIRST_PAUSE: Duration = Duration::from_millis(10);
const MAX_PAUSE: Duration = Duration::from_millis(250);
/// A write transaction that holds the lock longer than this is logged with its op.
pub const SLOW: Duration = Duration::from_millis(50);
/// The slow-write log starts again past this size.
const LOG_MAX: u64 = 1 << 20;
/// The holder marker's fixed length, so each mark overwrites the last in place.
const MARK_LEN: usize = 240;

/// A hook's budget: its runtime gives up on it after 10 s, so even its open-time writes wait less.
const HOOK_BUDGET: Duration = Duration::from_secs(5);

/// The budget of a command whose failure stops a merge or loses what it records: it outwaits a long sync.
const PATIENT_BUDGET: Duration = Duration::from_secs(120);
/// The commands `loom pr merge` runs, and evidence that would otherwise be lost.
const PATIENT: [&str; 3] = ["loom gate check", "loom evidence add", "loom sync gh"];

/// The wait budget: `BUDGET` (`HOOK_BUDGET` in a hook, `PATIENT_BUDGET` for a `PATIENT` command), or
/// `LOOM_BUSY_BUDGET_MS` in a test build.
pub fn budget() -> Duration {
    #[cfg(feature = "test-fault")]
    if let Some(ms) = std::env::var("LOOM_BUSY_BUDGET_MS").ok().and_then(|v| v.parse().ok()) {
        return Duration::from_millis(ms);
    }
    budget_for(command())
}

fn budget_for(command: &str) -> Duration {
    match command {
        c if c.starts_with("loom hook") => HOOK_BUDGET,
        c if PATIENT.contains(&c) => PATIENT_BUDGET,
        _ => BUDGET,
    }
}

/// Another connection holds the lock. `SQLITE_LOCKED` is a conflict within one connection, which waiting won't end.
pub fn is_busy(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(SqlCode::DatabaseBusy)
}

/// The pause after try `attempt` (from 0): `FIRST_PAUSE` doubled per try up to `MAX_PAUSE`, then cut by `roll` to
/// between half and all of it, so writers that wait together don't retry together.
pub fn pause(attempt: u32, roll: u64) -> Duration {
    let full = FIRST_PAUSE.saturating_mul(1 << attempt.min(16)).min(MAX_PAUSE);
    let half = full / 2;
    let spread = half.as_nanos() as u64;
    half + Duration::from_nanos(roll % (spread + 1))
}

/// A random number for `pause`.
fn roll() -> u64 {
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(Instant::now().elapsed().as_nanos());
    h.finish()
}

/// Milliseconds this process spent retrying a busy database (`retry`), from its first busy try to its last.
static WAITED_MS: AtomicU64 = AtomicU64::new(0);

/// How long this process has waited on a busy database so far.
pub fn waited() -> Duration {
    Duration::from_millis(WAITED_MS.load(Ordering::Relaxed))
}

/// Runs `f` until it is not busy or `end` passes, pausing between tries. None: still busy at `end`. The time from
/// the first busy try on counts in `waited`.
pub fn retry<T>(end: Instant, mut f: impl FnMut() -> rusqlite::Result<T>) -> rusqlite::Result<Option<T>> {
    let mut attempt = 0;
    let mut first_busy: Option<Instant> = None;
    let out = loop {
        match f() {
            Ok(v) => break Ok(Some(v)),
            Err(e) if is_busy(&e) => {
                first_busy.get_or_insert_with(Instant::now);
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break Ok(None);
                }
                std::thread::sleep(pause(attempt, roll()).min(left));
                attempt = attempt.saturating_add(1);
            }
            Err(e) => break Err(e),
        }
    };
    if let Some(at) = first_busy {
        WAITED_MS.fetch_add(at.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
    out
}

/// The error a write gives once the database stayed busy for `waited` (exit 75, EX_TEMPFAIL).
pub fn stayed_busy(waited: Duration, holder: Option<String>) -> Error {
    let held = holder.map(|h| format!(" (held by {h})")).unwrap_or_default();
    Error::new(ErrorCode::Busy, format!("loom's database stayed busy for {}{held}: retry", span(waited)))
}

/// The error a single statement gives once SQLite's own wait for the lock ran out.
pub fn statement_busy() -> Error {
    Error::new(ErrorCode::Busy, "loom's database stayed busy: retry")
}

fn span(d: Duration) -> String {
    match d.subsec_millis() {
        0 => format!("{}s", d.as_secs()),
        _ => format!("{}ms", d.as_millis()),
    }
}

/// What a write is for: the command's words (`wait timer`, `serve`) and the line that asked for it.
pub fn op(at: &Location) -> String {
    format!("{} at {}:{}", command(), at.file(), at.line())
}

/// The command's leading words, only those that look like subcommands, so no argument's text is kept.
fn command() -> &'static str {
    static WORDS: OnceLock<String> = OnceLock::new();
    WORDS.get_or_init(|| {
        let words: Vec<String> = std::env::args()
            .skip(1)
            .filter(|a| !a.starts_with('-'))
            .take_while(|a| !a.is_empty() && a.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
            .take(2)
            .collect();
        format!("loom {}", words.join(" ")).trim_end().to_string()
    })
}

fn beside(db: &Path, suffix: &str) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Clears the holder mark when dropped, so a panic inside a write doesn't leave this process named.
pub struct Marked<'a> {
    holder: &'a mut Holder,
    cleared: bool,
}

impl<'a> Marked<'a> {
    pub fn new(holder: &'a mut Holder, op: &str) -> Marked<'a> {
        holder.mark(Some(op));
        Marked { holder, cleared: false }
    }

    pub fn clear(&mut self) {
        if !self.cleared {
            self.holder.mark(None);
            self.cleared = true;
        }
    }
}

impl Drop for Marked<'_> {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The marker beside the database naming the loom process that holds its write lock. Each writer marks it once it
/// has the lock and clears it before it lets go, so while the lock is held by loom the marker names who holds it.
pub struct Holder {
    path: PathBuf,
    file: Option<File>,
}

impl Holder {
    pub fn new(db: &Path) -> Holder {
        Holder { path: beside(db, "-writer"), file: None }
    }

    /// Marks this process as the holder for `op`, or (None) clears the mark. A mark that can't be written
    /// only leaves the holder unnamed.
    pub fn mark(&mut self, op: Option<&str>) {
        let text = match op {
            Some(op) => format!("pid {} {op}", std::process::id()),
            None => "free".to_string(),
        };
        let mut buf = vec![b' '; MARK_LEN];
        let n = text.len().min(MARK_LEN - 1);
        buf[..n].copy_from_slice(&text.as_bytes()[..n]);
        buf[MARK_LEN - 1] = b'\n';
        if self.file.is_none() {
            self.file = crate::sys::open_private(OpenOptions::new().write(true).create(true), &self.path).ok();
        }
        if let Some(f) = &self.file {
            let _ = write_at_start(f, &buf);
        }
    }

    /// The holder the marker names, while that process still runs.
    pub fn named(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.path).ok()?;
        let text = text.trim();
        let rest = text.strip_prefix("pid ")?;
        let (pid, op) = rest.split_once(' ').unwrap_or((rest, ""));
        let pid: u32 = pid.parse().ok()?;
        crate::sys::alive(pid).then(|| format!("pid {pid}, {op}").trim_end_matches([',', ' ']).to_string())
    }
}

#[cfg(unix)]
fn write_at_start(f: &File, buf: &[u8]) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(f, buf, 0)
}

#[cfg(windows)]
fn write_at_start(f: &File, buf: &[u8]) -> std::io::Result<()> {
    std::os::windows::fs::FileExt::seek_write(f, buf, 0).map(|_| ())
}

/// Logs a write transaction that held the lock for `held`, when that is over `SLOW`, to the log beside the
/// database. Best-effort: a log that can't be written loses the line.
pub fn log_slow(db: &Path, held: Duration, op: &str) {
    if held <= SLOW {
        return;
    }
    let path = beside(db, "-slow.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::remove_file(&path);
    }
    let at = SystemClock.now();
    let line = format!("{at} pid {} held {}ms {op}\n", std::process::id(), held.as_millis());
    if let Ok(mut f) = crate::sys::open_private(OpenOptions::new().append(true).create(true), &path) {
        let _ = std::io::Write::write_all(&mut f, line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A merge's own commands and evidence wait out a long sync; hooks wait less; the rest the usual 30 s.
    #[test]
    fn a_merges_commands_wait_longer_than_others() {
        assert_eq!(budget_for("loom gate check"), PATIENT_BUDGET);
        assert_eq!(budget_for("loom evidence add"), PATIENT_BUDGET);
        assert_eq!(budget_for("loom sync gh"), PATIENT_BUDGET);
        assert_eq!(budget_for("loom hook pre-bash"), HOOK_BUDGET);
        assert_eq!(budget_for("loom inbox"), BUDGET);
        assert!(PATIENT_BUDGET > Duration::from_secs(60), "longer than the longest sync hold seen");
    }

    /// Pauses double from 10 ms to a 250 ms cap, each a random share between half and all of its step.
    #[test]
    fn pauses_back_off_and_spread() {
        let steps = [10, 20, 40, 80, 160, 250, 250];
        for (attempt, ms) in steps.iter().enumerate() {
            let full = Duration::from_millis(*ms);
            assert_eq!(pause(attempt as u32, 0), full / 2, "try {attempt}: the least is half its step");
            let spread = (full / 2).as_nanos() as u64;
            assert_eq!(pause(attempt as u32, spread), full, "try {attempt}: the most is its whole step");
        }
        assert_eq!(pause(u32::MAX, 0), MAX_PAUSE / 2, "no overflow however many tries");
        let rolls: std::collections::HashSet<Duration> = (0..20).map(|_| pause(3, roll())).collect();
        assert!(rolls.len() > 1, "writers waiting together pause for different times");
    }

    #[test]
    fn the_message_names_the_wait_and_the_holder() {
        let e = stayed_busy(BUDGET, Some("pid 7, loom serve".into()));
        assert_eq!(e.exit, 75);
        assert_eq!(e.message, "loom's database stayed busy for 30s (held by pid 7, loom serve): retry");
        let short = stayed_busy(Duration::from_millis(400), None);
        assert_eq!(short.message, "loom's database stayed busy for 400ms: retry");
    }
}
