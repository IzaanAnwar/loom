//! Whether git could merge a proposed file with another branch's version of it: the three-way merge `git merge-file`
//! makes of the proposed text, the rival's text and their merge base's, the merge a later rebase or PR merge does
//! for that file. Anything git can't read (a commit the clone lacks, no common history, a file that isn't text) is
//! unknown, never a conflict.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::gh::cmd::{GIT_DEADLINE, git};

/// Where the rival's version of the file is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Version {
    /// A commit: its tree's file.
    Head(String),
    /// A worktree on disk: its file as it is now, uncommitted edits included, over the worktree's HEAD.
    Worktree(PathBuf),
}

/// Whether `proposed` (the file at `path` in the worktree `dir`, as the edit would leave it) conflicts with the
/// rival's version: `Some(true)` on a conflict, `Some(false)` when git merges both or the rival leaves the file as
/// their merge base has it, `None` when git can't tell.
pub fn conflicts(dir: &Path, path: &str, proposed: &str, theirs: &Version) -> Option<bool> {
    let their_head = match theirs {
        Version::Head(sha) => sha.clone(),
        Version::Worktree(d) => text(d, &["rev-parse", "HEAD"])?.trim().to_string(),
    };
    text(dir, &["cat-file", "-e", &format!("{their_head}^{{commit}}")])?;
    let base = text(dir, &["merge-base", "HEAD", &their_head])?.trim().to_string();
    let base_text = file_at(dir, &base, path)?;
    let their_text = match theirs {
        Version::Head(sha) => file_at(dir, sha, path)?,
        Version::Worktree(d) => match std::fs::read(d.join(path)) {
            Ok(bytes) => String::from_utf8(bytes).ok()?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return None,
        },
    };
    if their_text == base_text || their_text == proposed {
        return Some(false);
    }
    merge_file(dir, proposed, &base_text, &their_text)
}

/// The file at `path` in commit `rev`; empty when the commit has no such file (added on one side only).
fn file_at(dir: &Path, rev: &str, path: &str) -> Option<String> {
    let listed = text(dir, &["ls-tree", "--name-only", rev, "--", path])?;
    if listed.trim().is_empty() {
        return Some(String::new());
    }
    text(dir, &["show", &format!("{rev}:{path}")])
}

/// `git merge-file` on the three texts: its exit code is the number of conflicts (0 a clean merge), and a negative
/// one (255 as a status) an error.
fn merge_file(dir: &Path, ours: &str, base: &str, theirs: &str) -> Option<bool> {
    let scratch = Scratch::new()?;
    let [o, b, t] = ["ours", "base", "theirs"].map(|n| scratch.0.join(n));
    for (p, body) in [(&o, ours), (&b, base), (&t, theirs)] {
        std::fs::write(p, body).ok()?;
    }
    let args = ["merge-file", "-p", "--quiet", o.to_str()?, b.to_str()?, t.to_str()?];
    let out = git(dir, &args, GIT_DEADLINE).ok()?;
    match out.status.code()? {
        0 => Some(false),
        1..=127 => Some(true),
        _ => None,
    }
}

/// A private folder for the three texts (source the edit is about to write), removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Option<Scratch> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("loom-claim-{}-{n}", std::process::id()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&dir).ok()?;
        Some(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// git's stdout when it succeeds, as text.
fn text(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git(dir, args, GIT_DEADLINE).ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()
}
