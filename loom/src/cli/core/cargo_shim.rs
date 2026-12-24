//! `cargo` inside a heavy run that builds in a shared Cargo folder. The run puts a folder first on its command's PATH
//! whose `cargo` is loom; each Cargo call the command makes, however it got there (a variable, a script, an alias),
//! starts here. Loom reads the folder the call really builds from, hands the folder's profiles to that worktree, and
//! then runs the real Cargo in place of itself.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::clean::units;

/// The name loom answers to as Cargo.
const NAME: &str = "cargo";
/// A file the shim leaves in its folder, so the run knows a Cargo call went through it.
const CALLED: &str = "called";
/// The folder of per-profile locks Cargo calls hold in a shared folder for as long as they run.
const CALLS: &str = ".loom-calls";

/// The folder put first on a shared run's PATH; removed when the run ends.
pub struct Shim {
    dir: PathBuf,
}

impl Shim {
    /// Makes this run's folder: `cargo` in it links to this loom.
    pub fn install() -> std::io::Result<Shim> {
        let dir = std::env::temp_dir().join(format!("loom-cargo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        let shim = Shim { dir };
        let me = std::fs::canonicalize(std::env::current_exe()?)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(me, shim.dir.join(NAME))?;
        #[cfg(not(unix))]
        {
            let _ = me;
            return Err(std::io::Error::other("a Cargo shim needs Unix"));
        }
        Ok(shim)
    }

    /// PATH for the command: this folder, then loom's own PATH.
    pub fn path(&self) -> OsString {
        let rest = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(self.dir.clone()).chain(std::env::split_paths(&rest));
        std::env::join_paths(dirs).unwrap_or(rest)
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
    let me = std::env::current_exe().and_then(std::fs::canonicalize).ok()?;
    let mut shims = Vec::new();
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        let cand = dir.join(NAME);
        if !cand.is_file() {
            continue;
        }
        if std::fs::canonicalize(&cand).is_ok_and(|c| c == me) {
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
}
