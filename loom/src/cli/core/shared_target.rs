//! The Cargo folder a repo's worktrees share, once the owner sets `scheduler.target_root`. Heavy runs of one folder
//! take turns, so a folder per worktree buys no isolation: only copies of the same compiled dependencies and the time
//! to build them again. One folder per repo and toolchain keeps one copy; builds into it run with
//! `CARGO_INCREMENTAL=0`, since a compiler cache per worktree and configuration only piles up there.

use std::path::{Path, PathBuf};

/// `scheduler.target_root` as a folder; None when it is empty (off). `cache` is the user's cache folder
/// (`~/Library/Caches` on macOS, `%LOCALAPPDATA%` on Windows, else `$XDG_CACHE_HOME` or `~/.cache`) plus
/// `loom/cargo`; `~/` needs a home. A relative root would put a folder in every worktree, so it is refused.
pub fn root(setting: &str) -> std::result::Result<Option<PathBuf>, String> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let home = || var("HOME").or_else(|| if cfg!(windows) { var("USERPROFILE") } else { None });
    let setting = setting.trim();
    let no_home = || format!("scheduler.target_root `{setting}` needs a home folder, and HOME is not set");
    let path = match setting {
        "" => return Ok(None),
        "cache" => {
            let cache = if cfg!(target_os = "macos") {
                home().map(|h| h.join("Library/Caches"))
            } else if cfg!(windows) {
                var("LOCALAPPDATA")
            } else {
                var("XDG_CACHE_HOME").filter(|p| p.is_absolute()).or_else(|| home().map(|h| h.join(".cache")))
            };
            cache.ok_or_else(no_home)?.join("loom").join("cargo")
        }
        s => match s.strip_prefix("~/") {
            Some(rest) => home().ok_or_else(no_home)?.join(rest),
            None => PathBuf::from(s),
        },
    };
    if !path.is_absolute() {
        return Err(format!(
            "scheduler.target_root `{setting}` is a relative path; give an absolute one, `~/…` or `cache`"
        ));
    }
    Ok(Some(path))
}

/// Inside a shared folder loom made: the folder's own name. Only a folder with it is ever removed whole; anything else
/// under the root (the user's, a main clone's build, one made before) is never loom's to delete.
const MARKER: &str = ".loom-target";

/// Makes `folder` as one of loom's shared folders, marked as loom's, unless something is there already: only the
/// call that made the folder marks it, so a folder loom didn't make stays unmarked.
pub fn create(folder: &Path) -> std::io::Result<()> {
    if let Some(parent) = folder.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match std::fs::create_dir(folder) {
        Ok(()) => std::fs::write(folder.join(MARKER), name_of(folder)),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether loom made `folder` (`create`) under `root`: it is right under the root, its marker names it, and its name
/// is a shared folder's, `<repo>-<8 hex>-<toolchain>`.
pub fn ours(folder: &Path, root: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).ok();
    if root.as_os_str().is_empty() || folder.parent().and_then(canon).is_none_or(|p| Some(p) != canon(root)) {
        return false;
    }
    let name = name_of(folder);
    let parts: Vec<&str> = name.split('-').collect();
    let hex = |s: &&str| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let shaped = parts.len() >= 3 && parts[1..parts.len() - 1].iter().any(hex);
    shaped && std::fs::read_to_string(folder.join(MARKER)).is_ok_and(|m| m == name)
}

fn name_of(folder: &Path) -> String {
    folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `<root>/<repo>-<id>-<toolchain>` for the repo `dir` is in: the main clone's name, a short id of its git folder (two
/// clones named alike never share), and the toolchain Cargo runs there (artifacts of another rustc are never reused,
/// so each toolchain's folder can go whole once it is no longer used).
pub fn folder(root: &Path, dir: &Path, kinds: &super::heavy::Kinds) -> Option<PathBuf> {
    let common = super::heavy::git_common_dir(dir)?;
    let name = super::heavy::repo_name(dir)?;
    let id = format!("{:08x}", fnv(common.to_string_lossy().as_bytes()) as u32);
    Some(root.join(format!("{name}-{id}-{}", toolchain(dir, kinds))))
}

/// The toolchain the command's Cargo would build with in `dir`: the release and commit of the `rustc` beside the first
/// `cargo` on PATH (rustup's proxy reads the folder's toolchain file), else of `rustc` on PATH, asked with the
/// toolchain the command picks (`cargo +X`, `RUSTUP_TOOLCHAIN=X`); that name when rustc can't answer for it, else
/// `rust`.
pub fn toolchain(dir: &Path, kinds: &super::heavy::Kinds) -> String {
    let beside = std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join("cargo")).find(|c| c.is_file()))
        .and_then(|c| c.parent().map(|d| d.join("rustc")))
        .filter(|r| r.is_file());
    let mut rustc = std::process::Command::new(beside.unwrap_or_else(|| PathBuf::from("rustc")));
    if let Some(plus) = &kinds.plus {
        rustc.arg(format!("+{plus}"));
    }
    if let Some(t) = &kinds.rustup_toolchain {
        rustc.env("RUSTUP_TOOLCHAIN", t);
    }
    let out = rustc
        .arg("-vV")
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    let picked = kinds.plus.as_deref().or(kinds.rustup_toolchain.as_deref());
    match out {
        Ok(o) if o.status.success() => toolchain_of(&String::from_utf8_lossy(&o.stdout)),
        _ => match picked {
            Some(p)
                if !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) =>
            {
                p.into()
            }
            _ => "rust".into(),
        },
    }
}

/// `1.99.1-0123abcd` from `rustc -vV`.
fn toolchain_of(version: &str) -> String {
    let field = |name: &str| version.lines().find_map(|l| l.strip_prefix(name)).map(str::trim).unwrap_or_default();
    let (release, commit) = (field("release:"), field("commit-hash:"));
    let safe = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'));
    match (release, commit.get(..8)) {
        (r, Some(c)) if !r.is_empty() && safe(r) && safe(c) => format!("{r}-{c}"),
        (r, _) if !r.is_empty() && safe(r) => r.to_string(),
        _ => "rust".into(),
    }
}

/// The toolchains installed here, as folder names carry them: each of rustup's and the `rustc` on PATH. Empty when
/// none answers.
pub fn installed() -> std::collections::BTreeSet<String> {
    let home = std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".rustup")));
    let mut rustcs: Vec<PathBuf> = home
        .and_then(|h| std::fs::read_dir(h.join("toolchains")).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("bin").join("rustc"))
        .collect();
    rustcs.push(PathBuf::from("rustc"));
    let version = |rustc: &PathBuf| {
        let out = std::process::Command::new(rustc)
            .arg("-vV")
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())?;
        Some(toolchain_of(&String::from_utf8_lossy(&out.stdout))).filter(|t| t != "rust")
    };
    rustcs.iter().filter_map(version).collect()
}

/// The release-and-commit toolchain a shared folder's name ends with (`…-1.97.1-a1b2c3d4`), if it names one.
pub fn toolchain_in(name: &str) -> Option<&str> {
    let parts: Vec<&str> = name.split('-').collect();
    let hex = |s: &str| s.len() == 8 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let release = |s: &str| s.starts_with(|c: char| c.is_ascii_digit()) && s.contains('.');
    let n = parts.len();
    if n < 4 || !hex(parts[n - 1]) {
        return None;
    }
    // `1.99.0-nightly-…` and `1.99.0-beta.3-…` carry a channel between the release and the commit.
    let from = if release(parts[n - 2]) {
        n - 2
    } else if n >= 5 && release(parts[n - 3]) {
        n - 3
    } else {
        return None;
    };
    let at = parts[..from].iter().map(|p| p.len() + 1).sum::<usize>();
    Some(&name[at..])
}

/// Whether a folder the caller gave is shared by worktrees: it is outside `worktree`, or another worktree's run built
/// into it (`clean::note_builder`).
pub fn given_is_shared(target: &Path, worktree: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (target, worktree) = (real(target), real(worktree));
    !target.starts_with(&worktree) || super::clean::builders(&target).iter().any(|w| real(w) != worktree)
}

/// FNV-1a: a short id that stays the same across builds and Rust versions.
pub(crate) fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toolchain_is_named_by_its_release_and_commit() {
        let v = "rustc 1.99.1 (0123abcd4 2026-11-01)\nbinary: rustc\ncommit-hash: 0123abcd4567ef\nrelease: 1.99.1\n";
        assert_eq!(toolchain_of(v), "1.99.1-0123abcd");
        assert_eq!(toolchain_of("release: 1.99.1\ncommit-hash: unknown\n"), "1.99.1", "no commit to name");
        assert_eq!(toolchain_of("release: 1.99.1\n"), "1.99.1");
        assert_eq!(toolchain_of("release: ../x\n"), "rust", "never a path out of the root");
        assert_eq!(toolchain_of(""), "rust");
    }

    /// Every worktree of one repo gets the same folder; another clone of the same name gets its own.
    #[test]
    fn a_repos_worktrees_share_one_folder() {
        let base = std::env::temp_dir().join(format!("loom-shared-target-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git").args(args).current_dir(dir).output().unwrap().status.success();
            assert!(ok, "git {args:?}");
        };
        let (a, b) = (base.join("one/repo"), base.join("two/repo"));
        for r in [&a, &b] {
            std::fs::create_dir_all(r).unwrap();
            git(r, &["init", "-q", "-b", "main"]);
            git(
                r,
                &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"],
            );
        }
        git(&a, &["worktree", "add", "-q", "-b", "feature", base.join("wt").to_str().unwrap()]);
        let root = Path::new("/r");
        let k = Default::default();
        let main = folder(root, &a, &k).unwrap();
        assert_eq!(folder(root, &base.join("wt"), &k), Some(main.clone()), "a worktree shares its repo's folder");
        assert_ne!(folder(root, &b, &k), Some(main.clone()), "another clone named alike gets its own");
        assert!(main.file_name().unwrap().to_string_lossy().starts_with("repo-"), "{main:?}");
        assert_eq!(main.parent(), Some(root));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// loom marks a shared folder only when it makes it: a folder that was there, a copied marker, a name that is no
    /// shared folder's, or a marked folder outside the root is never loom's.
    #[test]
    fn only_a_folder_loom_made_is_marked_as_its_own() {
        let base = std::env::temp_dir().join(format!("loom-shared-marker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let made = base.join("acme-0a1b2c3d-1.97.1-a1b2c3d4");
        create(&made).unwrap();
        assert!(ours(&made, &base));
        create(&made).unwrap();
        assert!(ours(&made, &base), "made again: still loom's");
        let before = base.join("acme-1a1b2c3d-1.97.1-a1b2c3d4");
        std::fs::create_dir_all(&before).unwrap();
        create(&before).unwrap();
        assert!(!before.join(MARKER).exists() && !ours(&before, &base), "it was there before loom");
        std::fs::copy(made.join(MARKER), before.join(MARKER)).unwrap();
        assert!(!ours(&before, &base), "a marker naming another folder");
        let plain = base.join("Documents");
        create(&plain).unwrap();
        assert!(!ours(&plain, &base), "not a shared folder's name, even with a marker");
        let copy = base.join("elsewhere").join("acme-0a1b2c3d-1.97.1-a1b2c3d4");
        create(&copy).unwrap();
        assert!(!ours(&copy, &base) && ours(&copy, &base.join("elsewhere")), "only under its own root");
        assert!(!ours(&made, Path::new("")), "no root, nothing is loom's");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A folder name's toolchain is read back only when it is a release and commit; a repo or id never passes for one.
    #[test]
    fn a_folders_toolchain_is_read_from_its_name() {
        assert_eq!(toolchain_in("loom-0a1b2c3d-1.97.1-a1b2c3d4"), Some("1.97.1-a1b2c3d4"));
        assert_eq!(toolchain_in("my-app-0a1b2c3d-1.99.0-nightly-a1b2c3d4"), Some("1.99.0-nightly-a1b2c3d4"));
        assert_eq!(toolchain_in("loom-0a1b2c3d-rust"), None);
        assert_eq!(toolchain_in("loom-0a1b2c3d-1.97.1"), None, "no commit to check");
        assert_eq!(toolchain_in("0a1b2c3d-a1b2c3d4"), None);
    }

    /// `cache` is the user's cache folder; with no home a root is refused, never made relative.
    #[test]
    fn a_root_is_absolute_or_refused() {
        let setting = crate::domain::ops::settings::spec("scheduler.target_root").unwrap();
        assert_eq!(setting.fallback, "", "shared folders are opt-in: unset, nothing changes");
        assert_eq!(root(""), Ok(None));
        let abs = if cfg!(windows) { "C:/abs/x" } else { "/abs/x" };
        assert_eq!(root(abs), Ok(Some(PathBuf::from(abs))));
        assert!(root("rel/x").is_err_and(|e| e.contains("relative")), "a relative root");
        if let Ok(Some(c)) = root("cache") {
            assert!(c.is_absolute() && c.ends_with("loom/cargo"), "{c:?}");
        }
    }

    #[test]
    fn a_given_folder_outside_the_worktree_or_noted_by_another_is_shared() {
        let base = std::env::temp_dir().join(format!("loom-given-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (wt, other) = (base.join("wt"), base.join("other"));
        std::fs::create_dir_all(wt.join("target")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        assert!(!given_is_shared(&wt.join("target"), &wt), "the worktree's own target");
        assert!(given_is_shared(&base.join("shared"), &wt), "a folder outside the worktree");
        super::super::clean::note_builder(&wt.join("target"), &other.display().to_string()).unwrap();
        assert!(given_is_shared(&wt.join("target"), &wt), "another worktree built into it");
        let _ = std::fs::remove_dir_all(&base);
    }
}
