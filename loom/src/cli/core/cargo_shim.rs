//! `cargo` inside a heavy run that builds in a shared Cargo folder. The run puts a folder first on its command's PATH
//! whose `cargo` is loom; each Cargo call the command makes, however it got there (a variable, a script, an alias),
//! starts here. Loom reads the folder the call really builds from, hands the folder's profiles to that worktree, and
//! then runs the real Cargo in place of itself.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use super::clean::units;

/// The name loom answers to as Cargo.
const NAME: &str = "cargo";
/// A file the shim leaves in its folder, so the run knows a Cargo call went through it.
const CALLED: &str = "called";
/// The file that marks a folder as a run's shim, whichever loom put it there.
const MARK: &str = ".loom-cargo-shim";
/// A shim folder's name in the temp folder, before its loom's pid.
#[cfg(unix)]
const PREFIX: &str = "loom-cargo-";
/// The folder of per-profile locks Cargo calls hold in a shared folder for as long as they run.
const CALLS: &str = ".loom-calls";

/// The folder put first on a shared run's PATH; removed when the run ends.
pub struct Shim {
    dir: PathBuf,
}

impl Shim {
    /// Makes this run's folder: `cargo` in it links to this loom, beside the shim's mark.
    pub fn install() -> std::io::Result<Shim> {
        #[cfg(not(unix))]
        return Err(std::io::Error::other("a Cargo shim needs Unix"));
        #[cfg(unix)]
        {
            let tmp = std::env::temp_dir();
            sweep(&tmp);
            let dir = tmp.join(format!("{PREFIX}{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir)?;
            let shim = Shim { dir };
            std::fs::write(shim.dir.join(MARK), "")?;
            let me = std::fs::canonicalize(std::env::current_exe()?)?;
            std::os::unix::fs::symlink(me, shim.dir.join(NAME))?;
            Ok(shim)
        }
    }

    /// PATH for the command: this folder, then loom's own PATH without any other run's shim.
    pub fn path(&self) -> OsString {
        path_with(&self.dir, &std::env::var_os("PATH").unwrap_or_default())
    }

    /// Whether any Cargo call of the run went through the shim.
    pub fn called(&self) -> bool {
        self.dir.join(CALLED).exists()
    }
}

impl Drop for Shim {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `first`, then `rest` without its shim folders, so a command's PATH holds one shim at most.
fn path_with(first: &Path, rest: &OsStr) -> OsString {
    let others = std::env::split_paths(rest).filter(|d| !is_shim(d));
    let dirs = std::iter::once(first.to_path_buf()).chain(others);
    std::env::join_paths(dirs).unwrap_or_else(|_| rest.to_os_string())
}

/// Whether a run's shim put `dir` on PATH.
fn is_shim(dir: &Path) -> bool {
    dir.join(MARK).is_file()
}

/// Removes the shim folders of looms that are gone: a killed run never removes its own.
#[cfg(unix)]
fn sweep(tmp: &Path) {
    let Ok(entries) = std::fs::read_dir(tmp) else { return };
    for e in entries.flatten() {
        let name = e.file_name();
        let pid = name.to_str().and_then(|n| n.strip_prefix(PREFIX)).and_then(|p| p.parse::<i64>().ok());
        if pid.is_some_and(|p| !super::lock::pid_alive(p)) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Whether this process was started as `cargo`, through a run's shim.
pub fn invoked_as_cargo() -> bool {
    std::env::args_os().next().is_some_and(|a| Path::new(&a).file_name().is_some_and(|n| n == NAME))
}

/// Runs as Cargo: hands the shared folder to the call's worktree, then becomes the real Cargo. Returns only when the
/// call is refused (3) or the real Cargo can't start (127).
pub fn run() -> i32 {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let Some((real, shims)) = real_cargo() else {
        crate::errln!("loom: no Cargo on PATH after loom's own");
        return 127;
    };
    for dir in shims {
        let _ = std::fs::write(dir.join(CALLED), "");
    }
    let words: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let here = std::env::current_dir().unwrap_or_default();
    let locks = match prepare(&words, &here) {
        Ok(l) => l,
        Err(why) => {
            crate::errln!("loom: {why}");
            return 3;
        }
    };
    let mut cmd = std::process::Command::new(&real);
    cmd.args(&args);
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        for f in &locks {
            crate::sys::inherit_fd(&mut cmd, f.as_raw_fd());
        }
        let e = cmd.exec();
        crate::errln!("loom: cannot run {}: {e}", real.display());
        127
    }
    #[cfg(not(unix))]
    {
        let _ = locks;
        match cmd.status() {
            Ok(s) => s.code().unwrap_or(1),
            Err(e) => {
                crate::errln!("loom: cannot run {}: {e}", real.display());
                127
            }
        }
    }
}

/// The first `cargo` on PATH that is not loom, and the PATH folders whose `cargo` is loom.
fn real_cargo() -> Option<(PathBuf, Vec<PathBuf>)> {
    let me = std::env::current_exe().and_then(std::fs::canonicalize).ok();
    find_cargo(&std::env::var_os("PATH")?, me.as_deref())
}

/// The first executable `cargo` in `path` outside a shim folder, and the shim folders before it. A shim folder has the
/// mark, whichever loom made it, or its `cargo` is `me`.
fn find_cargo(path: &OsStr, me: Option<&Path>) -> Option<(PathBuf, Vec<PathBuf>)> {
    let mut shims = Vec::new();
    for dir in std::env::split_paths(path) {
        let cand = dir.join(crate::sys::exe_name(NAME));
        if !crate::sys::executable(&cand) {
            continue;
        }
        let is_me = me.is_some_and(|m| std::fs::canonicalize(&cand).is_ok_and(|c| c == m));
        if is_shim(&dir) || is_me {
            shims.push(dir);
            continue;
        }
        return Some((cand, shims));
    }
    None
}

/// Takes the call's turn in its run's shared folder: the profile locks it keeps while it runs, handing each profile
/// last built from another worktree to this one. Nothing for a call outside a held shared folder or one that builds
/// nothing. Refused while another Cargo call of the run builds another worktree in a profile this one needs.
fn prepare(words: &[String], here: &Path) -> Result<Vec<std::fs::File>, String> {
    let Some(folder) = std::env::var_os("CARGO_TARGET_DIR").and_then(|t| std::fs::canonicalize(t).ok()) else {
        return Ok(Vec::new());
    };
    let own_folder = words.iter().take_while(|w| *w != "--").any(|w| w.starts_with("--target-dir"));
    if own_folder || !super::heavy::inherited(&folder) {
        return Ok(Vec::new());
    }
    let Some(sub) = subcommand(words) else { return Ok(Vec::new()) };
    if super::heavy::BUILDS_NOTHING.contains(&sub) {
        return Ok(Vec::new());
    }
    let mut argv = vec![NAME.to_string()];
    argv.extend(words.iter().cloned());
    let kinds = super::heavy::kinds_in(&argv, &[]);
    let profiles: Option<Vec<String>> = (!kinds.every_profile).then(|| {
        let mut dirs: Vec<String> = kinds.builds.iter().flat_map(|k| super::heavy::profile_dirs(k)).collect();
        dirs.dedup();
        dirs
    });
    let tree = tree_of(words, here).map(|t| t.display().to_string());
    let plan = units::plan(&folder, tree.as_deref(), profiles.as_deref());
    let mut locks = Vec::new();
    for p in &plan.run {
        let f = call_lock(&folder, p).map_err(|e| format!("loom can't hand {} to this call: {e}", folder.display()))?;
        f.lock_shared().map_err(|e| format!("loom can't lock {}: {e}", folder.display()))?;
        locks.push((p.clone(), f));
    }
    if plan.stale.is_empty() {
        return Ok(locks.into_iter().map(|(_, f)| f).collect());
    }
    for (p, f) in locks.iter().filter(|(p, _)| plan.stale.contains(p)) {
        if f.try_lock().is_err() {
            let last = units::last_sources(&folder).get(p).cloned().unwrap_or_else(|| "another worktree".into());
            return Err(format!(
                "a Cargo call of this run still builds {last} in {}; this call builds {}. Run one worktree's Cargo \
                 calls at a time, or each worktree under its own `loom lock run heavy`",
                folder.join(p).display(),
                tree.as_deref().unwrap_or("sources loom can't name")
            ));
        }
    }
    let gate = call_lock(&folder, ".gate").and_then(|g| g.lock().map(|_| g));
    let handed = gate.and_then(|_gate| {
        if units::has_units(&folder, &plan.stale) {
            let crates = tree.as_deref().map(|t| units::workspace_crates(Path::new(t), here)).unwrap_or_default();
            units::note_crates(&folder, &crates)?;
        }
        units::hand_over(&folder, tree.as_deref(), profiles.as_deref())
    });
    let (from, n) = handed.map_err(|e| format!("loom can't hand {} to this call: {e}", folder.display()))?;
    if n > 0 {
        let from = if from.is_empty() { "sources loom can't name".to_string() } else { from.join(", ") };
        crate::errln!(
            "loom: {} was last built from {from}; its {n} workspace builds are built again from this call's sources",
            folder.display()
        );
    }
    for (_, f) in &locks {
        f.lock_shared().map_err(|e| format!("loom can't lock {}: {e}", folder.display()))?;
    }
    Ok(locks.into_iter().map(|(_, f)| f).collect())
}

/// Cargo's subcommand: its first word that is no flag or a global flag's value; `+toolchain` aside.
fn subcommand(words: &[String]) -> Option<&str> {
    let mut it = words.iter().skip_while(|w| w.starts_with('+'));
    while let Some(w) = it.next() {
        if w == "--" {
            return None;
        }
        if super::heavy::GLOBAL_VALUES.contains(&w.as_str()) {
            it.next();
        } else if !w.starts_with('-') {
            return Some(w);
        }
    }
    None
}

/// The worktree a Cargo call builds, found as Cargo finds its manifest: `--manifest-path`, else the nearest
/// `Cargo.toml` up from `-C` or the call's folder; then the git worktree holding it (the folder with `.git`), else
/// the manifest's folder. None when there is no manifest.
fn tree_of(words: &[String], here: &Path) -> Option<PathBuf> {
    let mut dir = here.to_path_buf();
    let mut manifest = None;
    let mut it = words.iter().take_while(|w| *w != "--");
    while let Some(w) = it.next() {
        if w == "-C" {
            dir = here.join(it.next()?);
        } else if let Some(d) = w.strip_prefix("-C").filter(|d| !d.is_empty()) {
            dir = here.join(d);
        } else if w == "--manifest-path" {
            manifest = it.next().cloned();
        } else if let Some(m) = w.strip_prefix("--manifest-path=") {
            manifest = Some(m.to_string());
        }
    }
    let manifest = match manifest {
        Some(m) => dir.join(m),
        None => dir.ancestors().map(|d| d.join("Cargo.toml")).find(|m| m.is_file())?,
    };
    let crate_dir = std::fs::canonicalize(manifest.parent()?).ok()?;
    let tree = crate_dir.ancestors().find(|d| d.join(".git").exists()).unwrap_or(&crate_dir);
    Some(tree.to_path_buf())
}

/// A profile's call lock in `folder`.
fn call_lock(folder: &Path, profile: &str) -> std::io::Result<std::fs::File> {
    let dir = folder.join(CALLS);
    std::fs::create_dir_all(&dir)?;
    let name = profile.replace('/', "%");
    std::fs::File::options().read(true).write(true).create(true).truncate(false).open(dir.join(name))
}

/// Drops a folder's call locks, when a hold is taken over: what still holds the old ones holds nothing new.
pub fn forget_calls(folder: &Path) {
    let _ = std::fs::remove_dir_all(folder.join(CALLS));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// Cargo's subcommand skips `+toolchain` and the global flags' values.
    #[test]
    fn the_subcommand_is_cargos_first_plain_word() {
        assert_eq!(subcommand(&words("test --release")), Some("test"));
        assert_eq!(subcommand(&words("+nightly -C sub --config a=b t")), Some("t"));
        assert_eq!(subcommand(&words("--version")), None);
        assert_eq!(subcommand(&words("-- test")), None);
    }

    /// A call builds the worktree that holds the manifest Cargo would find: `--manifest-path`, else the nearest
    /// `Cargo.toml` up from `-C` or its folder.
    #[test]
    fn a_call_builds_the_worktree_of_its_manifest() {
        let base = std::env::temp_dir().join(format!("loom-shim-tree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for w in ["a", "b"] {
            std::fs::create_dir_all(base.join(w).join("crate/src")).unwrap();
            std::fs::create_dir_all(base.join(w).join(".git")).unwrap();
            std::fs::write(base.join(w).join("crate/Cargo.toml"), "").unwrap();
        }
        let real = |w: &str| std::fs::canonicalize(base.join(w)).unwrap();
        let a = base.join("a/crate/src");
        assert_eq!(tree_of(&words("test"), &a), Some(real("a")));
        assert_eq!(tree_of(&words("test --manifest-path ../../../b/crate/Cargo.toml"), &a), Some(real("b")));
        assert_eq!(tree_of(&words("test --manifest-path=../../../b/crate/Cargo.toml"), &a), Some(real("b")));
        assert_eq!(tree_of(&words("-C ../../../b/crate test"), &a), Some(real("b")));
        assert_eq!(tree_of(&words("test -- --manifest-path ../../../b/crate/Cargo.toml"), &a), Some(real("a")));
        assert_eq!(tree_of(&words("test"), &base), None, "no manifest");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Two runs' shims linking to two different looms never take each other for Cargo: the real one is found past
    /// every marked folder and any `cargo` that is not executable.
    #[cfg(unix)]
    #[test]
    fn two_looms_shims_resolve_the_real_cargo() {
        use std::os::unix::fs::PermissionsExt;
        let base = std::env::temp_dir().join(format!("loom-shim-twins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let exe = |path: &Path, mode: u32| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        for (shim, loom) in [("s1", "l1/loom"), ("s2", "l2/loom")] {
            exe(&base.join(loom), 0o755);
            std::fs::create_dir_all(base.join(shim)).unwrap();
            std::fs::write(base.join(shim).join(MARK), "").unwrap();
            std::os::unix::fs::symlink(base.join(loom), base.join(shim).join(NAME)).unwrap();
        }
        exe(&base.join("n/cargo"), 0o644);
        exe(&base.join("r/cargo"), 0o755);
        let path = std::env::join_paths(["s2", "s1", "n", "r"].map(|d| base.join(d))).unwrap();
        let me = std::fs::canonicalize(base.join("l1/loom")).unwrap();
        for me in [Some(me.as_path()), None] {
            let (real, shims) = find_cargo(&path, me).unwrap();
            assert_eq!(real, base.join("r/cargo"), "{me:?}");
            assert_eq!(shims, [base.join("s2"), base.join("s1")]);
        }
        let others = std::env::join_paths([base.join("s2"), base.join("r")]).unwrap();
        let joined = std::env::join_paths([base.join("s1"), base.join("r")]).unwrap();
        assert_eq!(path_with(&base.join("s1"), &others), joined, "one shim on a command's PATH");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A shim folder whose loom is gone is removed; a live loom's stays.
    #[cfg(unix)]
    #[test]
    fn a_gone_looms_shim_folder_is_swept() {
        let base = std::env::temp_dir().join(format!("loom-shim-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mut child = std::process::Command::new("true").spawn().unwrap();
        let gone = child.id();
        child.wait().unwrap();
        let (dead, live) = (base.join(format!("{PREFIX}{gone}")), base.join(format!("{PREFIX}{}", std::process::id())));
        for d in [&dead, &live] {
            std::fs::create_dir_all(d).unwrap();
        }
        sweep(&base);
        assert!(!dead.exists() && live.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
