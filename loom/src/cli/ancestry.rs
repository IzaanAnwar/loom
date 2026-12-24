//! Whether a Claude Code process is among the caller's ancestors: an agent that strips its environment,
//! runs a script or re-execs through python is still its child. One `ps` call, a bounded walk, and only
//! a positive match counts; any failure reads as no.

use std::sync::OnceLock;

const MAX_HOPS: usize = 64;

static AGENT_ANCESTOR: OnceLock<bool> = OnceLock::new();

/// Reads the process tree once per process; the ancestry can't change while it lives. `App::open` calls
/// it before any transaction, so later calls (inside transactions and polling loops) only read the cell.
pub fn agent_ancestor(names: &[String]) -> bool {
    *AGENT_ANCESTOR.get_or_init(|| nearest(&names.iter().map(String::as_str).collect::<Vec<_>>()).is_some())
}

/// The name of the nearest ancestor named in `names`; None when there is none or `ps` can't run (a sandbox).
pub fn nearest(names: &[&str]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let table = crate::sys::process_table(false)?;
    let mut pid = crate::sys::parent_pid();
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

/// The exact arguments of the shell the agent runtime (`runtime`, `CLAUDE_PID`) started for this tool call: the
/// ancestor whose parent is the runtime. `None` when this process is that child itself, or when the walk never
/// reaches the runtime, as for a process left running after its call ended.
pub fn tool_shell(runtime: u32) -> Option<Vec<String>> {
    let table = crate::sys::process_table(false)?;
    let mut pid = crate::sys::parent_pid();
    if pid == runtime {
        return None;
    }
    for _ in 0..MAX_HOPS {
        let (ppid, _) = table.get(&pid)?;
        if *ppid == runtime {
            return crate::sys::process_argv(pid);
        }
        if *ppid <= 1 || *ppid == pid {
            return None;
        }
        pid = *ppid;
    }
    None
}

/// A configured name matches a process's: Linux keeps only the first 15 bytes of a program's name (`comm`), so a
/// longer name matches its cut (the suites ran on Linux for the first time).
fn same_program(name: &str, comm: &str) -> bool {
    name == comm || (cfg!(target_os = "linux") && comm.len() == 15 && name.starts_with(comm))
}
