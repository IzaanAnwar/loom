//! A real clone with one worktree per branch, all cut from `main`, whose `src/app.rs` has 40 numbered lines: each
//! session edits in its own worktree, as builders do.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const FILE: &str = "src/app.rs";

pub struct Repo {
    root: PathBuf,
}

impl Repo {
    pub fn new(root: &Path) -> Repo {
        let repo = Repo { root: root.join("clone") };
        std::fs::create_dir_all(repo.root.join("src")).unwrap();
        git(&repo.root, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.root.join(FILE), numbered(|_| None)).unwrap();
        git(&repo.root, &["add", "."]);
        git(&repo.root, &["commit", "-q", "-m", "base"]);
        repo
    }

    /// A worktree on a new `branch` cut from `from`.
    pub fn branch(&self, branch: &str, from: &str) -> PathBuf {
        let dir = self.root.with_file_name(branch);
        git(&self.root, &["worktree", "add", "-q", "-b", branch, dir.to_str().unwrap(), from]);
        dir
    }
}

/// The file with line `n` rewritten as `text`.
pub fn with_line(dir: &Path, n: usize, text: &str) -> String {
    let now = std::fs::read_to_string(dir.join(FILE)).unwrap();
    now.lines().enumerate().map(|(i, l)| if i + 1 == n { format!("{text}\n") } else { format!("{l}\n") }).collect()
}

/// Writes `content` to the worktree's file, as an edit tool does.
pub fn write(dir: &Path, content: &str) {
    std::fs::write(dir.join(FILE), content).unwrap();
}

/// Commits the worktree's changes; the new head.
pub fn commit(dir: &Path, msg: &str) -> String {
    git(dir, &["commit", "-q", "-am", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn numbered(line: impl Fn(usize) -> Option<String>) -> String {
    (1..=40).map(|n| line(n).unwrap_or_else(|| format!("line {n}")) + "\n").collect()
}
