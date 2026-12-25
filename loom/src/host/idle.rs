//! loom's own processes left running with nobody waiting on them: a `loom lock run`, `loom pr prove` or `loom wait`
//! whose parent is gone (launchd, pid 1, took it over) and that has run for a while, with every process under it.
//! These are the only processes ever stopped here; one loom didn't start never is.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use serde::Serialize;

/// Running this long with its parent gone, a loom job is left over rather than finishing.
pub const IDLE_AFTER: Duration = Duration::from_secs(30 * 60);
/// How long a stopped process may take to exit before it is killed.
const GRACE: Duration = Duration::from_secs(3);

/// One row of the process table.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub pid: u32,
    pub ppid: u32,
    pub running: Duration,
    pub rss_bytes: u64,
    pub args: String,
}

/// A leftover loom process and what runs under it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Idle {
    pub pid: u32,
    /// "heavy run", "proof" or "wait".
    pub kind: &'static str,
    /// Its command line, cut to a readable length.
    pub command: String,
    pub running_secs: u64,
    /// Its memory and that of every process under it.
    pub rss_bytes: u64,
    /// The processes under it, which stop with it.
    pub children: Vec<Child>,
    /// Why it counts as left over, in words.
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Child {
    pub pid: u32,
    pub command: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stopped {
    pub stopped: Vec<u32>,
    pub kept: Vec<Kept>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Kept {
    pub pid: u32,
    pub why: String,
}

/// `ps -o pid=,ppid=,etime=,rss=,args=` rows.
pub fn parse(text: &str) -> Vec<Row> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid = words.next()?.parse().ok()?;
            let ppid = words.next()?.parse().ok()?;
            let running = elapsed(words.next()?)?;
            let rss_bytes = words.next()?.parse::<u64>().ok()? * 1024;
            let args = words.collect::<Vec<_>>().join(" ");
            Some(Row { pid, ppid, running, rss_bytes, args })
        })
        .collect()
}

/// `ps`'s elapsed time, `[[dd-]hh:]mm:ss`.
fn elapsed(text: &str) -> Option<Duration> {
    let (days, clock) = match text.split_once('-') {
        Some((d, rest)) => (d.parse::<u64>().ok()?, rest),
        None => (0, text),
    };
    let parts: Vec<u64> = clock.split(':').map(str::parse).collect::<Result<_, _>>().ok()?;
    let secs = match parts.as_slice() {
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => return None,
    };
    Some(Duration::from_secs(days * 86_400 + secs))
}

/// Which loom job a command line is, when it is one that ends by itself: a heavy run, a proof or a wait.
fn kind(args: &str) -> Option<&'static str> {
    let words: Vec<&str> = args.split_whitespace().take_while(|w| *w != "--").collect();
    let program = std::path::Path::new(words.first()?).file_name()?.to_string_lossy().into_owned();
    if program != "loom" {
        return None;
    }
    let has = |pair: [&str; 2]| words.windows(2).any(|w| w == pair);
    let first = words.iter().skip(1).find(|w| !w.starts_with('-'));
    if has(["lock", "run"]) {
        Some("heavy run")
    } else if has(["pr", "prove"]) {
        Some("proof")
    } else if first == Some(&"wait") {
        Some("wait")
    } else {
        None
    }
}

fn shorten(args: &str) -> String {
    const MAX: usize = 160;
    if args.chars().count() <= MAX {
        args.to_string()
    } else {
        format!("{}…", args.chars().take(MAX - 1).collect::<String>())
    }
}

/// The leftover loom processes in `rows`, never `me` or a process it runs under.
pub fn find(rows: &[Row], me: u32) -> Vec<Idle> {
    let by_pid: BTreeMap<u32, &Row> = rows.iter().map(|r| (r.pid, r)).collect();
    let mut mine = vec![me];
    let mut at = me;
    while let Some(row) = by_pid.get(&at).filter(|r| r.ppid > 1 && r.ppid != at) {
        mine.push(row.ppid);
        at = row.ppid;
    }
    rows.iter()
        .filter(|r| r.ppid == 1 && r.running >= IDLE_AFTER && !mine.contains(&r.pid))
        .filter_map(|r| {
            let kind = kind(&r.args)?;
            let children = under(rows, r.pid);
            let rss_bytes =
                r.rss_bytes + children.iter().filter_map(|c| by_pid.get(&c.pid)).map(|c| c.rss_bytes).sum::<u64>();
            let hours = r.running.as_secs() / 3600;
            let age = if hours > 0 { format!("{hours}h") } else { format!("{}m", r.running.as_secs() / 60) };
            Some(Idle {
                pid: r.pid,
                kind,
                command: shorten(&r.args),
                running_secs: r.running.as_secs(),
                rss_bytes,
                children,
                why: format!("a {kind} whose caller is gone, running {age}"),
            })
        })
        .collect()
}

/// Every process under `pid`, nearest first.
fn under(rows: &[Row], pid: u32) -> Vec<Child> {
    let mut out: Vec<Child> = Vec::new();
    let mut parents = vec![pid];
    while let Some(parent) = parents.pop() {
        for r in rows.iter().filter(|r| r.ppid == parent && r.pid != pid) {
            if out.iter().all(|c| c.pid != r.pid) {
                out.push(Child { pid: r.pid, command: shorten(&r.args) });
                parents.push(r.pid);
            }
        }
    }
    out
}

/// The process table; `None` when it can't be read. A test build reads the file `LOOM_TEST_IDLE_TABLE` names.
pub(crate) fn table() -> Option<Vec<Row>> {
    #[cfg(any(test, feature = "test-fault"))]
    {
        let file = std::env::var_os("LOOM_TEST_IDLE_TABLE").filter(|f| !f.is_empty())?;
        std::fs::read_to_string(file).ok().map(|t| parse(&t))
    }
    #[cfg(all(unix, not(any(test, feature = "test-fault"))))]
    {
        crate::host::run("ps", &["-A", "-ww", "-o", "pid=,ppid=,etime=,rss=,args="]).map(|t| parse(&t))
    }
    #[cfg(all(not(unix), not(any(test, feature = "test-fault"))))]
    {
        None
    }
}

/// loom's leftover processes on this machine now.
pub fn list() -> Vec<Idle> {
    table().map(|rows| find(&rows, std::process::id())).unwrap_or_default()
}

/// Stops the listed processes that are still loom's leftovers when read again now, each with everything under it:
/// a polite stop first, then a kill for what is still there after a few seconds. Any other pid is kept, with why.
pub fn stop(pids: &[u32]) -> Stopped {
    stop_in(table(), pids, &table, GRACE)
}

/// Stops each of `pids` that `rows` shows as a leftover, with its children: SIGTERM, then after `grace` SIGKILL to
/// those still running, each checked again in `reread` first so a pid taken by a new process since is left alone.
fn stop_in(rows: Option<Vec<Row>>, pids: &[u32], reread: &dyn Fn() -> Option<Vec<Row>>, grace: Duration) -> Stopped {
    let Some(rows) = rows else {
        let kept = pids.iter().map(|&pid| Kept { pid, why: "the process table could not be read".into() }).collect();
        return Stopped { stopped: Vec::new(), kept };
    };
    let read = Instant::now();
    let idle = find(&rows, std::process::id());
    let mut out = Stopped::default();
    let mut going: Vec<u32> = Vec::new();
    for &pid in pids {
        match idle.iter().find(|i| i.pid == pid) {
            Some(i) => {
                going.push(pid);
                going.extend(i.children.iter().map(|c| c.pid));
                out.stopped.push(pid);
            }
            None => out.kept.push(Kept { pid, why: "not one of loom's leftover processes now".into() }),
        }
    }
    for &pid in &going {
        signal(pid, Signal::Stop);
    }
    let until = Instant::now() + grace;
    while going.iter().any(|&p| crate::sys::alive(p)) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    let left: Vec<u32> = going.iter().copied().filter(|&p| crate::sys::alive(p)).collect();
    if left.is_empty() {
        return out;
    }
    let before: BTreeMap<u32, &Row> = rows.iter().map(|r| (r.pid, r)).collect();
    let now = reread().unwrap_or_default();
    for pid in left {
        if before.get(&pid).is_some_and(|was| same_process(was, &now, read.elapsed())) {
            signal(pid, Signal::Kill);
        }
    }
    out
}

/// `ps` gives running times in whole seconds, so two readings of one process can differ by this much.
const TABLE_STEP: Duration = Duration::from_secs(2);

/// Whether the process `was` (a row of the table read `since` ago) is still the one under its pid in `now`: alive
/// there, running the same command, and started at the same moment (its running time grew by `since`). A pid taken
/// by a new process since fails all three in practice; check this right before signalling a pid read earlier.
pub(crate) fn same_process(was: &Row, now: &[Row], since: Duration) -> bool {
    let Some(is) = now.iter().find(|r| r.pid == was.pid) else { return false };
    let expected = was.running + since;
    is.args == was.args && is.running + TABLE_STEP >= expected && is.running <= expected + TABLE_STEP
}

enum Signal {
    Stop,
    Kill,
}

fn signal(pid: u32, how: Signal) {
    #[cfg(unix)]
    {
        let sig = match how {
            Signal::Stop => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: kill(2) on one pid read from the process table just now; a stale pid is harmless (ESRCH).
        unsafe { libc::kill(pid as libc::pid_t, sig) };
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, how);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Row> {
        parse(
            "  10     1  02:10:00  2048 /usr/local/bin/loom lock run heavy -- cargo test\n\
               11    10  02:09:59  4096 cargo test\n\
               12    11  02:09:00  1024 /tmp/t/debug/deps/cli-abc\n\
               20     1  1-00:00:00  512 /x/.target/debug/loom --json pr prove loom#5\n\
               30     1     05:00   512 loom lock run heavy -- sleep 9\n\
               40   300  03:00:00   512 loom wait ci loom#4\n\
               50     1  03:00:00   512 node server.js\n\
               60     1  03:00:00   512 /usr/local/bin/loom serve\n\
               70     1  03:00:00   512 /x/.target/debug/deps/loom-abc lock run heavy\n",
        )
    }

    /// Only orphaned loom heavy runs, proofs and waits past the idle time count, with everything under them.
    #[test]
    fn only_leftover_loom_jobs_count() {
        let idle = find(&rows(), 999);
        let pids: Vec<u32> = idle.iter().map(|i| i.pid).collect();
        assert_eq!(pids, [10, 20], "{idle:?}");
        assert_eq!(idle[0].kind, "heavy run");
        assert_eq!(idle[0].children.iter().map(|c| c.pid).collect::<Vec<_>>(), [11, 12]);
        assert_eq!(idle[0].rss_bytes, (2048 + 4096 + 1024) * 1024);
        assert_eq!(idle[0].running_secs, 7800);
        assert_eq!(idle[1].kind, "proof");
        assert!(idle[1].why.contains("24h"), "{}", idle[1].why);
    }

    /// The caller and the processes it runs under are never leftovers.
    #[test]
    fn the_caller_is_never_a_leftover() {
        let idle = find(&rows(), 12);
        assert!(idle.iter().all(|i| i.pid != 10), "{idle:?}");
    }

    #[test]
    fn elapsed_times_parse() {
        assert_eq!(elapsed("05:07"), Some(Duration::from_secs(307)));
        assert_eq!(elapsed("01:00:00"), Some(Duration::from_secs(3600)));
        assert_eq!(elapsed("2-00:00:01"), Some(Duration::from_secs(172_801)));
        assert_eq!(elapsed("x"), None);
    }

    /// A stop reads the table again: a pid that is no longer a leftover is kept, and nothing is signalled.
    #[test]
    fn a_pid_that_is_no_leftover_is_kept() {
        let none = || None;
        let done = stop_in(Some(rows()), &[50, 30, 11], &none, GRACE);
        assert!(done.stopped.is_empty(), "{done:?}");
        assert_eq!(done.kept.iter().map(|k| k.pid).collect::<Vec<_>>(), [50, 30, 11]);
        assert_eq!(stop_in(None, &[10], &none, GRACE).kept[0].why, "the process table could not be read");
    }

    /// Same pid, command and start: the same process. A new start, another command, or gone: not.
    #[test]
    fn a_pid_is_the_same_process_only_with_its_command_and_start() {
        let was = rows().into_iter().find(|r| r.pid == 10).unwrap();
        let later = |running: Duration, args: &str| vec![Row { running, args: args.into(), ..was.clone() }];
        let since = Duration::from_secs(60);
        assert!(same_process(&was, &later(was.running + since, &was.args), since));
        assert!(!same_process(&was, &later(Duration::from_secs(3), &was.args), since), "a new start");
        assert!(!same_process(&was, &later(was.running + since, "sleep 9"), since), "another command");
        assert!(!same_process(&was, &[], since), "gone");
    }

    /// A process of the test's own, shown to `stop_in` as a leftover heavy run: its pid, and how it ended.
    #[cfg(unix)]
    fn leftover(script: &str) -> (u32, Vec<Row>, std::sync::mpsc::Receiver<Option<i32>>) {
        use std::os::unix::process::ExitStatusExt;
        let mut child = std::process::Command::new("sh").args(["-c", script]).spawn().unwrap();
        let pid = child.id();
        let (tx, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait().ok().and_then(|s| s.signal()));
        });
        let row = Row {
            pid,
            ppid: 1,
            running: Duration::from_secs(7200),
            rss_bytes: 0,
            args: "loom lock run heavy -- sleep".into(),
        };
        (pid, vec![row], ended)
    }

    /// A leftover gets SIGTERM; one that ignores it gets SIGKILL after the grace, unless its pid now names a newer
    /// process, which is left alone.
    #[cfg(unix)]
    #[test]
    fn a_leftover_is_stopped_and_a_reused_pid_is_not_killed() {
        let (pid, rows, ended) = leftover("exec sleep 30");
        let same = rows.clone();
        let done = stop_in(Some(rows), &[pid], &move || Some(same.clone()), Duration::from_secs(2));
        assert_eq!(done.stopped, [pid]);
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)).unwrap(), Some(libc::SIGTERM));

        let (pid, rows, ended) = leftover("trap '' TERM; exec sleep 30");
        std::thread::sleep(Duration::from_millis(200));
        let mut newer = rows.clone();
        newer[0].running = Duration::from_secs(1);
        stop_in(Some(rows.clone()), &[pid], &move || Some(newer.clone()), Duration::from_millis(300));
        assert!(ended.recv_timeout(Duration::from_millis(500)).is_err(), "a newer process under the pid is kept");

        let same = rows.clone();
        stop_in(Some(rows), &[pid], &move || Some(same.clone()), Duration::from_millis(300));
        assert_eq!(ended.recv_timeout(Duration::from_secs(5)).unwrap(), Some(libc::SIGKILL));
    }
}
