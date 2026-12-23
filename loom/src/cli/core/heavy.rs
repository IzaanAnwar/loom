//! The machine side of heavy runs and builders (CER-919): what kind of build a heavy command is, what the running
//! ones still need, and how many more builders the machine has room for. Measured here, kept by `ops::heavy`, judged
//! by `domain::admission`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::cli::app::App;
use crate::domain::admission::{self, Running};
use crate::domain::build_cost::BuildCost;
use crate::domain::health::Verdict;
use crate::domain::model::Source;
use crate::domain::ops::heavy;
use crate::error::Result;

/// Where a heavy command builds: the command, the folder it runs in, its worktree, the Cargo target folder loom set or
/// was given, and what the command itself does with Cargo's folder.
#[derive(Clone, Debug, Default)]
pub struct Build {
    pub argv: Vec<String>,
    pub dir: PathBuf,
    pub worktree: Option<String>,
    /// `CARGO_TARGET_DIR` as loom hands it to the command: the folder it was given (`CARGO_TARGET_DIR=X loom lock run
    /// heavy -- …`) or the one it set (`<scheduler.target_root>/<worktree>`).
    pub target: Option<PathBuf>,
    /// The repo's name when the caller knows it better than the folder's git does (`pr prove` runs in an export).
    pub repo: Option<String>,
    pub folder: Folder,
}

/// What a heavy command does with Cargo's target folder, read from the command alone (review r3, D1). loom is exact
/// only where it knows by construction, and conservative everywhere else.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Folder {
    /// The folder the command names itself (a `CARGO_TARGET_DIR` assignment or export, `--target-dir`), when it is not
    /// the one loom hands it; `Some(None)` when it names one loom can't resolve (`$TARGET`).
    pub named: Option<Option<PathBuf>>,
    /// It may not write the folder loom hands it: it names another, or takes `CARGO_TARGET_DIR` away (`env -u`,
    /// `env -i`, `unset`).
    pub overrides: bool,
    /// Every program is Cargo, `cargo-nextest` or shell plumbing, and one is Cargo.
    pub only_cargo: bool,
    /// Every program, plumbing aside, can't reach a Cargo folder (`go`, `gotestsum`, `tsc`), and there is one.
    pub never_cargo: bool,
}

/// Programs that build with Cargo into its target folder.
const CARGO: &[&str] = &["cargo", "cargo-nextest"];
/// Programs that can't build into or run from a Cargo target folder (review r3, D2: a test runner such as playwright
/// runs the folder's binaries, docker can mount it, and a package runner, `make`, `python`, `swift` or `xcodebuild` may
/// run Cargo through a project script; they all take turns).
const NOT_CARGO: &[&str] = &["go", "gotestsum", "tsc"];
/// Shell plumbing around a command: neither Cargo nor a reason to think it isn't. A shell counts only when loom read
/// its script (`sh -c '…'`); `bash script.sh` runs a script loom can't see.
const PLUMBING: &[&str] = &[
    "", "cd", "echo", "printf", "true", "false", "test", "[", "tail", "head", "tee", "grep", "cat", "wc", "sort", "uniq",
    "sed", "awk", "exit", "export", "set", "unset", "declare", "typeset", "readonly", "local",
];
const SHELLS: &[&str] = &["sh", "bash", "zsh", "dash", "eval"];

fn plumbing(r: &crate::cli::hook::Ran) -> bool {
    PLUMBING.contains(&r.program.as_str()) || (SHELLS.contains(&r.program.as_str()) && r.script_read)
}

/// `~/x`, `$HOME/x` and `${HOME}/x` made absolute, a relative path joined to `dir`; None for any other `$`.
fn resolve(value: &str, dir: &Path) -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let rest = |p: &str| p.trim_start_matches('/').to_string();
    let path = if let Some(r) = value.strip_prefix("~/") {
        home()?.join(r)
    } else if let Some(r) = value.strip_prefix("${HOME}").or_else(|| value.strip_prefix("$HOME")) {
        home()?.join(rest(r))
    } else if value.contains('$') || value.contains('`') || value.is_empty() {
        return None;
    } else {
        dir.join(value)
    };
    Some(std::fs::canonicalize(&path).unwrap_or(path))
}

/// Reads what `argv`, run in `dir`, does with Cargo's target folder; `target` is the folder loom hands it.
pub fn read_folder(argv: &[String], dir: &Path, target: Option<&Path>) -> Folder {
    let ran = crate::cli::hook::ran(argv);
    let mut f = Folder::default();
    let mut names: Vec<&str> = Vec::new();
    for r in &ran {
        for (var, value) in &r.assigned {
            match (var.as_str(), value) {
                ("CARGO_TARGET_DIR", Some(v)) => names.push(v),
                // `CARGO_BUILD_TARGET_DIR` (the `build.target-dir` setting) yields to `CARGO_TARGET_DIR`, which loom sets.
                ("CARGO_TARGET_DIR", None) => f.overrides = true,
                _ => {}
            }
        }
        if r.clears_env || r.unset.iter().any(|u| u == "CARGO_TARGET_DIR") {
            f.overrides = true;
        }
        if CARGO.contains(&r.program.as_str()) {
            let mut args = r.args.iter();
            while let Some(a) = args.next() {
                if a == "--" {
                    break;
                }
                if a == "--target-dir" {
                    match args.next() {
                        Some(v) => names.push(v),
                        None => f.overrides = true,
                    }
                } else if let Some(v) = a.strip_prefix("--target-dir=") {
                    names.push(v);
                }
            }
        }
    }
    for value in names {
        let path = resolve(value, dir);
        if target.is_none() || path.as_deref() != target {
            f.overrides = true;
            if f.named.is_none() {
                f.named = Some(path);
            }
        }
    }
    let is = |list: &[&str], r: &crate::cli::hook::Ran| list.contains(&r.program.as_str());
    let cargo = ran.iter().any(|r| is(CARGO, r));
    f.only_cargo = cargo && ran.iter().all(|r| plumbing(r) || is(CARGO, r));
    let none = ran.iter().any(|r| is(NOT_CARGO, r));
    f.never_cargo = none && ran.iter().all(|r| plumbing(r) || is(NOT_CARGO, r));
    f
}

impl Build {
    /// `target` is the folder loom hands the command as `CARGO_TARGET_DIR`, else none.
    pub fn new(argv: Vec<String>, dir: PathBuf, worktree: Option<String>, target: Option<PathBuf>, repo: Option<String>) -> Build {
        let target = target.map(|t| std::fs::canonicalize(&t).unwrap_or(t));
        let folder = read_folder(&argv, &dir, target.as_deref());
        Build { argv, dir, worktree, target, repo, folder }
    }

    /// The folder the command writes, so its turn is taken there (review r3, D1): the one it names, else the one loom
    /// hands it. None when it can't reach a Cargo folder, takes `CARGO_TARGET_DIR` away, or names one loom can't
    /// resolve. A script that exports its own folder writes one loom can't see: a shared folder is given to loom
    /// (`CARGO_TARGET_DIR=X loom lock run heavy -- …`), never set inside the command.
    pub fn turn_folder(&self) -> Option<PathBuf> {
        if self.folder.never_cargo {
            return None;
        }
        match &self.folder.named {
            Some(named) => named.clone(),
            None if self.folder.overrides => None,
            None => self.target.clone(),
        }
    }

    /// The folder this run is measured and charged by, when loom knows by construction that it is the run's: loom
    /// handed it, every program is Cargo or plumbing, and nothing in the command points Cargo elsewhere. Any other run
    /// is measured by free disk's fall, less exact, and keeps its whole peak reserved until it ends.
    pub fn exact_folder(&self) -> Option<&Path> {
        (self.folder.only_cargo && !self.folder.overrides).then_some(self.target.as_deref()).flatten()
    }

    /// Whether the command takes turns in a target folder with other worktrees' runs.
    pub fn takes_turns(&self) -> bool {
        self.turn_folder().is_some()
    }

    /// Whether this worktree built into its folder before: a warm build reuses its units, a cold one makes them all.
    fn warm(&self) -> bool {
        match (&self.worktree, self.turn_folder()) {
            (Some(w), Some(t)) => super::clean::units::built_before(&t, w),
            _ => false,
        }
    }

    /// A share of the folder's hold, tried once (`hold_target`); Ok(None) when the command takes no turns.
    pub fn take_target(&self) -> std::result::Result<Option<TargetHold>, String> {
        match self.turn_folder() {
            Some(t) => hold_target(&t, self.worktree.as_deref().unwrap_or("no worktree")),
            None => Ok(None),
        }
    }

    /// After the run, the units it built for this worktree go into the ledger of the folder it held, so reclaim knows
    /// whose they are. The crates are every Cargo workspace's in the worktree (C1 of review r1). Only a run that held
    /// its folder (`held`) notes units (C18 of review r2): one that took no turns may have gone beside another
    /// worktree's build, and would note that build's units as its own.
    pub fn note_units(&self, since: std::time::SystemTime, held: Option<&Path>) {
        let (Some(worktree), Some(target)) = (&self.worktree, held) else { return };
        let crates = super::clean::units::workspace_crates(Path::new(worktree), &self.dir);
        if let Err(e) = super::clean::units::note_built(target, worktree, &crates, since) {
            crate::errln!("loom: could not note the built units in {}: {e}", target.display());
        }
    }

    /// Said before the run when the command points Cargo at a folder of its own: loom can take turns there only when
    /// it sees it, and charges the run exactly only for a folder it hands over.
    pub fn folder_note(&self) -> Option<String> {
        if !self.folder.overrides || self.folder.never_cargo {
            return None;
        }
        let what = match &self.folder.named {
            Some(Some(p)) => format!("this command sets its own Cargo folder ({})", p.display()),
            Some(None) => "this command sets a Cargo folder loom can't resolve".to_string(),
            None => "this command changes Cargo's folder".to_string(),
        };
        Some(format!(
            "loom: {what}; it is measured by free disk (less exact) and keeps its whole peak reserved. Give the folder to \
             loom instead: `CARGO_TARGET_DIR=<folder> loom lock run heavy -- <command>`"
        ))
    }
}

/// A run's kind: its repo, the `[domain.heavy] commands` pattern it matched, and cold or warm. Runs of one kind cost
/// alike; "loom cargo test warm" and "loom cargo test cold" differ by gigabytes.
pub fn kind_of(cfg: &crate::config::Config, build: &Build) -> String {
    let repo = build.repo.clone().or_else(|| repo_name(&build.dir)).unwrap_or_else(|| "no repo".into());
    let what = pattern(cfg, &build.argv);
    let temperature = if build.warm() { "warm" } else { "cold" };
    format!("{repo} {what} {temperature}")
}

/// The main clone's folder name: every worktree of a repo shares it.
fn repo_name(dir: &Path) -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(dir)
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
        None => program_name(command),
    }
}

/// The first program a command runs that isn't a wrapper or plumbing (review r3, D8: `env X=1 ./a.sh` and `env Y=2
/// ./b.sh` are not one kind named "env"); a shell running a script file is named by the script.
fn program_name(command: &[String]) -> String {
    let ran = crate::cli::hook::ran(command);
    let script = |r: &crate::cli::hook::Ran| {
        let file = r.args.iter().find(|a| !a.starts_with('-'))?;
        Some(Path::new(file).file_name()?.to_string_lossy().into_owned())
    };
    let named = ran.iter().find(|r| !plumbing(r)).map(|r| match SHELLS.contains(&r.program.as_str()) {
        true => script(r).unwrap_or_else(|| r.program.clone()),
        false => r.program.clone(),
    });
    named.or_else(|| ran.iter().map(|r| r.program.clone()).find(|p| !p.is_empty())).unwrap_or_default()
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
            crate::errln!("loom: cannot lock {} for this run: {e}", target.display());
            return Ok(None);
        }
    };
    let unguarded = |e: std::io::Error| {
        crate::errln!("loom: cannot lock {} for this run: {e}", target.display());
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

/// Whether a heavy run holds `target` now (its `.loom-heavy.lock`). Asked under the gate, as `hold_target` does, so
/// the probe never makes a run that is taking its share see the folder as another worktree's.
pub fn target_in_use(target: &Path) -> bool {
    let open = |name: &str| std::fs::File::options().read(true).write(true).open(target.join(name));
    let (Ok(gate), Ok(file)) = (open(TARGET_GATE), open(TARGET_LOCK)) else { return false };
    if gate.lock().is_err() {
        return true;
    }
    let held = match file.try_lock() {
        Ok(()) => {
            let _ = file.unlock();
            false
        }
        Err(_) => true,
    };
    drop(gate);
    held
}

/// The volume admission measures: where the clones live.
pub fn disk(app: &App) -> PathBuf {
    crate::server::machine::work_dir(&app.cfg)
}

/// A verdict that holds a run because another worktree's run uses its target folder: shown and recorded like a wait
/// on the machine, but it holds back no builder.
pub fn target_busy(why: String) -> Verdict {
    let check = crate::domain::health::Check { name: "target".into(), value: None, limit: 0.0, ok: false, text: why.clone() };
    Verdict { ok: false, checks: vec![check], why }
}

/// Whether a run's loom or its command is alive: one on another host is taken as alive, its lease decides.
fn alive(run: &heavy::RunningRun, here: &str) -> bool {
    run.host != here
        || super::lock::pid_alive(run.pid)
        || (run.child_pid > 0 && super::lock::group_alive(run.child_pid))
}

/// The admitted runs on this host whose loom and command are both gone (C21 of review r2), read before any write
/// transaction (it runs `kill -0`): their reservations stop counting at once.
fn dead_runs(app: &mut App) -> Result<BTreeSet<(i64, String)>> {
    let here = super::lock::hostname();
    let records = app.read(|r, ctx| heavy::running(r, ctx.now, &|_| true))?;
    Ok(records.into_iter().filter(|r| !alive(r, &here)).map(|r| (r.pid, r.host)).collect())
}

/// The heavy runs admitted and not ended, earliest first, each with its process tree's memory from `rss` (one `ps`).
fn running_of(records: Vec<heavy::RunningRun>, except_pid: Option<i64>, rss: &BTreeMap<u32, u64>) -> Vec<Running> {
    records
        .into_iter()
        .filter(|run| Some(run.pid) != except_pid)
        .map(|run| Running {
            memory_used: if run.child_pid > 0 { rss.get(&(run.child_pid as u32)).copied().unwrap_or(0) } else { 0 },
            disk_free_start: run.disk_free_start,
            target: run.target,
            target_start: run.target_start,
            target_size: run.target_size,
            cost: run.cost,
        })
        .collect()
}

pub fn running_now(app: &mut App, except_pid: Option<i64>) -> Result<Vec<Running>> {
    let dead = dead_runs(app)?;
    let records = app.read(|r, ctx| heavy::running(r, ctx.now, &|run| !dead.contains(&(run.pid, run.host.clone()))))?;
    let rss = crate::host::usage::rss_by_group().unwrap_or_default();
    Ok(running_of(records, except_pid, &rss))
}

/// Measures the room for more builders and records it, for every session's next start. None until a build was measured.
pub fn measure_room(app: &mut App) -> Result<Option<heavy::Room>> {
    let facts = crate::host::facts(&disk(app));
    let running = running_now(app, None)?;
    let (waiters, per_builder, live) = app.read(|r, ctx| {
        Ok((
            heavy::waiting_on_room(r, ctx.now)?,
            heavy::per_builder(r, ctx.now)?,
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

/// The verdict for a heavy run of `cost` now; a first look while it waits, the decision is `admit_and_reserve`'s.
pub fn verdict(app: &mut App, cost: &BuildCost, pid: i64) -> Result<(crate::domain::health::Facts, Verdict)> {
    let facts = crate::host::facts(&disk(app));
    let running = running_now(app, Some(pid))?;
    let v = admission::admit(&facts, &app.cfg.guard, &running, cost);
    Ok((facts, v))
}

/// What holds the disk, and what loom could free, for a run the disk holds back (C16 of review r2): the admitted runs'
/// remaining reservations, and the last reclaim scan.
pub fn disk_context(app: &mut App, pid: i64) -> Result<String> {
    let running = running_now(app, Some(pid))?;
    let scan = app.read(|r, _| heavy::reclaim_scan(r))?;
    let gb = crate::domain::build_cost::gb;
    let mut parts = Vec::new();
    if !running.is_empty() {
        let kinds: Vec<String> = running.iter().map(|r| format!("{} ({} peak)", r.cost.kind, gb(r.cost.disk_peak))).collect();
        parts.push(format!("{} heavy run(s) reserve room: {}", running.len(), kinds.join(", ")));
    }
    match scan {
        Some(s) => {
            let free: u64 = s.reclaimable.values().sum();
            let mut by: Vec<(&String, &u64)> = s.reclaimable.iter().filter(|(_, b)| **b > 0).collect();
            by.sort_by_key(|(_, b)| std::cmp::Reverse(**b));
            let top: Vec<String> = by.iter().take(3).map(|(w, b)| format!("{w} {}", gb(**b))).collect();
            let which = if top.is_empty() { String::new() } else { format!(" ({})", top.join(", ")) };
            parts.push(format!("loom can free {} of build units{which}", gb(free)));
            if s.owner_unknown > 0 {
                parts.push(format!("{} of build units no ledger traces are kept", gb(s.owner_unknown)));
            }
            let folders: Vec<String> = s.folders.iter().take(3).map(|(f, b)| format!("{f} {}", gb(*b))).collect();
            if !folders.is_empty() {
                parts.push(format!("the largest build folders: {}", folders.join(", ")));
            }
        }
        None => parts.push("no reclaim scan yet".into()),
    }
    parts.push("`loom clean` lists the rest (merged worktrees' folders, caches)".into());
    parts.push(
        "a folder shared by worktrees is given to loom (`CARGO_TARGET_DIR=<folder> loom lock run heavy -- …`), not set \
         inside the command, so loom can take turns in it and free it"
            .into(),
    );
    Ok(parts.join("; "))
}

/// Decides a heavy run that holds a slot, and reserves its cost in the same transaction when it is admitted: the next
/// waiter's decision reads the reservation, so two runs can't both take the same room. Memory, swap and load, the
/// dead runs and the run's own folder are read before the transaction (they run commands or walk files). Free disk is
/// read inside it, after no sampler can publish a folder size any more (review r3, D5): a size published after an
/// earlier reading would credit a run with bytes that reading never showed.
pub fn admit_and_reserve(app: &mut App, cost: &BuildCost, pid: i64, host: &str, target: Option<&Path>) -> Result<Verdict> {
    let volume = disk(app);
    let facts = crate::host::facts(&volume);
    let rss = crate::host::usage::rss_by_group().unwrap_or_default();
    let dead = dead_runs(app)?;
    let target = target.map(|t| (t.display().to_string(), crate::host::usage::dir_bytes(t)));
    let guard = app.cfg.guard.clone();
    app.write(Source::Cli, |tx, ctx| {
        let mut facts = facts.clone();
        facts.disk_free_bytes = crate::host::usage::disk_free(&volume).or(facts.disk_free_bytes);
        let d = Decide { facts: &facts, guard: &guard, rss: &rss, dead: &dead, cost, pid, host, target: target.clone() };
        decide_and_reserve(tx, ctx.now, &d)
    })
}

/// What one admission decides on.
struct Decide<'a> {
    facts: &'a crate::domain::health::Facts,
    guard: &'a crate::domain::health::GuardConfig,
    rss: &'a BTreeMap<u32, u64>,
    dead: &'a BTreeSet<(i64, String)>,
    cost: &'a BuildCost,
    pid: i64,
    host: &'a str,
    /// The target folder the run holds, and its size now.
    target: Option<(String, u64)>,
}

fn decide_and_reserve(tx: &mut dyn crate::store::Tx, now: crate::clock::Ts, d: &Decide) -> Result<Verdict> {
    let alive = |run: &heavy::RunningRun| !d.dead.contains(&(run.pid, run.host.clone()));
    heavy::sweep(tx, now, &alive)?;
    let running = running_of(heavy::running(&*tx, now, &alive)?, Some(d.pid), d.rss);
    let v = admission::admit(d.facts, d.guard, &running, d.cost);
    if v.ok {
        let (target, size) = match &d.target {
            Some((t, size)) => (Some(t.clone()), *size),
            None => (None, 0),
        };
        let run = heavy::RunningRun {
            pid: d.pid,
            host: d.host.to_string(),
            child_pid: 0,
            cost: d.cost.clone(),
            disk_free_start: d.facts.disk_free_bytes.unwrap_or(0),
            since: Some(now),
            target,
            target_start: size,
            target_size: size,
            shared: false,
        };
        heavy::start_running(tx, &run)?;
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::build_cost::Basis;

    const GB: u64 = 1 << 30;

    fn argv(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    /// C17 (review r2): a command takes turns in its target folder unless every program it runs can't reach one.
    /// Cargo behind `env`, an assignment, `sh -c`, `timeout`, `nice`, `make` or as `cargo.exe` still takes turns; a
    /// miss is a test binary replaced under a running test, a false take only a wait. Review r3 (D2): only `go`,
    /// `gotestsum` and `tsc` can't reach a Cargo folder; a test runner runs its binaries, docker can mount it.
    #[test]
    fn a_command_takes_turns_unless_it_is_known_not_to_be_cargo() {
        let t = |a: Vec<String>| Build::new(a, PathBuf::from("/"), None, Some(PathBuf::from("/t")), None).takes_turns();
        for cargo in [
            argv("cargo test --lib"),
            argv("/Users/me/.rustup/toolchains/stable/bin/cargo check"),
            sh("cd loom && cargo test 2>&1 | tail"),
            argv("env RUST_LOG=1 cargo test"),
            argv("RUST_BACKTRACE=1 cargo test"),
            sh("RUST_BACKTRACE=1 cargo test"),
            argv("timeout 900 cargo test"),
            argv("nice -n 5 cargo test"),
            argv("make test"),
            argv("just test"),
            argv("cargo.exe test"),
            argv("./scripts/ci.sh"),
            sh("pnpm build && cargo test"),
        ] {
            assert!(t(cargo.clone()), "{cargo:?} takes turns");
        }
        for scripts in [argv("pnpm build"), argv("npm run tauri build"), argv("xcodebuild -scheme Loom"), argv("python -m maturin develop")] {
            assert!(t(scripts.clone()), "{scripts:?} runs project scripts, which may run Cargo");
        }
        for reaches in [argv("npx playwright test"), sh("cd web && npx vitest run | tail -5"), argv("env CI=1 npx jest"), argv("docker run -v x:/t img")] {
            assert!(t(reaches.clone()), "{reaches:?} runs or mounts the folder's files (review r3, D2)");
        }
        for not in [argv("go test ./..."), sh("cd svc && go test ./... | tail -5"), argv("gotestsum ./..."), argv("tsc -p .")] {
            assert!(!t(not.clone()), "{not:?} never touches a Cargo folder");
        }
        assert!(!Build::new(argv("cargo test"), PathBuf::from("/"), None, None, None).takes_turns(), "no folder, no turns");
        let dir = std::env::temp_dir().join(format!("loom-heavy-nocargo-{}", std::process::id()));
        let go = Build::new(argv("go test ./..."), dir.clone(), Some("/w/a".into()), Some(dir.clone()), None);
        assert!(go.take_target().unwrap().is_none(), "nothing held for a non-Cargo command");
        assert!(!dir.join(".loom-heavy.lock").exists());
    }

    /// Review r3 (D1): a run takes its turn in the folder its command writes, and is charged by a folder's growth only
    /// when loom knows by construction that the folder is the run's: loom handed it over, every program is Cargo,
    /// `cargo-nextest` or plumbing, and nothing in the command points Cargo elsewhere. Each row: the command, its turn
    /// folder, its exact folder; loom hands every one `/t`.
    #[test]
    fn a_run_takes_turns_where_its_command_writes_and_is_exact_only_by_construction() {
        let home = std::env::var("HOME").unwrap_or_default();
        let t = Some(PathBuf::from("/t"));
        let x = Some(PathBuf::from("/x"));
        let rows: Vec<(Vec<String>, Option<PathBuf>, Option<PathBuf>)> = vec![
            (argv("cargo test --lib"), t.clone(), t.clone()),
            (sh("cd loom && cargo test 2>&1 | tail -5"), t.clone(), t.clone()),
            (argv("cargo nextest run"), t.clone(), t.clone()),
            (argv("cargo-nextest run"), t.clone(), t.clone()),
            (argv("env RUST_LOG=1 timeout 900 cargo test"), t.clone(), t.clone()),
            (argv("env CARGO_TARGET_DIR=/t cargo test"), t.clone(), t.clone()),
            (argv("env CARGO_TARGET_DIR=/x cargo test"), x.clone(), None),
            (sh("CARGO_TARGET_DIR=/x cargo test"), x.clone(), None),
            (sh("export CARGO_TARGET_DIR=/x; cargo test"), x.clone(), None),
            (argv("cargo test --target-dir /x"), x.clone(), None),
            (argv("cargo test --target-dir=/x"), x.clone(), None),
            (argv("env CARGO_TARGET_DIR=~/x cargo test"), Some(PathBuf::from(&home).join("x")), None),
            (argv("env CARGO_TARGET_DIR=$TARGET cargo test"), None, None),
            (argv("env -u CARGO_TARGET_DIR cargo test"), None, None),
            (argv("env -i PATH=/bin cargo test"), None, None),
            (argv("env CARGO_BUILD_TARGET_DIR=/x cargo test"), t.clone(), t.clone()),
            (argv("pnpm build"), t.clone(), None),
            (argv("bash scripts/cargo.sh test"), t.clone(), None),
            (argv("./scripts/cargo.sh test"), t.clone(), None),
            (sh("cargo build && ./target/debug/app"), t.clone(), None),
            (argv("npx playwright test"), t.clone(), None),
            (argv("go test ./..."), None, None),
        ];
        for (cmd, turn, exact) in rows {
            let b = Build::new(cmd.clone(), PathBuf::from("/"), None, t.clone(), None);
            assert_eq!((b.turn_folder(), b.exact_folder().map(Path::to_path_buf)), (turn, exact), "{cmd:?}");
        }
        let unhanded = Build::new(argv("cargo test"), PathBuf::from("/"), None, None, None);
        assert_eq!((unhanded.turn_folder(), unhanded.exact_folder()), (None, None), "no folder handed over");
        let note = Build::new(argv("env CARGO_TARGET_DIR=/x cargo test"), PathBuf::from("/"), None, t.clone(), None).folder_note();
        assert!(note.is_some_and(|n| n.contains("CARGO_TARGET_DIR=<folder> loom lock run heavy")), "it says how to hand it over");
        assert!(Build::new(argv("cargo test"), PathBuf::from("/"), None, t, None).folder_note().is_none());
    }

    /// C6 (review r1): reclaim sees a target a heavy run holds, without ever making a run taking its share see it as
    /// another worktree's.
    #[test]
    fn a_held_target_is_seen_in_use() {
        let target = std::env::temp_dir().join(format!("loom-heavy-in-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        assert!(!target_in_use(&target), "never held");
        let hold = hold_target(&target, "/w/a").unwrap();
        assert!(hold.is_some());
        assert!(target_in_use(&target), "held by a run");
        assert!(hold_target(&target, "/w/a").is_ok(), "the same worktree still joins after the probe");
        drop(hold);
        let _ = std::fs::remove_dir_all(&target);
    }

    /// C2 (review r1): two waiters that both saw room can't both take it. The decision and the reservation of the
    /// admitted run's cost are one transaction, so the second decision counts the first run before its command starts.
    #[test]
    fn the_second_of_two_runs_admitted_together_sees_the_firsts_reservation() {
        use crate::domain::ops::lock;
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-heavy-reserve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.domain.get_mut("heavy").unwrap().holders = 2;
        let now: crate::clock::Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let facts = crate::domain::health::Facts {
            free_memory_pct: Some(60.0),
            swap_used_bytes: Some(0),
            disk_free_bytes: Some(12 * GB),
            load_1m: Some(1.0),
            cpus: Some(10),
            memory_total_bytes: Some(16 * GB),
            disk_path: None,
        };
        let guard = crate::domain::health::GuardConfig { min_disk_gb: 8.0, ..Default::default() };
        let cost = BuildCost { kind: "k".into(), disk_peak: 3 * GB, disk_growth: GB, memory_peak: GB, basis: Basis::Measured { runs: 3, less_exact: false } };
        let dead = BTreeSet::new();
        let decide = |db: &mut crate::store::Db, pid: i64, dead: &BTreeSet<(i64, String)>, size: u64| {
            db.write(|tx| {
                let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
                let claim = lock::Claim { domain: "heavy", ttl: std::time::Duration::from_secs(600), pid, host: "h", command: "cargo test" };
                lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
                let rss = BTreeMap::new();
                let target = Some(("/t".to_string(), size));
                let d = Decide { facts: &facts, guard: &guard, rss: &rss, dead, cost: &cost, pid, host: "h", target };
                decide_and_reserve(tx, now, &d)
            })
            .unwrap()
        };
        let first = decide(&mut db, 1, &dead, GB);
        assert!(first.ok, "12 GB less 3 leaves 9 over the floor: {first:?}");
        let second = decide(&mut db, 2, &dead, GB);
        assert!(!second.ok, "12 GB less 3 and 3 leaves 6 under the floor; the first run's reservation counts: {second:?}");
        assert!(second.why.contains("less 6 GB for builds leaves 6 GB"), "{}", second.why);
        let reserved = db.read(|r| heavy::running(r, now, &|_| true)).unwrap();
        assert_eq!(reserved.iter().map(|r| (r.pid, r.child_pid)).collect::<Vec<_>>(), vec![(1, 0)], "reserved before it started");
        assert_eq!((reserved[0].target.as_deref(), reserved[0].target_start), (Some("/t"), GB), "with its folder's size then");
        // The refused run gives its slot back, as `hold` does.
        db.write(|tx| {
            let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
            lock::release(tx, &ctx, "heavy", 2, "h", None, None)
        })
        .unwrap();
        // C21 (review r2): once run 1's loom and command are gone, its reservation stops counting at once.
        let gone: BTreeSet<(i64, String)> = [(1, "h".to_string())].into();
        let third = decide(&mut db, 2, &gone, GB);
        assert!(third.ok, "the dead run's 3 GB are free again: {third:?}");
        let left = db.read(|r| heavy::running(r, now, &|_| true)).unwrap();
        assert_eq!(left.iter().map(|r| r.pid).collect::<Vec<_>>(), vec![2], "and its record is swept");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// C1 (review r1): the ledger is written for a repo whose Cargo workspace is not at the git root, as loom's own is
    /// (`loom/`). A real `git` repo with the crate in a subfolder, a real `cargo metadata`, and a target holding a unit
    /// the run built: the unit is the worktree's afterwards, and its next build is warm.
    #[test]
    fn a_nested_workspaces_units_go_into_the_ledger() {
        let root = std::env::temp_dir().join(format!("loom-heavy-nested-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (repo, target) = (root.join("repo"), root.join("target"));
        std::fs::create_dir_all(repo.join("sub/src")).unwrap();
        std::fs::write(repo.join("sub/Cargo.toml"), "[package]\nname = \"nested-crate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        std::fs::write(repo.join("sub/src/lib.rs"), "").unwrap();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git").args(args).current_dir(&repo).output().unwrap().status.success();
            assert!(ok, "git {args:?}");
        };
        git(&["init", "-q"]);
        git(&["add", "."]);
        let unit = target.join("debug/.fingerprint/nested_crate-0123456789abcdef");
        std::fs::create_dir_all(&unit).unwrap();
        std::fs::write(unit.join("lib-nested_crate"), "fp").unwrap();
        std::fs::write(unit.join("invoked.timestamp"), "").unwrap();
        let worktree = repo.display().to_string();
        let build = Build::new(argv("cargo test"), repo.clone(), Some(worktree.clone()), Some(target.clone()), None);
        assert!(!build.warm());
        build.note_units(std::time::SystemTime::UNIX_EPOCH, None);
        assert!(!build.warm(), "a run that didn't hold the folder notes nothing (C18 of review r2)");
        let held = build.turn_folder();
        build.note_units(std::time::SystemTime::UNIX_EPOCH, held.as_deref());
        let ledger = super::super::clean::units::ledger(&std::fs::canonicalize(&target).unwrap());
        assert_eq!(
            ledger.get(&("debug".to_string(), "nested_crate-0123456789abcdef".to_string())),
            Some(&BTreeSet::from([worktree.clone()])),
            "{ledger:?}"
        );
        assert!(build.warm(), "its next build is warm");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Review r3 (R3-D3): `admit_and_reserve` reads free disk first, then walks the candidate's folder, reads `ps` and
    /// runs `kill -0`, and only then opens the transaction that reads the running runs' published folder sizes. A size
    /// another loom's sampler publishes in between credits run 1 with writes the stale free-disk reading never showed.
    #[test]
    fn review_r3_free_disk_read_before_a_published_size_is_not_credited_twice() {
        use crate::domain::ops::lock;
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-heavy-r3-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.domain.get_mut("heavy").unwrap().holders = 2;
        let now: crate::clock::Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let facts = |free: u64| crate::domain::health::Facts {
            free_memory_pct: Some(60.0),
            swap_used_bytes: Some(0),
            disk_free_bytes: Some(free),
            load_1m: Some(1.0),
            cpus: Some(10),
            memory_total_bytes: Some(16 * GB),
            disk_path: None,
        };
        let guard = crate::domain::health::GuardConfig { min_disk_gb: 8.0, ..Default::default() };
        let cost = |peak: u64| BuildCost { kind: "k".into(), disk_peak: peak, disk_growth: 0, memory_peak: GB, basis: Basis::Measured { runs: 3, less_exact: false } };
        let dead = BTreeSet::new();
        let decide = |db: &mut crate::store::Db, pid: i64, f: &crate::domain::health::Facts, c: &BuildCost, t: &str, size: u64| {
            db.write(|tx| {
                let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
                let claim = lock::Claim { domain: "heavy", ttl: std::time::Duration::from_secs(600), pid, host: "h", command: "cargo test" };
                lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
                let rss = BTreeMap::new();
                let d = Decide { facts: f, guard: &guard, rss: &rss, dead: &dead, cost: c, pid, host: "h", target: Some((t.to_string(), size)) };
                decide_and_reserve(tx, now, &d)
            })
            .unwrap()
        };
        // Run 1 (folder /t at 1 GB, peak 4 GB) is admitted at 16 GB free.
        assert!(decide(&mut db, 1, &facts(16 * GB), &cost(4 * GB), "/t", GB).ok);
        // Run 1 has written 2 GB: 14 GB free, and its sampler published that. Candidate 2 reads free disk now: 14 GB.
        db.write(|tx| heavy::note_size(tx, 1, "h", 3 * GB)).unwrap();
        let stale = facts(14 * GB);
        // While candidate 2 walks its folder and runs ps and kill -0, run 1 writes 1.5 GB more (12.5 GB free) and its
        // sampler publishes the folder at 4.5 GB.
        db.write(|tx| heavy::note_size(tx, 1, "h", 4 * GB + GB / 2)).unwrap();
        // Truth: 12.5 GB free, run 1 still needs 0.5 GB, candidate 2 needs 4 GB: 8.0 left; 4.5 GB needs 7.5 GB left.
        let v = decide(&mut db, 2, &stale, &cost(4 * GB + GB / 2), "/u", GB);
        assert!(!v.ok, "12.5 GB free less 0.5 (run 1) and 4.5 (run 2) leaves 7.5 GB, under the 8 GB floor; admitted on the \
                       stale 14 GB reading: {v:?}");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_kind_names_the_heavy_pattern_it_matched() {
        let cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let cmd = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(pattern(&cfg, &cmd("cargo test --lib -- capacity")), "cargo test");
        assert_eq!(pattern(&cfg, &cmd("mvn -B verify")), "mvn verify");
        let wrapped = vec!["sh".to_string(), "-c".to_string(), "cd loom && cargo test 2>&1 | tail".to_string()];
        assert_eq!(pattern(&cfg, &wrapped), "cargo test");
        assert_eq!(pattern(&cfg, &cmd("./scripts/build.sh --fast")), "build.sh");
        // Review r3 (D8): a command no pattern matches is named by the program it runs, not by `env`, `sh` or `bash`.
        assert_eq!(pattern(&cfg, &cmd("env X=1 ./scripts/a.sh")), "a.sh");
        assert_eq!(pattern(&cfg, &cmd("env Y=2 ./scripts/b.sh")), "b.sh");
        assert_eq!(pattern(&cfg, &cmd("bash scripts/proof.sh --fast")), "proof.sh");
        assert_eq!(pattern(&cfg, &cmd("nice -n 5 make lint")), "make");
        let script = vec!["sh".to_string(), "-c".to_string(), "cd web && pnpm lint | tail".to_string()];
        assert_eq!(pattern(&cfg, &script), "pnpm");
    }
}
