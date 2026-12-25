//! Proving that a pid is the process loom means before it signals one. A pid is reused once its process ends, so a
//! recorded pid proves nothing by itself: the process must still run, run the program it should, have started when
//! it should, and be read again unchanged just before the signal. The table and that last check are `idle`'s, which
//! stops loom's own leftovers the same way.

use std::time::{Duration, Instant};

use super::idle::{self, Row};
use crate::clock::Ts;

/// The process table now; `None` when it can't be read.
pub fn table() -> Option<Vec<Row>> {
    idle::table()
}

/// A process as read at `at`: the row a later check compares with.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub row: Row,
    pub at: Instant,
}

impl Seen {
    pub fn pid(&self) -> i64 {
        i64::from(self.row.pid)
    }
}

/// The program a row runs: its command's file name, or its script's when a script runner starts it.
pub fn program(row: &Row) -> &str {
    fn name(word: &str) -> &str {
        word.rsplit('/').next().unwrap_or(word)
    }
    let mut words = row.args.split_whitespace().map(name);
    match words.next().unwrap_or_default() {
        "node" | "bun" | "deno" => words.next().unwrap_or_default(),
        first => first,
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

/// Two reads of one process's start differ by `ps`'s rounding of its elapsed time.
const ROUNDING: Duration = Duration::from_secs(2);

/// The process `pid` when it is the one `expect` describes, in `rows` read at `now`, else why not.
pub fn prove(rows: Option<&[Row]>, pid: i64, expect: &Expect, now: Ts) -> Result<Seen, String> {
    let at = Instant::now();
    let rows = rows.ok_or_else(|| "loom couldn't read the process table".to_string())?;
    if pid <= 1 {
        return Err(format!("{pid} is not a process loom stops"));
    }
    if expect.not.contains(&pid) {
        return Err(format!("process {pid} is its session's own"));
    }
    let row = rows.iter().find(|r| i64::from(r.pid) == pid).ok_or_else(|| format!("process {pid} is not running"))?;
    let runs = program(row);
    if !expect.programs.contains(&runs) {
        return Err(format!("process {pid} runs {runs}, not an agent"));
    }
    if let Some(after) = expect.started_after
        && now.minus(row.running).plus(ROUNDING) < after
    {
        return Err(format!("process {pid} started before it, so the pid belongs to another process now"));
    }
    Ok(Seen { row: row.clone(), at })
}

/// `seen` is still the same process in `rows`, read just now: the same command, started at the same moment.
pub fn same(seen: &Seen, rows: Option<&[Row]>) -> bool {
    rows.is_some_and(|rows| idle::same_process(&seen.row, rows, seen.at.elapsed()))
}

/// Signals `seen` when the table, read again just now, shows it unchanged; else says why not.
pub fn signal_if_same(
    seen: &Seen,
    reread: &dyn Fn() -> Option<Vec<Row>>,
    signal: &dyn Fn(i64) -> Result<(), String>,
) -> Result<(), String> {
    if !same(seen, reread().as_deref()) {
        return Err(format!("process {} changed or ended just now", seen.pid()));
    }
    signal(seen.pid())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> Ts {
        Ts::from_unix_ms(secs * 1000)
    }

    /// Process `pid` running `args`, started `ago` seconds before the read.
    fn row(pid: u32, ago: u64, args: &str) -> Row {
        Row { pid, ppid: 1, running: Duration::from_secs(ago), rss_bytes: 0, args: args.into() }
    }

    #[test]
    fn a_rows_program_is_its_commands_file_name() {
        assert_eq!(program(&row(1, 0, "/usr/local/bin/claude --resume x")), "claude");
        assert_eq!(program(&row(1, 0, "codex")), "codex");
        assert_eq!(program(&row(1, 0, "node /opt/lib/bin/claude --resume x")), "claude");
    }

    #[test]
    fn only_a_running_agent_started_since_and_not_excluded_is_proven() {
        let rows = vec![row(10, 100, "claude"), row(11, 600, "claude"), row(12, 100, "zsh")];
        let now = at(1000);
        let expect = |not: &'static [i64]| Expect { programs: &["claude", "codex"], started_after: Some(at(800)), not };
        assert_eq!(prove(Some(&rows), 10, &expect(&[]), now).map(|p| p.pid()), Ok(10));
        assert!(prove(None, 10, &expect(&[]), now).unwrap_err().contains("process table"));
        assert!(prove(Some(&rows), 10, &expect(&[10]), now).unwrap_err().contains("session's own"));
        assert!(prove(Some(&rows), 13, &expect(&[]), now).unwrap_err().contains("not running"));
        assert!(prove(Some(&rows), 12, &expect(&[]), now).unwrap_err().contains("runs zsh"));
        assert!(prove(Some(&rows), 11, &expect(&[]), now).unwrap_err().contains("another process"));
        assert!(prove(Some(&rows), 1, &expect(&[]), now).is_err());
    }

    #[test]
    fn a_signal_goes_only_to_the_same_process_read_again() {
        let seen = Seen { row: row(10, 100, "claude"), at: Instant::now() };
        let signalled = std::cell::RefCell::new(Vec::new());
        let signal = |pid: i64| {
            signalled.borrow_mut().push(pid);
            Ok(())
        };
        assert!(signal_if_same(&seen, &|| Some(vec![row(10, 101, "claude")]), &signal).is_ok(), "rounding");
        assert!(signal_if_same(&seen, &|| Some(vec![row(10, 3, "claude")]), &signal).is_err(), "pid reused");
        assert!(signal_if_same(&seen, &|| Some(vec![row(10, 100, "node")]), &signal).is_err(), "another program");
        assert!(signal_if_same(&seen, &|| Some(vec![]), &signal).is_err(), "ended");
        assert!(signal_if_same(&seen, &|| None, &signal).is_err(), "unreadable");
        assert_eq!(signalled.into_inner(), [10]);
    }
}
