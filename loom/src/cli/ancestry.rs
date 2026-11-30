//! Whether a Claude Code process is among the caller's ancestors: an agent that strips its environment,
//! runs a script or re-execs through python is still its child. One `ps` call, a bounded walk, and only
//! a positive match counts; any failure reads as no.

use std::collections::HashMap;
use std::process::Command;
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
    let out = Command::new("ps").args(["-A", "-o", "pid=,ppid=,comm="]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let table = parse(&String::from_utf8_lossy(&out.stdout));
    let mut pid = std::os::unix::process::parent_id();
    for _ in 0..MAX_HOPS {
        let (ppid, comm) = table.get(&pid)?;
        let base = comm.rsplit('/').next().unwrap_or(comm).trim_start_matches('-');
        if names.contains(&base) {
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
    let Ok(out) = Command::new("ps").args(["-A", "-ww", "-o", "pid=,ppid=,args="]).output() else { return Vec::new() };
    if !out.status.success() {
        return Vec::new();
    }
    let table = parse(&String::from_utf8_lossy(&out.stdout));
    let mut pid = std::os::unix::process::parent_id();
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

/// pid → (ppid, comm); comm may contain spaces.
fn parse(text: &str) -> HashMap<u32, (u32, String)> {
    let mut table = HashMap::new();
    for line in text.lines() {
        let line = line.trim_start();
        let Some((pid, rest)) = line.split_once(char::is_whitespace) else { continue };
        let rest = rest.trim_start();
        let Some((ppid, comm)) = rest.split_once(char::is_whitespace) else { continue };
        if let (Ok(pid), Ok(ppid)) = (pid.parse(), ppid.parse()) {
            table.insert(pid, (ppid, comm.trim().to_string()));
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn parses_ps_rows_with_spaces_in_comm() {
        let t = parse(
            "  659     1 /Applications/Ghostty.app/Contents/MacOS/ghostty\n 1321   965 claude\n80679  1321 /Applications/My App/x\n",
        );
        assert_eq!(t[&1321], (965, "claude".to_string()));
        assert_eq!(t[&80679].1, "/Applications/My App/x");
    }
}
