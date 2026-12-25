//! The process table, read to prove that a pid is the process loom means before it signals one. A pid is reused once
//! its process ends, so a recorded pid proves nothing by itself: the process must still run, run the program it
//! should, have started when it should, and be read again unchanged just before the signal.

use std::time::Duration;

use crate::clock::Ts;

/// One row of the process table.
#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: i64,
    pub ppid: i64,
    /// When it started, to the second (from `ps`'s elapsed time).
    pub started_at: Ts,
    /// Its program's file name.
    pub comm: String,
}

/// Two reads of one process's start differ by `ps`'s rounding of its elapsed time.
const SAME_START: Duration = Duration::from_secs(2);

/// `ps -o pid=,ppid=,etime=,comm=` rows read at `now`.
pub fn parse(text: &str, now: Ts) -> Vec<Proc> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid = words.next()?.parse().ok()?;
            let ppid = words.next()?.parse().ok()?;
            let running = elapsed(words.next()?)?;
            let path = words.collect::<Vec<_>>().join(" ");
            let comm = std::path::Path::new(&path).file_name()?.to_string_lossy().into_owned();
            Some(Proc { pid, ppid, started_at: now.minus(running), comm })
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

/// This machine's process table now; `None` when it can't be read.
pub fn table() -> Option<Vec<Proc>> {
    #[cfg(unix)]
    {
        let now = crate::clock::Clock::now(&crate::clock::SystemClock);
        super::run("ps", &["-axo", "pid=,ppid=,etime=,comm="]).map(|t| parse(&t, now))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// What a pid must be before loom signals it.
pub struct Expect<'a> {
    /// The programs it may run (`claude`, `codex`).
    pub programs: &'a [&'a str],
    /// It started no earlier than this: a process older than what it should belong to is another one.
    pub started_after: Option<Ts>,
    /// Pids it must not be: another process loom must leave alone (its session's own).
    pub not: &'a [i64],
}

/// The row of `pid` when it is the process `expect` describes, else why not.
pub fn prove(rows: Option<&[Proc]>, pid: i64, expect: &Expect) -> Result<Proc, String> {
    let rows = rows.ok_or_else(|| "loom couldn't read the process table".to_string())?;
    if pid <= 1 {
        return Err(format!("{pid} is not a process loom stops"));
    }
    if expect.not.contains(&pid) {
        return Err(format!("process {pid} is its session's own"));
    }
    let row = rows.iter().find(|p| p.pid == pid).ok_or_else(|| format!("process {pid} is not running"))?;
    if !expect.programs.contains(&row.comm.as_str()) {
        return Err(format!("process {pid} runs {}, not an agent", row.comm));
    }
    if let Some(after) = expect.started_after
        && row.started_at.plus(SAME_START) < after
    {
        return Err(format!("process {pid} started before it, so the pid belongs to another process now"));
    }
    Ok(row.clone())
}

/// `before`'s process is still running in `rows`: the same pid, program and start.
pub fn same(before: &Proc, rows: Option<&[Proc]>) -> bool {
    rows.and_then(|rows| rows.iter().find(|p| p.pid == before.pid)).is_some_and(|now| {
        now.comm == before.comm
            && now.started_at.plus(SAME_START) >= before.started_at
            && before.started_at.plus(SAME_START) >= now.started_at
    })
}

/// Signals `before`'s process when the table, read again just now, shows it unchanged; else says why not.
pub fn signal_if_same(
    before: &Proc,
    reread: &dyn Fn() -> Option<Vec<Proc>>,
    signal: &dyn Fn(i64) -> Result<(), String>,
) -> Result<(), String> {
    if !same(before, reread().as_deref()) {
        return Err(format!("process {} changed or ended just now", before.pid));
    }
    signal(before.pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> Ts {
        Ts::from_unix_ms(secs * 1000)
    }

    fn row(pid: i64, started: i64, comm: &str) -> Proc {
        Proc { pid, ppid: 1, started_at: at(started), comm: comm.into() }
    }

    #[test]
    fn rows_read_their_start_from_the_elapsed_time() {
        let rows =
            parse("  4242     1  01:02:03 /usr/local/bin/claude\n 77 4242 2-00:00:05 codex\nbad line\n", at(100_000));
        assert_eq!(
            rows,
            [row(4242, 100_000 - 3723, "claude"), Proc { ppid: 4242, ..row(77, 100_000 - 172_805, "codex") }]
        );
    }

    #[test]
    fn only_a_running_agent_started_since_and_not_excluded_is_proven() {
        let rows = vec![row(10, 1000, "claude"), row(11, 500, "claude"), row(12, 1000, "zsh")];
        let expect = |not: &'static [i64]| Expect { programs: &["claude", "codex"], started_after: Some(at(900)), not };
        assert_eq!(prove(Some(&rows), 10, &expect(&[])).map(|p| p.pid), Ok(10));
        assert!(prove(None, 10, &expect(&[])).unwrap_err().contains("process table"));
        assert!(prove(Some(&rows), 10, &expect(&[10])).unwrap_err().contains("session's own"));
        assert!(prove(Some(&rows), 13, &expect(&[])).unwrap_err().contains("not running"));
        assert!(prove(Some(&rows), 12, &expect(&[])).unwrap_err().contains("runs zsh"));
        assert!(prove(Some(&rows), 11, &expect(&[])).unwrap_err().contains("another process"));
        assert!(prove(Some(&rows), 1, &expect(&[])).is_err());
    }

    #[test]
    fn a_signal_goes_only_to_the_same_process_read_again() {
        let before = row(10, 1000, "claude");
        let signalled = std::cell::RefCell::new(Vec::new());
        let signal = |pid: i64| {
            signalled.borrow_mut().push(pid);
            Ok(())
        };
        assert!(signal_if_same(&before, &|| Some(vec![row(10, 1001, "claude")]), &signal).is_ok(), "rounding");
        assert!(signal_if_same(&before, &|| Some(vec![row(10, 1500, "claude")]), &signal).is_err(), "pid reused");
        assert!(signal_if_same(&before, &|| Some(vec![row(10, 1000, "node")]), &signal).is_err(), "another program");
        assert!(signal_if_same(&before, &|| Some(vec![]), &signal).is_err(), "ended");
        assert!(signal_if_same(&before, &|| None, &signal).is_err(), "unreadable");
        assert_eq!(signalled.into_inner(), [10]);
    }
}
