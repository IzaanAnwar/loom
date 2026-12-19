//! The machine side of heavy runs and builders (CER-919): what kind of build a heavy command is, what the running
//! ones still need, and how many more builders the machine has room for. Measured here, kept by `ops::heavy`, judged
//! by `domain::admission`.

use std::path::{Path, PathBuf};

use crate::cli::app::App;
use crate::domain::admission::{self, Running};
use crate::domain::build_cost::BuildCost;
use crate::domain::model::Source;
use crate::domain::ops::heavy;
use crate::error::Result;

/// Where a heavy command builds: its worktree and the Cargo target folder it writes, when loom knows them.
#[derive(Clone, Debug, Default)]
pub struct Build {
    pub worktree: Option<String>,
    pub target: Option<PathBuf>,
}

impl Build {
    /// The target folder: `CARGO_TARGET_DIR` as given to loom, else the one loom sets for the worktree.
    pub fn new(worktree: Option<String>, loom_target: Option<PathBuf>) -> Build {
        let env = std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
        let target = env.or(loom_target).map(|t| std::fs::canonicalize(&t).unwrap_or(t));
        Build { worktree, target }
    }

    /// Whether this worktree built into the target before: a warm build reuses its units, a cold one makes them all.
    fn warm(&self) -> bool {
        match (&self.worktree, &self.target) {
            (Some(w), Some(t)) => super::clean::units::built_before(t, w),
            _ => false,
        }
    }
}

/// A run's kind: its repo, the `[domain.heavy] commands` pattern it matched, and cold or warm. Runs of one kind cost
/// alike; "loom cargo test warm" and "loom cargo test cold" differ by gigabytes.
pub fn kind_of(cfg: &crate::config::Config, command: &[String], build: &Build) -> String {
    let repo = repo_name().unwrap_or_else(|| "no repo".into());
    let what = pattern(cfg, command);
    let temperature = if build.warm() { "warm" } else { "cold" };
    format!("{repo} {what} {temperature}")
}

/// The main clone's folder name: every worktree of a repo shares it.
fn repo_name() -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let common = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let repo = if common.file_name().is_some_and(|n| n == ".git") { common.parent()?.to_path_buf() } else { common };
    Some(repo.file_name()?.to_string_lossy().into_owned())
}

/// The heavy pattern the command matches (its words before any `!x`), or else its program's name.
fn pattern(cfg: &crate::config::Config, command: &[String]) -> String {
    let patterns = cfg.domain.get("heavy").map(|d| d.commands.clone()).unwrap_or_default();
    let simples = crate::cli::hook::shell_simples(command);
    let matched = patterns.iter().find(|p| {
        crate::cli::hook::shell_matches(command, p) || simples.iter().any(|c| crate::cli::hook::shell_matches(c, p))
    });
    match matched {
        Some(p) => p.split_whitespace().filter(|w| !w.starts_with('!')).collect::<Vec<_>>().join(" "),
        None => command
            .first()
            .map(|c| Path::new(c).file_name().map_or(c.clone(), |n| n.to_string_lossy().into_owned()))
            .unwrap_or_default(),
    }
}

const TARGET_LOCK: &str = ".loom-heavy.lock";
const TARGET_GATE: &str = ".loom-heavy.gate";

/// Runs of one worktree at a time in a Cargo target folder (19 Dec: in a `CARGO_TARGET_DIR` shared by worktrees, one
/// worktree's build replaced `target/debug/loom` while another's tests ran it). Cargo locks the folder only while it
/// builds, not while the tests it built run. Runs of the same worktree build the same sources, so they share the hold;
/// a heavy run nested in another one (a script calling `loom lock run heavy`) is one of them. Held while the file
/// lives; the OS lets go when loom exits.
#[derive(Debug)]
pub struct TargetHold {
    _file: std::fs::File,
}

/// Takes a share of `target`'s hold for `worktree`, or says which worktree holds it. The lock file names the worktree
/// whose runs hold it; a short-lived gate file makes "nobody holds it, so it is ours now" one step.
pub fn hold_target(target: &Path, worktree: &str) -> std::result::Result<Option<TargetHold>, String> {
    use std::io::{Read, Seek, Write};
    let open = |name: &str| {
        std::fs::create_dir_all(target).and_then(|_| {
            std::fs::File::options().read(true).write(true).create(true).truncate(false).open(target.join(name))
        })
    };
    let (gate, mut file) = match (open(TARGET_GATE), open(TARGET_LOCK)) {
        (Ok(g), Ok(f)) => (g, f),
        // A target loom cannot write to is no folder it can guard; the build will say why it fails.
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("loom: cannot lock {} for this run: {e}", target.display());
            return Ok(None);
        }
    };
    let unguarded = |e: std::io::Error| {
        eprintln!("loom: cannot lock {} for this run: {e}", target.display());
        Ok(None)
    };
    if let Err(e) = gate.lock() {
        return unguarded(e);
    }
    let taken = match file.try_lock() {
        // Nobody holds it: name this worktree, then hold a share as the other runs of this worktree will.
        Ok(()) => {
            let named = file.set_len(0).and_then(|_| file.rewind()).and_then(|_| file.write_all(worktree.as_bytes()));
            file.unlock().and(named).and_then(|_| file.lock_shared())
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let mut holder = String::new();
            let _ = file.rewind().and_then(|_| file.read_to_string(&mut holder));
            if holder != worktree {
                drop(gate);
                return Err(format!(
                    "the Cargo target {} is in use by a heavy run of {holder}; worktrees sharing a target folder take \
                     turns, so one worktree's build never replaces the binary another one's run is testing",
                    target.display()
                ));
            }
            file.lock_shared()
        }
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    };
    drop(gate);
    match taken {
        Ok(()) => Ok(Some(TargetHold { _file: file })),
        Err(e) => unguarded(e),
    }
}

/// The volume admission measures: where the clones live.
pub fn disk(app: &App) -> PathBuf {
    crate::server::machine::work_dir(&app.cfg)
}

/// The heavy commands going now, each with what it has taken so far: free disk since it started, and its process
/// tree's memory now.
pub fn running_now(app: &mut App, except_pid: Option<i64>) -> Result<Vec<Running>> {
    let records = app.read(|r, ctx| heavy::running(r, ctx.now))?;
    let free = crate::host::usage::disk_free(&disk(app));
    Ok(records
        .into_iter()
        .filter(|run| Some(run.pid) != except_pid)
        .map(|run| Running {
            disk_used: free.map_or(0, |f| run.disk_free_start.saturating_sub(f)),
            memory_used: crate::host::usage::group_rss(run.child_pid as u32).unwrap_or(0),
            cost: run.cost,
        })
        .collect())
}

/// Measures the room for more builders and records it, for every session's next start. None until a build was measured.
pub fn measure_room(app: &mut App) -> Result<Option<heavy::Room>> {
    let facts = crate::host::facts(&disk(app));
    let running = running_now(app, None)?;
    let (waiters, per_builder, live) = app.read(|r, ctx| {
        Ok((
            heavy::machine_waiters(r, ctx.now)?.len(),
            heavy::per_builder(r)?,
            crate::domain::ops::capacity::all_live_builders(r)?,
        ))
    })?;
    let room = admission::builder_room(&facts, &app.cfg.guard, &running, waiters, &per_builder).map(|b| heavy::Room {
        at: app.clock.now(),
        live,
        extra: b.extra,
        why: b.why,
    });
    app.write(Source::Cli, |tx, _| heavy::set_room(tx, room.as_ref()))?;
    Ok(room)
}

/// The verdict for a heavy run of `cost` now.
pub fn verdict(app: &mut App, cost: &BuildCost, pid: i64) -> Result<(crate::domain::health::Facts, crate::domain::health::Verdict)> {
    let facts = crate::host::facts(&disk(app));
    let running = running_now(app, Some(pid))?;
    let v = admission::admit(&facts, &app.cfg.guard, &running, cost);
    Ok((facts, v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_names_the_heavy_pattern_it_matched() {
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let cmd = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(pattern(&cfg, &cmd("cargo test --lib -- capacity")), "cargo test");
        assert_eq!(pattern(&cfg, &cmd("mvn -B verify")), "mvn verify");
        let wrapped = vec!["sh".to_string(), "-c".to_string(), "cd loom && cargo test 2>&1 | tail".to_string()];
        assert_eq!(pattern(&cfg, &wrapped), "cargo test");
        assert_eq!(pattern(&cfg, &cmd("./scripts/build.sh --fast")), "build.sh");
    }
}
