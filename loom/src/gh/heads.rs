//! A PR's commits in its local clone (`[gh] clones`), read with git the way `release` reads tags: which commits are
//! the PR's own, whether a review of an older head still holds on a head that only merged its base in, and where
//! the PR's own history starts. Every answer is no when the clone lacks what it needs.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use super::GhConfig;
use super::release::git;
use crate::domain::model::{Pr, PrState};

/// How many merges from the base a walk back from the head steps over before it gives up.
const MAX_BASE_MERGES: usize = 50;

pub struct PrClone {
    dir: PathBuf,
    number: i64,
    head: String,
    /// What the PR merged into: the base before the merge commit for a merged PR, else the remote base branch.
    base: String,
    base_branch: String,
    open: bool,
}

fn has(dir: &Path, sha: &str) -> bool {
    git(dir, &["cat-file", "-e", &format!("{sha}^{{commit}}")]).is_ok()
}

fn ancestor(dir: &Path, a: &str, b: &str) -> bool {
    git(dir, &["merge-base", "--is-ancestor", a, b]).is_ok()
}

/// `git diff from to` as one patch id, whitespace kept (`--verbatim`: review S2, a respaced line is a change); an
/// empty diff is `Some("")`.
fn patch_id(dir: &Path, from: &str, to: &str) -> Option<String> {
    let diff = Command::new("git").arg("-C").arg(dir).args(["diff", "--no-ext-diff", from, to]).output().ok()?;
    if !diff.status.success() {
        return None;
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["patch-id", "--verbatim"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(&diff.stdout).ok()?;
    let out = child.wait_with_output().ok()?;
    let id = String::from_utf8_lossy(&out.stdout);
    out.status.success().then(|| id.split_whitespace().next().unwrap_or_default().to_string())
}

impl PrClone {
    pub fn open(cfg: &GhConfig, pr: &Pr) -> Option<PrClone> {
        let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo);
        let dir = cfg.clone_dir(name).ok().filter(|d| d.join(".git").exists())?;
        let head = pr.head_sha.clone()?;
        let base_branch = pr.base.clone()?;
        let open = matches!(pr.state, PrState::Open | PrState::Draft);
        let base = match (&pr.merge_sha, open) {
            (_, true) => format!("refs/remotes/origin/{base_branch}"),
            (Some(m), false) => format!("{m}^1"),
            (None, false) => return None,
        };
        let c = PrClone { dir, number: pr.number, head, base, base_branch, open };
        c.fetch_once();
        (has(&c.dir, &c.head) && git(&c.dir, &["rev-parse", "--verify", "--quiet", &c.base]).is_ok()).then_some(c)
    }

    /// A head the clone hasn't seen (a squash merge, or a push since the last fetch) is fetched once per process,
    /// with the base branch for an open PR so a merge of it is recognised.
    fn fetch_once(&self) {
        static FETCHED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
        if has(&self.dir, &self.head) {
            return;
        }
        let key = format!("{}\0{}", self.dir.display(), self.number);
        if !FETCHED.lock().is_ok_and(|mut f| f.insert(key)) {
            return;
        }
        let pull = format!("refs/pull/{}/head", self.number);
        let base = format!("+refs/heads/{0}:refs/remotes/origin/{0}", self.base_branch);
        let mut args = vec!["fetch", "--quiet", "--no-tags", "origin", pull.as_str()];
        if self.open {
            args.push(&base);
        }
        let _ = git(&self.dir, &args);
    }

    /// `sha` is one of the PR's own commits: in its head's history and not in its base's.
    pub fn owns(&self, sha: &str) -> bool {
        has(&self.dir, sha) && ancestor(&self.dir, sha, &self.head) && !ancestor(&self.dir, sha, &self.base)
    }

    /// A review of `reviewed` still holds on the head: every commit since is a merge that only brought the base in
    /// (no commit of its own after the review), and the PR's diff against its base is the same patch as reviewed.
    pub fn carries(&self, reviewed: &str) -> bool {
        let d = &self.dir;
        if !has(d, reviewed) || !ancestor(d, reviewed, &self.head) {
            return false;
        }
        let since =
            git(d, &["rev-list", "--no-merges", &self.head, &format!("^{reviewed}"), &format!("^{}", self.base)]);
        if !matches!(since, Ok(s) if s.trim().is_empty()) {
            return false;
        }
        let fork = |sha: &str| git(d, &["merge-base", &self.base, sha]).ok().map(|s| s.trim().to_string());
        let (Some(was), Some(now)) = (fork(reviewed), fork(&self.head)) else { return false };
        match (patch_id(d, &was, reviewed), patch_id(d, &now, &self.head)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// The files the PR's own change touches: its diff against where it forked from the base, less the files it
    /// doesn't change against where it forked from each of `trunks` (CER-308: a PR into a stale branch carries
    /// commits already on a trunk, whose files aren't this PR's change). None when git can't tell.
    pub fn own_files(&self, trunks: &[String]) -> Option<Vec<String>> {
        let d = &self.dir;
        let changed = |against: &str| -> Option<BTreeSet<String>> {
            let fork = git(d, &["merge-base", against, &self.head]).ok()?;
            let list = git(d, &["diff", "--no-ext-diff", "--name-only", fork.trim(), &self.head]).ok()?;
            Some(list.lines().filter(|l| !l.is_empty()).map(str::to_string).collect())
        };
        let mut files = changed(&self.base)?;
        for t in trunks.iter().filter(|t| **t != self.base_branch) {
            let r = format!("refs/remotes/origin/{t}");
            if git(d, &["rev-parse", "--verify", "--quiet", &r]).is_err() {
                continue;
            }
            if let Some(other) = changed(&r) {
                files.retain(|f| other.contains(f));
            }
        }
        Some(files.into_iter().collect())
    }

    /// The newest commit of the head's history that is not a merge of the base into it: the head itself unless
    /// "update branch" merges sit on top.
    pub fn own_tip(&self) -> String {
        let mut at = self.head.clone();
        for _ in 0..MAX_BASE_MERGES {
            let Ok(line) = git(&self.dir, &["rev-list", "--parents", "-n", "1", &at]) else { break };
            let shas: Vec<&str> = line.split_whitespace().collect();
            match shas.as_slice() {
                [_, first, from] if ancestor(&self.dir, from, &self.base) => at = first.to_string(),
                _ => break,
            }
        }
        at
    }
}
