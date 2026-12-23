//! The machine side of heavy runs and builders: which repo and folder a heavy command builds in, what the running
//! ones keep reserved, and how many more builders the machine has room for. Measured here, kept by `ops::heavy`,
//! judged by `domain::admission`.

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
    /// heavy -- …`) or the repo's shared one it set.
    pub target: Option<PathBuf>,
    /// The repo's name when the caller knows it better than the folder's git does (`pr prove` runs in an export).
    pub repo: Option<String>,
    pub folder: Folder,
    /// `target` is a folder the repo's worktrees share: loom's own, or a given one outside the worktree or noted by
    /// another worktree.
    pub shared: bool,
    pub kinds: Kinds,
    /// The worktree the command's Cargo calls build (`source_tree`), when loom can tell.
    pub source: Option<PathBuf>,
}

/// What a command's Cargo runs build, to tell a warm folder from a cold one: per Cargo call its profile, features and
/// target platform (`release features=a,b`), and the toolchain the command picks (`cargo +nightly`, an assigned
/// `RUSTUP_TOOLCHAIN`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kinds {
    pub builds: Vec<String>,
    pub plus: Option<String>,
    pub rustup_toolchain: Option<String>,
}

/// Reads `Kinds` from the command alone.
pub fn kinds(argv: &[String]) -> Kinds {
    let mut k = Kinds::default();
    for r in crate::cli::hook::ran(argv) {
        if let Some(t) = r.assigned.iter().find(|(n, _)| n == "RUSTUP_TOOLCHAIN").and_then(|(_, v)| v.clone()) {
            k.rustup_toolchain = Some(t);
        }
        if !CARGO.contains(&r.program.as_str()) {
            continue;
        }
        let mut args = r.args.iter().peekable();
        if let Some(plus) = args.peek().and_then(|a| a.strip_prefix('+')) {
            k.plus = Some(plus.to_string());
            args.next();
        }
        let mut profile = None;
        let (mut features, mut flags, mut platform) = (Vec::<String>::new(), Vec::<&str>::new(), None);
        let mut subcommand = None;
        while let Some(a) = args.next() {
            let a = a.as_str();
            if a == "--" {
                break;
            }
            let value = |flag: &str, args: &mut std::iter::Peekable<std::slice::Iter<String>>| -> Option<String> {
                match a.strip_prefix(flag) {
                    Some("") => args.next().cloned(),
                    Some(v) => v.strip_prefix('=').map(str::to_string).or_else(|| (flag == "-F").then(|| v.to_string())),
                    None => None,
                }
            };
            if a == "--release" || a == "-r" {
                profile = Some("release".to_string());
            } else if let Some(p) = value("--profile", &mut args) {
                profile = Some(p);
            } else if let Some(f) = value("--features", &mut args).or_else(|| value("-F", &mut args)) {
                features.extend(f.split([',', ' ']).filter(|f| !f.is_empty()).map(str::to_string));
            } else if a == "--all-features" || a == "--no-default-features" {
                flags.push(a);
            } else if let Some(t) = value("--target", &mut args) {
                platform = Some(t);
            } else if !a.starts_with('-') && subcommand.is_none() {
                subcommand = Some(a);
            }
        }
        let profile = profile.unwrap_or_else(|| if subcommand == Some("bench") { "bench" } else { "dev" }.to_string());
        features.sort();
        features.dedup();
        let mut key = profile;
        if !features.is_empty() {
            key += &format!(" features={}", features.join(","));
        }
        flags.sort();
        for f in flags {
            key += &format!(" {}", f.trim_start_matches('-'));
        }
        if let Some(t) = platform {
            key += &format!(" target={t}");
        }
        if !k.builds.contains(&key) {
            k.builds.push(key);
        }
    }
    k
}

/// What a heavy command does with Cargo's target folder, read from the command alone.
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
/// Programs that can't build into or run from a Cargo target folder (a test runner such as playwright runs the folder's
/// binaries, docker can mount it, and a package runner, `make`, `python`, `swift` or `xcodebuild` may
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

/// The worktree `argv`'s Cargo calls build, run in `dir` (in `worktree`): the git worktree of the folder they run in,
/// following each `cd` before them. None when loom can't tell: a `cd` to a variable, Cargo calls in two worktrees, a
/// `--manifest-path`, or no Cargo call it can see.
pub fn source_tree(argv: &[String], dir: &Path, worktree: Option<&str>) -> Option<PathBuf> {
    let mut cwd = Some(dir.to_path_buf());
    let mut builds: Vec<PathBuf> = Vec::new();
    for r in crate::cli::hook::ran(argv) {
        if r.program == "cd" {
            cwd = match (cwd, r.args.iter().find(|a| !a.starts_with('-'))) {
                (Some(c), Some(to)) => resolve(to, &c),
                (_, None) => std::env::var_os("HOME").map(PathBuf::from),
                (None, _) => None,
            };
        } else if CARGO.contains(&r.program.as_str()) {
            if r.args.iter().any(|a| a.starts_with("--manifest-path")) {
                return None;
            }
            let here = cwd.clone()?;
            if !builds.contains(&here) {
                builds.push(here);
            }
        }
    }
    let [only] = builds.as_slice() else { return None };
    let only = std::fs::canonicalize(only).unwrap_or_else(|_| only.clone());
    if worktree.is_some() && std::fs::canonicalize(dir).is_ok_and(|d| d == only) {
        return worktree.map(PathBuf::from);
    }
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&only)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!top.is_empty()).then(|| PathBuf::from(top))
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
        let kinds = kinds(&argv);
        let source = source_tree(&argv, &dir, worktree.as_deref());
        Build { argv, dir, worktree, target, repo, folder, shared: false, kinds, source }
    }

    /// Before a held run in a folder worktrees share: notes the workspace's crates, and when the folder was last built
    /// from another worktree, or loom can't tell which this run builds, drops the workspace crates' fingerprints so
    /// Cargo builds them again from this run's sources. Cargo calls a unit fresh when no source file is newer than its
    /// last build, and another worktree's file can be older than that build and still differ, so its binary would be
    /// the other worktree's. Third-party builds stay.
    pub fn hand_over(&self, target: &Path) {
        let tree = self.source.as_deref().or(self.worktree.as_deref().map(Path::new));
        if let Some(tree) = tree {
            let crates = super::clean::units::workspace_crates(tree, &self.dir);
            if let Err(e) = super::clean::units::note_crates(target, &crates) {
                crate::errln!("loom: could not note the workspace's crates in {}: {e}", target.display());
            }
        }
        let source = self.source.as_ref().map(|p| p.display().to_string());
        match super::clean::units::hand_over(target, source.as_deref()) {
            Ok((_, 0)) => {}
            Ok((last, n)) => crate::errln!(
                "loom: {} was last built from {}; its {n} workspace builds are built again from this run's sources",
                target.display(),
                last.filter(|l| !l.is_empty()).unwrap_or_else(|| "sources loom can't name".into())
            ),
            Err(e) => crate::errln!("loom: could not hand {} over to this run: {e}", target.display()),
        }
    }

    /// The folder the command writes, so its turn is taken there: the one it names, else the one loom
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

    /// Whether the command takes turns in a target folder with other worktrees' runs.
    pub fn takes_turns(&self) -> bool {
        self.turn_folder().is_some()
    }

    /// The shared folder this run is priced by: the repo's shared folder it builds into, when every program is Cargo or
    /// plumbing, nothing points Cargo elsewhere, and the folder already built every kind this run builds (profile,
    /// features, target platform; the folder is per toolchain). Such a run takes only the folder's growth; anything
    /// else (a new profile or feature set, a script, a package runner) is priced as a fresh build.
    pub fn shared_key(&self) -> Option<String> {
        let target = self.target.as_deref().filter(|_| self.shared && self.folder.only_cargo && !self.folder.overrides)?;
        let built = super::clean::units::noted_builds(target);
        let warm = !self.kinds.builds.is_empty() && self.kinds.builds.iter().all(|k| built.contains(k));
        warm.then(|| target.display().to_string())
    }

    /// Whether this run is nested in the heavy run that holds its folder (`inherited`): it runs in that run's slot,
    /// reservation and measurement.
    pub fn nested(&self) -> bool {
        self.turn_folder().is_some_and(|t| inherited(&std::fs::canonicalize(&t).unwrap_or(t)))
    }

    /// The folder's hold, tried once (`hold_target`); Ok(None) when the command takes no turns.
    pub fn take_target(&self) -> std::result::Result<Option<TargetHold>, String> {
        match self.turn_folder() {
            Some(t) => {
                let who = format!("{} (pid {})", self.worktree.as_deref().unwrap_or("no worktree"), std::process::id());
                hold_target(&t, &who)
            }
            None => Ok(None),
        }
    }

    /// After the run, the units it built for this worktree go into the ledger of the folder it held, so reclaim knows
    /// whose they are. The crates are every Cargo workspace's in the worktree. Only a run that held its folder (`held`)
    /// notes units: one that took no turns may have gone beside another worktree's build, and would note that build's
    /// units as its own.
    pub fn note_units(&self, since: std::time::SystemTime, held: Option<&Path>) {
        let (Some(worktree), Some(target)) = (&self.worktree, held) else { return };
        let crates = super::clean::units::workspace_crates(Path::new(worktree), &self.dir);
        let noted = super::clean::units::note_built(target, worktree, &crates, since)
            .and_then(|_| super::clean::units::note_builds(target, &self.kinds.builds));
        if let Err(e) = noted {
            crate::errln!("loom: could not note the built units in {}: {e}", target.display());
        }
    }

    /// Said before the run when the command points Cargo at a folder of its own: loom can take turns there only when
    /// it sees it.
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
            "loom: {what}; it is priced as a fresh build. Give the folder to loom instead, or none and loom shares the \
             repo's: `CARGO_TARGET_DIR=<folder> loom lock run heavy -- <command>`"
        ))
    }
}

/// The repo a run builds: the name the caller gave, else the main clone's folder name.
pub fn repo_of(build: &Build) -> String {
    build.repo.clone().or_else(|| repo_name(&build.dir)).unwrap_or_else(|| "no repo".into())
}

/// The main clone's folder name: every worktree of a repo shares it.
pub fn repo_name(dir: &Path) -> Option<String> {
    let common = git_common_dir(dir)?;
    let repo = if common.file_name().is_some_and(|n| n == ".git") { common.parent()?.to_path_buf() } else { common };
    Some(repo.file_name()?.to_string_lossy().into_owned())
}

/// The repo's git folder, which every worktree of it shares.
pub fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(dir)
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    Some(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

const TARGET_LOCK: &str = ".loom-heavy.lock";
const TARGET_GATE: &str = ".loom-heavy.gate";
/// Names the hold a heavy run's command inherited (`<fd> <folder>`), so a heavy run nested in it builds in the same
/// folder without waiting for itself.
pub const HELD_ENV: &str = "LOOM_TARGET_HELD";

/// One heavy run at a time in a Cargo target folder: Cargo locks the folder only while it builds, not while the tests
/// it built run, so a second run's build would replace the binaries the first is running, whichever worktree either
/// builds. The command inherits the lock (`inherit`), so it lasts as long as the command's processes do, even when
/// loom itself is killed; a heavy run nested in the command finds it through `HELD_ENV` and builds inside it.
#[derive(Debug)]
pub struct TargetHold {
    file: Option<std::fs::File>,
    folder: PathBuf,
}

impl TargetHold {
    /// Whether this run took the hold itself, not inside a holder's command.
    pub fn owned(&self) -> bool {
        self.file.is_some()
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The marker the command gets in `HELD_ENV`, and the lock's descriptor the command must inherit; None for a hold
    /// this run itself inherited (its command has it already).
    pub fn inherit(&self) -> Option<(String, i32)> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let fd = self.file.as_ref()?.as_raw_fd();
            Some((format!("{fd} {}", self.folder.display()), fd))
        }
        #[cfg(not(unix))]
        {
            None
        }
    }
}

/// Whether this process inherited the hold on `target` from a heavy run it runs under: `HELD_ENV` names the folder and
/// a descriptor that is open on that folder's lock file.
fn inherited(target: &Path) -> bool {
    std::env::var_os(HELD_ENV).is_some_and(|m| inherited_from(&m.to_string_lossy(), target))
}

/// Whether `marker` (`<fd> <folder>`) names a descriptor of this process that is open on `target`'s lock file and
/// holds the lock.
fn inherited_from(marker: &str, target: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // The folder in the marker is for people; the descriptor's file decides.
        let Some(fd) = marker.split(' ').next().and_then(|fd| fd.parse::<i32>().ok()) else { return false };
        let Ok(on_disk) = std::fs::metadata(target.join(TARGET_LOCK)) else { return false };
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: fstat writes a stat into the buffer and reads nothing else; a closed or foreign fd just fails.
        if unsafe { libc::fstat(fd, st.as_mut_ptr()) } != 0 {
            return false;
        }
        // SAFETY: fstat succeeded, so the buffer is initialised.
        let st = unsafe { st.assume_init() };
        if st.st_dev as u64 != on_disk.dev() || st.st_ino as u64 != on_disk.ino() {
            return false;
        }
        // The descriptor must hold the lock itself: a lock on one open file is taken again at once by its holder and
        // refused to any other open of the file.
        // SAFETY: flock on a descriptor this process has open; it changes no memory.
        unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = (marker, target);
        false
    }
}

/// Takes `target`'s hold for this run (`who` names it in the message another run gets), or says who holds it. A run
/// nested in the holder's command takes nothing and goes. A short-lived gate file keeps a probe (`target_in_use`) from
/// ever making a taker see the folder as busy.
pub fn hold_target(target: &Path, who: &str) -> std::result::Result<Option<TargetHold>, String> {
    use std::io::{Read, Seek, Write};
    // Made first, so the path is canonical whether or not the folder existed: a nested run names it the same way.
    let _ = std::fs::create_dir_all(target);
    let target = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf());
    if inherited(&target) {
        return Ok(Some(TargetHold { file: None, folder: target }));
    }
    let open = |name: &str| {
        std::fs::create_dir_all(&target).and_then(|_| {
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
    if let Err(e) = gate.lock() {
        crate::errln!("loom: cannot lock {} for this run: {e}", target.display());
        return Ok(None);
    }
    let taken = match file.try_lock() {
        Ok(()) => {
            let _ = file.set_len(0).and_then(|_| file.rewind()).and_then(|_| file.write_all(who.as_bytes()));
            Ok(())
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let mut holder = String::new();
            let _ = file.rewind().and_then(|_| file.read_to_string(&mut holder));
            let holder = if holder.trim().is_empty() { "another heavy run".to_string() } else { holder };
            Err(format!(
                "the Cargo target {} is in use by a heavy run of {holder}; runs in one target folder take turns, so one \
                 build never replaces the binaries another run is testing (`lsof {}` shows what holds it)",
                target.display(),
                target.join(TARGET_LOCK).display()
            ))
        }
        Err(std::fs::TryLockError::Error(e)) => {
            crate::errln!("loom: cannot lock {} for this run: {e}", target.display());
            drop(gate);
            return Ok(None);
        }
    };
    drop(gate);
    taken.map(|()| Some(TargetHold { file: Some(file), folder: target }))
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

/// The admitted runs on this host whose loom and command are both gone, read before any write
/// transaction (it runs `kill -0`): their reservations stop counting at once.
fn dead_runs(app: &mut App) -> Result<BTreeSet<(i64, String)>> {
    let here = super::lock::hostname();
    let records = app.read(|r, ctx| heavy::running(r, ctx.now, &here, &|_| true))?;
    Ok(records.into_iter().filter(|r| !alive(r, &here)).map(|r| (r.pid, r.host)).collect())
}

/// The heavy runs admitted and not ended, earliest first, each with its process tree's memory from `rss` (one `ps`).
fn running_of(records: Vec<heavy::RunningRun>, except_pid: Option<i64>, rss: &BTreeMap<u32, u64>) -> Vec<Running> {
    records
        .into_iter()
        .filter(|run| Some(run.pid) != except_pid)
        .map(|run| Running {
            memory_used: if run.child_pid > 0 { rss.get(&(run.child_pid as u32)).copied().unwrap_or(0) } else { 0 },
            cost: run.cost,
        })
        .collect()
}

pub fn running_now(app: &mut App, except_pid: Option<i64>) -> Result<Vec<Running>> {
    let dead = dead_runs(app)?;
    let here = super::lock::hostname();
    let records = app.read(|r, ctx| heavy::running(r, ctx.now, &here, &|run| !dead.contains(&(run.pid, run.host.clone()))))?;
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

/// What prices a heavy run: its repo and the warm shared folder it builds into. The cost is read again at each look
/// and inside the admission transaction, so a run that waited is priced by what finished meanwhile.
#[derive(Clone, Debug, Default)]
pub struct Price {
    pub repo: String,
    pub shared: Option<String>,
}

impl Price {
    pub fn cost(&self, r: &dyn crate::store::Reader, now: crate::clock::Ts) -> Result<BuildCost> {
        heavy::cost(r, &self.repo, self.shared.as_deref(), now)
    }
}

/// The verdict for a heavy run of `cost` now; a first look while it waits, the decision is `admit_and_reserve`'s.
pub fn verdict(app: &mut App, cost: &BuildCost, pid: i64) -> Result<(crate::domain::health::Facts, Verdict)> {
    let facts = crate::host::facts(&disk(app));
    let running = running_now(app, Some(pid))?;
    let v = admission::admit(&facts, &app.cfg.guard, &running, cost);
    Ok((facts, v))
}

/// What holds the disk, and what loom could free, for a run the disk holds back: the admitted runs' reservations, and
/// the last reclaim scan.
pub fn disk_context(app: &mut App, pid: i64) -> Result<String> {
    let running = running_now(app, Some(pid))?;
    let scan = app.read(|r, _| heavy::reclaim_scan(r))?;
    let gb = crate::domain::build_cost::gb;
    let mut parts = Vec::new();
    if !running.is_empty() {
        let kinds: Vec<String> = running.iter().map(|r| format!("{} ({} peak)", r.cost.repo, gb(r.cost.disk_peak))).collect();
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
    Ok(parts.join("; "))
}

/// Decides a heavy run that holds a slot, and reserves its cost in the same transaction when it is admitted: the next
/// waiter's decision reads the reservation, so two runs can't both take the same room. Memory, swap, load and the dead
/// runs are read before the transaction (they run commands); free disk is read inside it.
pub fn admit_and_reserve(app: &mut App, price: &Price, pid: i64, host: &str) -> Result<Verdict> {
    let volume = disk(app);
    let facts = crate::host::facts(&volume);
    let rss = crate::host::usage::rss_by_group().unwrap_or_default();
    let dead = dead_runs(app)?;
    let guard = app.cfg.guard.clone();
    app.write(Source::Cli, |tx, ctx| {
        let mut facts = facts.clone();
        facts.disk_free_bytes = crate::host::usage::disk_free(&volume).or(facts.disk_free_bytes);
        let d = Decide { facts: &facts, guard: &guard, rss: &rss, dead: &dead, price, pid, host };
        decide_and_reserve(tx, ctx.now, &d)
    })
}

/// What one admission decides on.
struct Decide<'a> {
    facts: &'a crate::domain::health::Facts,
    guard: &'a crate::domain::health::GuardConfig,
    rss: &'a BTreeMap<u32, u64>,
    dead: &'a BTreeSet<(i64, String)>,
    price: &'a Price,
    pid: i64,
    host: &'a str,
}

fn decide_and_reserve(tx: &mut dyn crate::store::Tx, now: crate::clock::Ts, d: &Decide) -> Result<Verdict> {
    let alive = |run: &heavy::RunningRun| !d.dead.contains(&(run.pid, run.host.clone()));
    heavy::sweep(tx, now, d.host, &alive)?;
    let running = running_of(heavy::running(&*tx, now, d.host, &alive)?, Some(d.pid), d.rss);
    let cost = d.price.cost(&*tx, now)?;
    let v = admission::admit(d.facts, d.guard, &running, &cost);
    if v.ok {
        let run = heavy::RunningRun { pid: d.pid, host: d.host.to_string(), child_pid: 0, cost, since: Some(now) };
        heavy::start_running(tx, &run)?;
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn argv(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    fn sh(script: &str) -> Vec<String> {
        vec!["sh".into(), "-c".into(), script.into()]
    }

    /// A command takes turns in its target folder unless every program it runs can't reach one.
    /// Cargo behind `env`, an assignment, `sh -c`, `timeout`, `nice`, `make` or as `cargo.exe` still takes turns; a
    /// miss is a test binary replaced under a running test, a false take only a wait. Only `go`, `gotestsum` and `tsc`
    /// can't reach a Cargo folder; a test runner runs its binaries, docker can mount it.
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
            assert!(t(reaches.clone()), "{reaches:?} runs or mounts the folder's files");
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

    /// A run takes its turn in the folder its command writes, and is priced by its repo's warm shared folder only when
    /// it builds there: nothing in the command points Cargo elsewhere. Each row: the command, its turn folder, and
    /// whether the shared folder prices it; loom hands every one the shared folder `/t`.
    #[test]
    fn a_run_takes_turns_where_its_command_writes_and_is_priced_by_the_shared_folder_only_there() {
        let home = std::env::var("HOME").unwrap_or_default();
        let t = Some(PathBuf::from("/t"));
        let x = Some(PathBuf::from("/x"));
        let rows: Vec<(Vec<String>, Option<PathBuf>, bool)> = vec![
            (argv("cargo test --lib"), t.clone(), true),
            (sh("cd loom && cargo test 2>&1 | tail -5"), t.clone(), true),
            (argv("cargo nextest run"), t.clone(), true),
            (argv("cargo-nextest run"), t.clone(), true),
            (argv("env RUST_LOG=1 timeout 900 cargo test"), t.clone(), true),
            (argv("env CARGO_TARGET_DIR=/t cargo test"), t.clone(), true),
            (argv("env CARGO_TARGET_DIR=/x cargo test"), x.clone(), false),
            (sh("CARGO_TARGET_DIR=/x cargo test"), x.clone(), false),
            (sh("export CARGO_TARGET_DIR=/x; cargo test"), x.clone(), false),
            (argv("cargo test --target-dir /x"), x.clone(), false),
            (argv("cargo test --target-dir=/x"), x.clone(), false),
            (argv("env CARGO_TARGET_DIR=~/x cargo test"), Some(PathBuf::from(&home).join("x")), false),
            (argv("env CARGO_TARGET_DIR=$TARGET cargo test"), None, false),
            (argv("env -u CARGO_TARGET_DIR cargo test"), None, false),
            (argv("env -i PATH=/bin cargo test"), None, false),
            (argv("env CARGO_BUILD_TARGET_DIR=/x cargo test"), t.clone(), true),
            (argv("pnpm build"), t.clone(), false),
            (argv("bash scripts/cargo.sh test"), t.clone(), false),
            (argv("./scripts/cargo.sh test"), t.clone(), false),
            (sh("cargo build && ./target/debug/app"), t.clone(), false),
            (argv("npx playwright test"), t.clone(), false),
            (argv("go test ./..."), None, false),
        ];
        let folder = std::env::temp_dir().join(format!("loom-heavy-priced-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("debug/.fingerprint/loom-0123456789abcdef")).unwrap();
        super::super::clean::units::note_builds(&folder, &["dev".into()]).unwrap();
        let canon = std::fs::canonicalize(&folder).unwrap();
        for (cmd, turn, priced) in rows {
            let mut b = Build::new(cmd.clone(), PathBuf::from("/"), None, t.clone(), None);
            assert_eq!(b.turn_folder(), turn, "{cmd:?}");
            b.target = Some(canon.clone());
            b.shared = true;
            assert_eq!(b.shared_key().is_some(), priced, "{cmd:?}");
        }
        let mut cold = Build::new(argv("cargo test"), PathBuf::from("/"), None, Some(folder.join("cold")), None);
        cold.shared = true;
        assert_eq!(cold.shared_key(), None, "a shared folder with no build yet prices nothing: a fresh build");
        let mut own = Build::new(argv("cargo test"), PathBuf::from("/"), None, Some(canon.clone()), None);
        assert_eq!(own.shared_key(), None, "a folder of its own");
        own.shared = true;
        assert_eq!(own.shared_key(), Some(canon.display().to_string()));
        let _ = std::fs::remove_dir_all(&folder);
        let unhanded = Build::new(argv("cargo test"), PathBuf::from("/"), None, None, None);
        assert_eq!((unhanded.turn_folder(), unhanded.shared_key()), (None, None), "no folder handed over");
        let note = Build::new(argv("env CARGO_TARGET_DIR=/x cargo test"), PathBuf::from("/"), None, t.clone(), None).folder_note();
        assert!(note.is_some_and(|n| n.contains("CARGO_TARGET_DIR=<folder> loom lock run heavy")), "it says how to hand it over");
        assert!(Build::new(argv("cargo test"), PathBuf::from("/"), None, t, None).folder_note().is_none());
    }

    /// A command's builds are told apart by profile, features and target platform, and its toolchain is read from
    /// `+X` and `RUSTUP_TOOLCHAIN`; a folder is warm only for the kinds a held run built there.
    #[test]
    fn a_folder_is_warm_only_for_the_kinds_built_there() {
        let k = |s: &str| kinds(&argv(s)).builds;
        assert_eq!(k("cargo test"), ["dev"]);
        assert_eq!(k("cargo test --release"), ["release"]);
        assert_eq!(k("cargo build -r --features b,a"), ["release features=a,b"]);
        assert_eq!(k("cargo test -F a --features=b --no-default-features"), ["dev features=a,b no-default-features"]);
        assert_eq!(k("cargo test --profile ci --target x86_64-unknown-linux-gnu"), ["ci target=x86_64-unknown-linux-gnu"]);
        assert_eq!(k("cargo test --features test-fault -- --features ignored"), ["dev features=test-fault"]);
        assert_eq!(k("cargo bench"), ["bench"]);
        assert!(k("make e2e").is_empty());
        assert_eq!(kinds(&argv("cargo +nightly test")).plus.as_deref(), Some("nightly"));
        assert_eq!(kinds(&argv("env RUSTUP_TOOLCHAIN=1.97.1 cargo test")).rustup_toolchain.as_deref(), Some("1.97.1"));
        let folder = std::env::temp_dir().join(format!("loom-heavy-kinds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let canon = std::fs::canonicalize(&folder).unwrap();
        let build = |cmd: &str| {
            let mut b = Build::new(argv(cmd), PathBuf::from("/"), None, Some(canon.clone()), None);
            b.shared = true;
            b
        };
        assert_eq!(build("cargo test").shared_key(), None, "nothing built yet");
        super::super::clean::units::note_builds(&folder, &["dev".into()]).unwrap();
        assert!(build("cargo test").shared_key().is_some(), "the same kind is warm");
        assert_eq!(build("cargo test --release").shared_key(), None, "another profile is a fresh build");
        assert_eq!(build("cargo test --features x").shared_key(), None, "another feature set is a fresh build");
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// The worktree a command builds follows its `cd`s; loom can't name one for a variable, a manifest elsewhere or
    /// Cargo calls in two worktrees.
    #[test]
    fn a_runs_sources_are_where_its_cargo_runs() {
        let base = std::env::temp_dir().join(format!("loom-heavy-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for w in ["a", "b"] {
            std::fs::create_dir_all(base.join(w).join("sub")).unwrap();
            let ok = std::process::Command::new("git").args(["init", "-q"]).current_dir(base.join(w)).status().unwrap();
            assert!(ok.success());
        }
        let real = |w: &str| std::fs::canonicalize(base.join(w)).unwrap();
        let main = base.join("a");
        let tree = |s: &str| source_tree(&sh(s), &main, Some("/loom/wt"));
        assert_eq!(source_tree(&argv("cargo test"), &main, Some("/loom/wt")), Some(PathBuf::from("/loom/wt")));
        assert_eq!(tree(&format!("cd {} && cargo test", base.join("b/sub").display())), Some(real("b")));
        assert_eq!(tree("cd ../b && cargo test"), Some(real("b")));
        assert_eq!(tree("cd $W && cargo test"), None, "a variable");
        assert_eq!(tree("cargo test --manifest-path ../b/Cargo.toml"), None);
        assert_eq!(tree("cargo test && cd ../b && cargo test"), None, "two worktrees");
        assert_eq!(tree("make test"), None, "no Cargo call loom sees");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// One run at a time holds a target folder, whatever worktree either names; reclaim sees it held.
    #[test]
    fn a_target_is_held_by_one_run_at_a_time() {
        let target = std::env::temp_dir().join(format!("loom-heavy-in-use-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        assert!(!target_in_use(&target), "never held");
        let hold = hold_target(&target, "/w/a (pid 1)").unwrap();
        assert!(hold.is_some());
        assert!(target_in_use(&target), "held by a run");
        let second = hold_target(&target, "/w/a (pid 2)").unwrap_err();
        assert!(second.contains("in use by a heavy run of /w/a (pid 1)"), "the same worktree waits too: {second}");
        drop(hold);
        // A test elsewhere in this process may fork meanwhile: its child holds the lock until it execs.
        let started = std::time::Instant::now();
        let next = loop {
            match hold_target(&target, "/w/b (pid 3)") {
                Err(_) if started.elapsed() < std::time::Duration::from_secs(5) => std::thread::yield_now(),
                taken => break taken,
            }
        };
        assert!(next.unwrap().is_some(), "free once the first ends");
        let _ = std::fs::remove_dir_all(&target);
    }

    /// A nested run goes only on the holder's own descriptor of the folder's lock: a marker naming another folder, a
    /// closed descriptor, or another open of the lock file is no hold.
    #[cfg(unix)]
    #[test]
    fn a_hold_is_inherited_only_through_the_holders_descriptor() {
        use std::os::fd::AsRawFd;
        let target = std::env::temp_dir().join(format!("loom-heavy-inherit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&target);
        let hold = hold_target(&target, "/w/a (pid 1)").unwrap().unwrap();
        let canon = std::fs::canonicalize(&target).unwrap();
        let (marker, _) = hold.inherit().unwrap();
        assert!(inherited_from(&marker, &canon), "the holder's descriptor: {marker}");
        assert!(!inherited_from(&marker, Path::new("/elsewhere")), "another folder");
        let other = std::fs::File::open(canon.join(TARGET_LOCK)).unwrap();
        assert!(!inherited_from(&format!("{} {}", other.as_raw_fd(), canon.display()), &canon), "another open of the file");
        assert!(!inherited_from(&format!("987654 {}", canon.display()), &canon), "a closed descriptor");
        let elsewhere = target.with_file_name(format!("loom-heavy-inherit-other-{}", std::process::id()));
        let other_hold = hold_target(&elsewhere, "/w/b (pid 2)").unwrap().unwrap();
        let (other_marker, _) = other_hold.inherit().unwrap();
        assert!(!inherited_from(&other_marker, &canon), "a hold of another folder's lock");
        drop(other_hold);
        let _ = std::fs::remove_dir_all(&elsewhere);
        drop(hold);
        let _ = std::fs::remove_dir_all(&target);
    }

    /// Two waiters that both saw room can't both take it. The decision and the reservation of the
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
        // One measured run of repo k: 3 GB of disk, 1 GB of memory.
        db.write(|tx| {
            let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
            let claim = lock::Claim { domain: "heavy", ttl: std::time::Duration::from_secs(60), pid: 9, host: "h", command: "cargo test" };
            lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
            let usage = crate::domain::build_cost::Sample { repo: "k".into(), disk_peak: 3 * GB, memory_peak: GB, ..Default::default() };
            lock::release(tx, &ctx, "heavy", 9, "h", Some(0), Some(serde_json::to_value(usage).unwrap()))
        })
        .unwrap();
        let price = Price { repo: "k".into(), shared: None };
        let dead = BTreeSet::new();
        let decide = |db: &mut crate::store::Db, pid: i64, dead: &BTreeSet<(i64, String)>| {
            db.write(|tx| {
                let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
                let claim = lock::Claim { domain: "heavy", ttl: std::time::Duration::from_secs(600), pid, host: "h", command: "cargo test" };
                lock::acquire_in_turn(tx, &ctx, &claim, 0, &|_| true)?.expect("a slot");
                let rss = BTreeMap::new();
                let d = Decide { facts: &facts, guard: &guard, rss: &rss, dead, price: &price, pid, host: "h" };
                decide_and_reserve(tx, now, &d)
            })
            .unwrap()
        };
        let first = decide(&mut db, 1, &dead);
        assert!(first.ok, "12 GB less 3 leaves 9 over the floor: {first:?}");
        let second = decide(&mut db, 2, &dead);
        assert!(!second.ok, "12 GB less 3 and 3 leaves 6 under the floor; the first run's reservation counts: {second:?}");
        assert!(second.why.contains("less 6 GB for builds leaves 6 GB"), "{}", second.why);
        let reserved = db.read(|r| heavy::running(r, now, "h", &|_| true)).unwrap();
        assert_eq!(reserved.iter().map(|r| (r.pid, r.child_pid)).collect::<Vec<_>>(), vec![(1, 0)], "reserved before it started");
        // The refused run gives its slot back, as `hold` does.
        db.write(|tx| {
            let ctx = caller.resolve(&*tx, &cfg, now, Source::Cli)?;
            lock::release(tx, &ctx, "heavy", 2, "h", None, None)
        })
        .unwrap();
        // Once run 1's loom and command are gone, its reservation stops counting at once.
        let gone: BTreeSet<(i64, String)> = [(1, "h".to_string())].into();
        let third = decide(&mut db, 2, &gone);
        assert!(third.ok, "the dead run's 3 GB are free again: {third:?}");
        let left = db.read(|r| heavy::running(r, now, "h", &|_| true)).unwrap();
        assert_eq!(left.iter().map(|r| r.pid).collect::<Vec<_>>(), vec![2], "and its record is swept");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The ledger is written for a repo whose Cargo workspace is not at the git root, as loom's own is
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
        let noted = || super::super::clean::units::built_before(&std::fs::canonicalize(&target).unwrap(), &worktree);
        assert!(!noted());
        build.note_units(std::time::SystemTime::UNIX_EPOCH, None);
        assert!(!noted(), "a run that didn't hold the folder notes nothing");
        let held = build.turn_folder();
        build.note_units(std::time::SystemTime::UNIX_EPOCH, held.as_deref());
        let ledger = super::super::clean::units::ledger(&std::fs::canonicalize(&target).unwrap());
        assert_eq!(
            ledger.get(&("debug".to_string(), "nested_crate-0123456789abcdef".to_string())),
            Some(&BTreeSet::from([worktree.clone()])),
            "{ledger:?}"
        );
        assert!(noted(), "its next build is warm");
        let _ = std::fs::remove_dir_all(root);
    }
}
