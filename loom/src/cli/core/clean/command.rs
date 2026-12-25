//! External commands with a deadline: a command still running at its deadline has its whole process group killed,
//! and the caller hears that it was cut, not that it failed.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long any cleanup command may run.
pub(in crate::cli::core) const DEADLINE: Duration = Duration::from_secs(60);
/// After a kill, how long the command may take to be reaped and its output pipe to close.
const DRAIN: Duration = Duration::from_secs(2);
/// After an exit right at the deadline, how long its output may take to arrive.
const LAST_READ: Duration = Duration::from_millis(50);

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

/// Runs `prog`, by the path `on_path` finds it at, in a process group of its own; past `deadline` the group is killed.
pub(in crate::cli::core) fn run_for(dir: Option<&Path>, prog: &str, args: &[&str], deadline: Duration) -> Ran {
    let mut c = Command::new(on_path(prog).map_or_else(|| prog.into(), std::ffi::OsString::from));
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(path) = search_path() {
        c.env("PATH", path);
    }
    if let Some(d) = dir {
        c.current_dir(d);
    }
    crate::sys::own_group(&mut c);
    let Ok(mut child) = c.spawn() else { return Ran::Failed };
    let started = Instant::now();
    let group = child.id();
    let (out_tx, output) = mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = out.read_to_string(&mut text);
            let _ = out_tx.send(text);
        });
    }
    let (exit_tx, exited) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = exit_tx.send(child.wait());
    });
    let Ok(status) = exited.recv_timeout(deadline) else { return kill(group, &exited, &output, deadline) };
    // A child it left behind can keep the pipe open past the deadline.
    let left = deadline.saturating_sub(started.elapsed()).max(LAST_READ);
    let Ok(text) = output.recv_timeout(left) else { return kill(group, &exited, &output, deadline) };
    match status {
        Ok(status) if status.success() => Ran::Done(text.trim().to_string()),
        _ => Ran::Failed,
    }
}

/// Kills the group `run_for` started, then lets its waiter reap the command and its reader see the pipe close.
fn kill<T>(group: u32, exited: &mpsc::Receiver<T>, output: &mpsc::Receiver<String>, deadline: Duration) -> Ran {
    crate::sys::stop_group(group, crate::sys::KILL);
    let _ = exited.recv_timeout(DRAIN);
    let _ = output.recv_timeout(DRAIN);
    Ran::Cut(deadline)
}

/// What cleanup may do in this build. A release build cleans. A test build cleans only for a loom under the test
/// stand-in, which sets `LOOM_TEST_CLEANUP_LOG`: to a file, where the prunes are recorded instead of run, or to
/// `run`, which runs only the stand-in's fake tools. A loom a test started without it never touches the machine.
pub(in crate::cli::core) enum Cleanup {
    #[cfg(not(any(test, feature = "test-fault")))]
    Run,
    #[cfg(any(test, feature = "test-fault"))]
    Fakes,
    #[cfg(any(test, feature = "test-fault"))]
    Record(std::path::PathBuf),
    #[cfg(any(test, feature = "test-fault"))]
    Refused,
}

pub(in crate::cli::core) fn cleanup() -> Cleanup {
    #[cfg(any(test, feature = "test-fault"))]
    {
        match std::env::var_os("LOOM_TEST_CLEANUP_LOG").filter(|v| !v.is_empty()) {
            None => Cleanup::Refused,
            Some(v) if v == "run" => Cleanup::Fakes,
            Some(log) => Cleanup::Record(log.into()),
        }
    }
    #[cfg(not(any(test, feature = "test-fault")))]
    Cleanup::Run
}

/// Why this build may not clean at all, if it may not.
pub(in crate::cli::core) fn refused() -> Option<String> {
    match cleanup() {
        #[cfg(any(test, feature = "test-fault"))]
        Cleanup::Refused => Some("a test build cleans only under the test stand-in (LOOM_TEST_CLEANUP_LOG)".into()),
        _ => None,
    }
}

/// A machine-wide cache prune (`go clean`, `pnpm store prune`, `docker builder prune`), as `cleanup` allows.
pub(in crate::cli::core) fn prune(prog: &str, args: &[&str]) -> Ran {
    match cleanup() {
        #[cfg(not(any(test, feature = "test-fault")))]
        Cleanup::Run => run_for(None, prog, args, DEADLINE),
        #[cfg(any(test, feature = "test-fault"))]
        Cleanup::Fakes => match stand_in_fake(prog) {
            Some(fake) => run_for(None, &fake.to_string_lossy(), args, DEADLINE),
            None => Ran::Failed,
        },
        #[cfg(any(test, feature = "test-fault"))]
        Cleanup::Record(log) => record(&log, prog, args),
        #[cfg(any(test, feature = "test-fault"))]
        Cleanup::Refused => Ran::Failed,
    }
}

/// Marks the folder of the test stand-in's fake tools; `run` mode runs only a tool that is a file in it.
#[cfg(any(test, feature = "test-fault"))]
const STAND_IN_MARK: &str = ".loom-test-stand-in";

/// `prog` as `PATH` finds it, only when that is the stand-in's fake: a file, not a link, in a marked folder.
#[cfg(any(test, feature = "test-fault"))]
fn stand_in_fake(prog: &str) -> Option<std::path::PathBuf> {
    let found = on_path(prog)?;
    let file = std::fs::symlink_metadata(&found).ok()?.is_file();
    (file && found.parent()?.join(STAND_IN_MARK).is_file()).then_some(found)
}

/// Appends the command, as the program it resolves to on `PATH`, to `log`; runs nothing.
#[cfg(any(test, feature = "test-fault"))]
fn record(log: &Path, prog: &str, args: &[&str]) -> Ran {
    use std::io::Write;
    let resolved = on_path(prog).map_or_else(|| prog.to_string(), |p| p.display().to_string());
    let line = format!("{resolved} {}\n", args.join(" "));
    let wrote =
        std::fs::OpenOptions::new().create(true).append(true).open(log).and_then(|mut f| f.write_all(line.as_bytes()));
    if wrote.is_ok() { Ran::Done(String::new()) } else { Ran::Failed }
}

/// Folders the cleanup tools are installed in that an app opened from the Finder has no `PATH` for: those only an
/// admin can write first, then Homebrew's, then the user's own.
const TOOL_DIRS: &[&str] = &[
    "/usr/local/go/bin",
    "/Applications/Docker.app/Contents/Resources/bin",
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "~/.docker/bin",
    "~/.orbstack/bin",
    "~/Library/pnpm",
];

/// `path`, then each folder of `extra` it lacks, `~/` taken from `home`.
fn with_dirs(path: &std::ffi::OsStr, extra: &[&str], home: &Path) -> Option<std::ffi::OsString> {
    let mut dirs: Vec<std::path::PathBuf> = std::env::split_paths(path).collect();
    for dir in extra {
        let dir = dir.strip_prefix("~/").map_or_else(|| std::path::PathBuf::from(dir), |rest| home.join(rest));
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).ok()
}

/// `PATH` and then the usual tool folders, for finding a tool and for what it runs (pnpm runs node). A test build
/// keeps its `PATH` as it is, so only the stand-in's fakes are ever found.
pub(in crate::cli::core) fn search_path() -> Option<std::ffi::OsString> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = if cfg!(any(test, feature = "test-fault")) {
        path
    } else {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        with_dirs(&path, TOOL_DIRS, &home)?
    };
    (!path.is_empty()).then_some(path)
}

/// Where `search_path` finds `prog`, if anywhere.
pub(in crate::cli::core) fn on_path(prog: &str) -> Option<std::path::PathBuf> {
    let name = crate::sys::exe_name(prog);
    std::env::split_paths(&search_path()?).map(|dir| dir.join(&name)).find(|p| p.is_file() && crate::sys::executable(p))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// The tool folders come after `PATH`, admin-only ones first, each once, and never a user's general bin folder.
    #[test]
    fn tool_folders_follow_path() {
        let home = Path::new("/Users/sam");
        let path = with_dirs(std::ffi::OsStr::new("/usr/bin:/opt/homebrew/bin"), TOOL_DIRS, home).unwrap();
        let dirs: Vec<String> = std::env::split_paths(&path).map(|d| d.display().to_string()).collect();
        assert_eq!(dirs[..3], ["/usr/bin", "/opt/homebrew/bin", "/usr/local/go/bin"]);
        assert_eq!(dirs.iter().filter(|d| *d == "/opt/homebrew/bin").count(), 1);
        assert!(dirs.contains(&"/Users/sam/Library/pnpm".to_string()));
        assert!(!dirs.iter().any(|d| d.ends_with(".local/bin")));
    }

    fn script(name: &str, body: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-clean-cmd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tool");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        path
    }

    /// Runs a `script` through sh: the file is never executed itself, so a writable handle another test thread's
    /// fork still holds can't make the exec fail (ETXTBSY).
    fn run_script(tool: &Path, deadline: Duration) -> Ran {
        run_for(None, "/bin/sh", &[&tool.display().to_string()], deadline)
    }

    /// Whether `pid` still runs a moment after a kill. A killed process stays a zombie until its new parent reaps it,
    /// and `kill -0` still finds one: a zombie counts as gone where /proc shows it, and is waited out up to 2 s.
    fn alive(pid: &str) -> bool {
        let running = || {
            let zombie = std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .is_ok_and(|stat| stat.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')));
            !zombie && Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
        };
        let until = Instant::now() + Duration::from_secs(2);
        while running() {
            if Instant::now() >= until {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// A command past its deadline is cut, and so is every process it started.
    #[test]
    fn a_command_past_its_deadline_is_killed_with_its_group() {
        let pid_file = std::env::temp_dir().join(format!("loom-clean-cmd-pid-{}", std::process::id()));
        let tool = script("hang", &format!("tail -f /dev/null &\necho $! > {}\nwait", pid_file.display()));
        let started = Instant::now();
        let ran = run_script(&tool, Duration::from_millis(500));
        assert_eq!(ran, Ran::Cut(Duration::from_millis(500)));
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        let grandchild = std::fs::read_to_string(&pid_file).unwrap();
        assert!(!alive(grandchild.trim()), "the command's own child is gone too");
        let _ = std::fs::remove_file(pid_file);
    }

    /// A command that exits but leaves a child holding its output is cut at the deadline, and the child is killed.
    #[test]
    fn a_child_left_holding_the_output_is_cut_too() {
        let pid_file = std::env::temp_dir().join(format!("loom-clean-cmd-orphan-pid-{}", std::process::id()));
        let tool = script("orphan", &format!("tail -f /dev/null &\necho $! > {}\necho done", pid_file.display()));
        let ran = run_script(&tool, Duration::from_millis(500));
        assert_eq!(ran, Ran::Cut(Duration::from_millis(500)));
        let orphan = std::fs::read_to_string(&pid_file).unwrap();
        let _ = std::fs::remove_file(pid_file);
        let left = alive(orphan.trim());
        if left {
            let _ = Command::new("kill").args(["-9", orphan.trim()]).status();
        }
        assert!(!left, "the child holding the output is gone");
    }

    /// A command that finishes in time gives its output; one that fails gives none.
    #[test]
    fn a_command_in_time_gives_its_output() {
        let ok = script("ok", "echo ' 27.0 '");
        assert_eq!(run_script(&ok, DEADLINE), Ran::Done("27.0".into()));
        let bad = script("bad", "exit 3");
        assert_eq!(run_script(&bad, DEADLINE), Ran::Failed);
        assert_eq!(run_for(None, "/nonexistent/loom-tool", &[], DEADLINE), Ran::Failed);
    }

    /// A test build's prune outside the test stand-in runs nothing.
    #[test]
    fn a_prune_off_the_stand_in_runs_nothing() {
        let marker = std::env::temp_dir().join(format!("loom-clean-cmd-pruned-{}", std::process::id()));
        let tool = script("prune", &format!("touch {}", marker.display()));
        assert_eq!(prune(&tool.display().to_string(), &[]), Ran::Failed);
        assert!(!marker.exists(), "the prune ran");
    }
}
