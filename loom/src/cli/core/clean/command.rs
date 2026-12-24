//! External commands with a deadline: a command still running at its deadline has its whole process group killed,
//! and the caller hears that it was cut, not that it failed.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long any cleanup command may run.
pub(in crate::cli::core) const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(50);
/// After a kill, how long the output pipe may take to close.
const DRAIN: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq)]
pub(in crate::cli::core) enum Ran {
    /// Exited 0; its trimmed stdout.
    Done(String),
    /// Could not start, or exited non-zero.
    Failed,
    /// Still running at its deadline, so its process group was killed.
    Cut(Duration),
}

impl Ran {
    pub(in crate::cli::core) fn ok(self) -> Option<String> {
        match self {
            Ran::Done(out) => Some(out),
            _ => None,
        }
    }
}

/// "gave no answer within 60 s".
pub(in crate::cli::core) fn cut_words(after: Duration) -> String {
    format!("gave no answer within {} s and was stopped", after.as_secs())
}

/// Runs `prog` in a process group of its own; past `deadline` the group is killed.
pub(in crate::cli::core) fn run_for(dir: Option<&Path>, prog: &str, args: &[&str], deadline: Duration) -> Ran {
    let mut c = Command::new(prog);
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(d) = dir {
        c.current_dir(d);
    }
    crate::sys::own_group(&mut c);
    let Ok(mut child) = c.spawn() else { return Ran::Failed };
    let (tx, output) = mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = out.read_to_string(&mut text);
            let _ = tx.send(text);
        });
    }
    let started = Instant::now();
    let left = || deadline.saturating_sub(started.elapsed());
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if !left().is_zero() => std::thread::sleep(POLL.min(left())),
            _ => return kill(&mut child, &output, deadline),
        }
    };
    // A child it left behind can keep the pipe open past the deadline.
    let Ok(text) = output.recv_timeout(left().max(POLL)) else { return kill(&mut child, &output, deadline) };
    if status.success() { Ran::Done(text.trim().to_string()) } else { Ran::Failed }
}

fn kill(child: &mut std::process::Child, output: &mpsc::Receiver<String>, deadline: Duration) -> Ran {
    crate::sys::stop_group(child.id(), crate::sys::KILL);
    let _ = child.wait();
    let _ = output.recv_timeout(DRAIN);
    Ran::Cut(deadline)
}

/// A machine-wide cache prune (`go clean`, `pnpm store prune`, `docker builder prune`). Test builds given
/// `LOOM_TEST_CLEANUP_LOG` append the command, as the program it resolves to on `PATH`, and run nothing.
pub(in crate::cli::core) fn prune(prog: &str, args: &[&str]) -> Ran {
    #[cfg(any(test, feature = "test-fault"))]
    if let Some(log) = std::env::var_os("LOOM_TEST_CLEANUP_LOG").filter(|p| !p.is_empty()) {
        return record(Path::new(&log), prog, args);
    }
    run_for(None, prog, args, DEADLINE)
}

#[cfg(any(test, feature = "test-fault"))]
fn record(log: &Path, prog: &str, args: &[&str]) -> Ran {
    use std::io::Write;
    let resolved = on_path(prog).map_or_else(|| prog.to_string(), |p| p.display().to_string());
    let line = format!("{resolved} {}\n", args.join(" "));
    let wrote =
        std::fs::OpenOptions::new().create(true).append(true).open(log).and_then(|mut f| f.write_all(line.as_bytes()));
    if wrote.is_ok() { Ran::Done(String::new()) } else { Ran::Failed }
}

/// Where `PATH` finds `prog`, if anywhere.
pub(in crate::cli::core) fn on_path(prog: &str) -> Option<std::path::PathBuf> {
    let name = crate::sys::exe_name(prog);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&name))
        .find(|p| p.is_file() && crate::sys::executable(p))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn script(name: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-clean-cmd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tool");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path
    }

    fn alive(pid: &str) -> bool {
        Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
    }

    /// A command past its deadline is cut, and so is every process it started.
    #[test]
    fn a_command_past_its_deadline_is_killed_with_its_group() {
        let pid_file = std::env::temp_dir().join(format!("loom-clean-cmd-pid-{}", std::process::id()));
        let tool = script("hang", &format!("tail -f /dev/null &\necho $! > {}\nwait", pid_file.display()));
        let started = Instant::now();
        let ran = run_for(None, &tool.display().to_string(), &[], Duration::from_millis(500));
        assert_eq!(ran, Ran::Cut(Duration::from_millis(500)));
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        let grandchild = std::fs::read_to_string(&pid_file).unwrap();
        assert!(!alive(grandchild.trim()), "the command's own child is gone too");
        let _ = std::fs::remove_file(pid_file);
    }

    /// A command that exits but leaves a child holding its output is cut at the deadline, not waited on.
    #[test]
    fn a_child_left_holding_the_output_is_cut_too() {
        let tool = script("orphan", "tail -f /dev/null &\necho done");
        let ran = run_for(None, &tool.display().to_string(), &[], Duration::from_millis(500));
        assert_eq!(ran, Ran::Cut(Duration::from_millis(500)));
    }

    /// A command that finishes in time gives its output; one that fails gives none.
    #[test]
    fn a_command_in_time_gives_its_output() {
        let ok = script("ok", "echo ' 27.0 '");
        assert_eq!(run_for(None, &ok.display().to_string(), &[], DEADLINE), Ran::Done("27.0".into()));
        let bad = script("bad", "exit 3");
        assert_eq!(run_for(None, &bad.display().to_string(), &[], DEADLINE), Ran::Failed);
        assert_eq!(run_for(None, "/nonexistent/loom-tool", &[], DEADLINE), Ran::Failed);
    }
}
