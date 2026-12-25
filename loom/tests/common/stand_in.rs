//! A stand-in machine for a loom under test, so no test ever prunes the real machine's caches: a HOME of its own,
//! fake cleanup tools ahead of the real ones on PATH, and, in test-fault builds, loom's record of the prunes it would
//! run instead of running them, judged against a process table the test writes.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The machine-wide cleanup tools loom can run.
pub const CLEANUP_TOOLS: &[&str] = &["go", "pnpm", "docker"];

/// `<dir>/stand-in`: `home`, `bin` (the fakes), `tools.log` (every fake's call), `cleanup.log` (loom's prunes) and
/// `processes` (the process table loom sees; empty is a quiet machine).
pub fn root(dir: &Path) -> PathBuf {
    let root = dir.join("stand-in");
    if !root.join("bin").is_dir() {
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        // loom's `run` mode runs only tools in a folder with this mark.
        std::fs::write(root.join("bin/.loom-test-stand-in"), "").unwrap();
        std::fs::write(root.join("processes"), "").unwrap();
        #[cfg(unix)]
        for tool in CLEANUP_TOOLS {
            fake(&root, tool, "");
        }
    }
    root
}

/// Writes the fake `tool`: it logs its arguments and HOME, runs `extra` (shell), and answers the probes loom makes:
/// the go build cache is `$HOME/go-build` and the pnpm store `$HOME/pnpm-store`.
#[cfg(unix)]
pub fn fake(root: &Path, tool: &str, extra: &str) {
    let log = root.join("tools.log");
    let script = format!(
        "#!/bin/sh\necho \"{tool} $* HOME=$HOME\" >> '{}'\n{extra}\ncase \"$1\" in\n  env) echo \"$HOME/go-build\" ;;\n  \
         --version) echo 9.0.0 ;;\n  info) echo 27.0 ;;\n  store) [ \"$2\" = path ] && echo \"$HOME/pnpm-store\" ;;\n\
         esac\nexit 0\n",
        log.display()
    );
    let path = root.join("bin").join(tool);
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

/// The stand-in's fakes first, then the test process's own PATH.
pub fn path(dir: &Path) -> String {
    path_with(dir, &std::env::var_os("PATH").unwrap_or_default())
}

/// The stand-in's fakes first, then `rest` (a PATH value).
pub fn path_with(dir: &Path, rest: impl AsRef<std::ffi::OsStr>) -> String {
    let bin = root(dir).join("bin");
    let all = std::iter::once(bin).chain(std::env::split_paths(rest.as_ref()));
    std::env::join_paths(all).unwrap().into_string().unwrap()
}

/// The stand-in's variables: HOME, PATH and loom's test hooks.
pub fn envs(dir: &Path) -> Vec<(&'static str, std::ffi::OsString)> {
    let root = root(dir);
    vec![
        ("HOME", root.join("home").into()),
        ("PATH", path(dir).into()),
        ("LOOM_TEST_CLEANUP_LOG", root.join("cleanup.log").into()),
        ("LOOM_TEST_PROCESSES", root.join("processes").into()),
    ]
}

/// Points `cmd` at the stand-in under `dir`; HOME or PATH the caller set already (a stand-in of its own, built on
/// `path`) is kept.
pub fn apply<'a>(cmd: &'a mut Command, dir: &Path) -> &'a mut Command {
    let set: Vec<String> = cmd.get_envs().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
    for (key, value) in envs(dir) {
        if !set.iter().any(|k| k == key) {
            cmd.env(key, value);
        }
    }
    // A test run from a background job isn't that job.
    cmd.env_remove("CLAUDE_JOB_DIR")
}

/// The prunes loom recorded, one `<program> <args>` a line.
pub fn cleanup_log(dir: &Path) -> String {
    std::fs::read_to_string(root(dir).join("cleanup.log")).unwrap_or_default()
}

/// Every call a fake cleanup tool got.
pub fn tools_log(dir: &Path) -> String {
    std::fs::read_to_string(root(dir).join("tools.log")).unwrap_or_default()
}

/// The process table loom sees from now on (`pid ppid command` rows).
pub fn set_processes(dir: &Path, rows: &str) {
    std::fs::write(root(dir).join("processes"), rows).unwrap();
}
