//! The Cargo folder a repo's worktrees share. Heavy runs of one folder already take turns, so a folder per worktree
//! bought no isolation: only copies of the same compiled dependencies (5 to 7 GB each) and the time to build them
//! again. One folder per repo and toolchain keeps one copy; builds into it run with `CARGO_INCREMENTAL=0`, since a
//! compiler cache per worktree and configuration only piles up there.

use std::path::{Path, PathBuf};

/// `scheduler.target_root` as a folder: `~/` expanded; empty is off.
pub fn root(setting: &str) -> Option<PathBuf> {
    let setting = setting.trim();
    if setting.is_empty() {
        return None;
    }
    Some(match setting.strip_prefix("~/") {
        Some(rest) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(rest),
        None => PathBuf::from(setting),
    })
}

/// `<root>/<repo>-<id>-<toolchain>` for the repo `dir` is in: the main clone's name, a short id of its git folder (two
/// clones named alike never share), and the toolchain Cargo runs there (artifacts of another rustc are never reused,
/// so each toolchain's folder can go whole once it is no longer used).
pub fn folder(root: &Path, dir: &Path) -> Option<PathBuf> {
    let common = super::heavy::git_common_dir(dir)?;
    let name = super::heavy::repo_name(dir)?;
    let id = format!("{:08x}", fnv(common.to_string_lossy().as_bytes()) as u32);
    Some(root.join(format!("{name}-{id}-{}", toolchain(dir))))
}

/// The toolchain Cargo would build with in `dir`: the release and commit of the `rustc` beside the first `cargo` on
/// PATH (rustup's proxy reads the folder's toolchain file), else of `rustc` on PATH; `rust` when neither answers.
pub fn toolchain(dir: &Path) -> String {
    let beside = std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join("cargo")).find(|c| c.is_file()))
        .and_then(|c| c.parent().map(|d| d.join("rustc")))
        .filter(|r| r.is_file());
    let rustc = beside.unwrap_or_else(|| PathBuf::from("rustc"));
    let out = std::process::Command::new(rustc)
        .arg("-vV")
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => toolchain_of(&String::from_utf8_lossy(&o.stdout)),
        _ => "rust".into(),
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

/// Whether a folder the caller gave is shared by worktrees: it is outside `worktree`, or another worktree's run built
/// into it (`clean::note_builder`).
pub fn given_is_shared(target: &Path, worktree: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (target, worktree) = (real(target), real(worktree));
    !target.starts_with(&worktree) || super::clean::builders(&target).iter().any(|w| real(w) != worktree)
}

/// FNV-1a: a short id that stays the same across builds and Rust versions.
fn fnv(bytes: &[u8]) -> u64 {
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
            git(r, &["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "--allow-empty", "-m", "x"]);
        }
        git(&a, &["worktree", "add", "-q", "-b", "feature", base.join("wt").to_str().unwrap()]);
        let root = Path::new("/r");
        let main = folder(root, &a).unwrap();
        assert_eq!(folder(root, &base.join("wt")), Some(main.clone()), "a worktree shares its repo's folder");
        assert_ne!(folder(root, &b), Some(main.clone()), "another clone named alike gets its own");
        assert!(main.file_name().unwrap().to_string_lossy().starts_with("repo-"), "{main:?}");
        assert_eq!(main.parent(), Some(root));
        let _ = std::fs::remove_dir_all(&base);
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
