//! Whether a Claude Code process is among the caller's ancestors: an agent that strips its environment,
//! runs a script or re-execs through python is still its child. One `ps` call, a bounded walk, and only
//! a positive match counts; any failure reads as no.

use std::collections::HashMap;
use std::sync::OnceLock;

const MAX_HOPS: usize = 64;

static AGENT_ANCESTOR: OnceLock<bool> = OnceLock::new();

/// pid to (parent pid, program), as `sys::process_table` reads it.
pub type Table = HashMap<u32, (u32, String)>;

/// Reads the process tree once per process; the ancestry can't change while it lives. `App::open` calls
/// it before any transaction, so later calls (inside transactions and polling loops) only read the cell.
/// `configured` is `[agent] ancestors`, which adds to loom's own runtimes ([`agent_programs`]).
pub fn agent_ancestor(configured: &[String]) -> bool {
    *AGENT_ANCESTOR.get_or_init(|| {
        let names = agent_programs(configured);
        nearest(&names.iter().map(String::as_str).collect::<Vec<_>>()).is_some()
    })
}

/// The programs whose process among a caller's ancestors makes it an agent: loom's own runtimes, which no config
/// removes (an agent can name its own config), and any `configured` adds. A test build takes `configured` as the
/// whole list, so suites run inside an agent can still act as the owner.
pub fn agent_programs(configured: &[String]) -> Vec<String> {
    programs(configured, cfg!(feature = "test-fault"))
}

/// loom's runtimes plus `configured`, or `configured` alone when it `replaces` them.
pub fn programs(configured: &[String], replaces: bool) -> Vec<String> {
    let mut names: Vec<String> = match replaces {
        true => Vec::new(),
        false => crate::domain::runtime::ALL.iter().map(|rt| rt.process.to_string()).collect(),
    };
    for name in configured {
        if !names.contains(name) {
            names.push(name.clone());
        }
    }
    names
}

/// The name of the nearest ancestor named in `names`; None when there is none or `ps` can't run (a sandbox).
pub fn nearest(names: &[&str]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    nearest_in(&crate::sys::process_table(false)?, crate::sys::parent_pid(), names)
}

/// The name of the nearest process named in `names` from `pid` up, in `table`.
pub fn nearest_in(table: &Table, mut pid: u32, names: &[&str]) -> Option<String> {
    for _ in 0..MAX_HOPS {
        let (ppid, comm) = table.get(&pid)?;
        let base = comm.rsplit('/').next().unwrap_or(comm).trim_start_matches('-');
        if names.iter().any(|n| same_program(n, base)) {
            return Some(base.to_string());
        }
        if *ppid <= 1 || *ppid == pid {
            return None;
        }
        pid = *ppid;
    }
    None
}

/// The command lines of this process's ancestors, nearest first, up to (not including) `stop` (Claude Code's own
/// process, `CLAUDE_PID`). Empty when `ps` fails.
pub fn ancestor_commands(stop: Option<u32>) -> Vec<String> {
    let Some(table) = crate::sys::process_table(true) else { return Vec::new() };
    let mut pid = crate::sys::parent_pid();
    let mut lines = Vec::new();
    for _ in 0..MAX_HOPS {
        if Some(pid) == stop {
            break;
        }
        let Some((ppid, args)) = table.get(&pid) else { break };
        lines.push(args.clone());
        if *ppid <= 1 || *ppid == pid {
            break;
        }
        pid = *ppid;
    }
    lines
}

/// A configured name matches a process's: Linux keeps only the first 15 bytes of a program's name (`comm`), so a
/// longer name matches its cut (the suites ran on Linux for the first time).
fn same_program(name: &str, comm: &str) -> bool {
    name == comm || (cfg!(target_os = "linux") && comm.len() == 15 && name.starts_with(comm))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A config adds agent programs but never removes loom's own, except in a test build.
    #[test]
    fn a_config_adds_agent_programs_but_never_removes_loom_s_own() {
        let none = programs(&[], false);
        assert!(none.contains(&"claude".to_string()) && none.contains(&"codex".to_string()), "{none:?}");
        let added = programs(&["my-agent".into(), "claude".into()], false);
        assert_eq!(added.iter().filter(|n| *n == "claude").count(), 1, "{added:?}");
        assert!(added.contains(&"my-agent".to_string()));
        assert!(programs(&[], true).is_empty(), "a test build replaces the list");
    }

    /// The walk reads the one table it is given, from the given process up.
    #[test]
    fn the_nearest_named_ancestor_is_read_from_the_table_given() {
        let table: Table = HashMap::from([
            (30, (20, "zsh".to_string())),
            (20, (10, "/usr/bin/claude".into())),
            (10, (1, "launchd".into())),
        ]);
        assert_eq!(nearest_in(&table, 30, &["claude", "codex"]).as_deref(), Some("claude"));
        assert_eq!(nearest_in(&table, 30, &["codex"]), None);
        assert_eq!(nearest_in(&table, 99, &["claude"]), None, "a pid the table doesn't hold");
    }
}
