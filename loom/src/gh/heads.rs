//! A PR's commits in its local clone (`[gh] clones`), read with git the way `release` reads tags: which commits are
//! the PR's own, whether a review of an older head still holds on a head that only merged its base in, and where
//! the PR's own history starts. Every answer is no when the clone lacks what it needs.
//!
//! The clone is not trusted, only its commits: the PR's head, its base and its merge are the commits GitHub names,
//! never a ref of the clone's own, and git reads them without the clone's replace refs, grafts, commit-graph file or
//! hooks, the parts that can make a commit seem to have other parents or run code. A commit's id is its content, so
//! a clone that is wrong or doctored can only lack what a review needs, and then the review doesn't carry.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::GhConfig;
use super::cmd::{GitIo, git_with};
use crate::domain::model::{Pr, PrState};
use crate::error::{Error, Result};

/// git's own options for every read of a clone: no replace refs, no commit-graph file, no hooks.
const UNTRUSTED: &[&str] = &[
    "--no-replace-objects",
    "-c",
    "core.commitGraph=false",
    "-c",
    "core.hooksPath=/dev/null",
    "-c",
    "core.fsmonitor=false",
];

/// git in a PR's clone, as `UNTRUSTED` reads it, with no grafts file and none of loom's own repository variables.
fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let all: Vec<&str> = UNTRUSTED.iter().chain(args).copied().collect();
    let io = GitIo { env: vec![("GIT_GRAFT_FILE", "/dev/null".into())], isolated: true, ..GitIo::default() };
    let out = git_with(dir, &all, &io).map_err(|e| Error::internal(format!("cannot run git: {e}")))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(Error::internal(format!("git {} in {}: {}", args.join(" "), dir.display(), why.trim())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// How many merges from the base a walk back from the head steps over before it gives up.
const MAX_BASE_MERGES: usize = 50;

pub struct PrClone {
    dir: PathBuf,
    number: i64,
    head: String,
    /// What the PR merged into: the base before the merge commit for a merged PR, else the base branch's tip as
    /// GitHub last showed it.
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

/// Whether `rev` has `weak` as a proper ancestor in `repo`'s clone (a later commit than it, on
/// top of it). False whenever it can't be told: no clone, a commit the clone doesn't have, `rev` the same commit.
/// Ancestry of two commits never changes, so a yes is remembered.
pub fn follows(cfg: &GhConfig, repo: &str, weak: &str, rev: &str) -> bool {
    static KNOWN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    if weak.is_empty() || rev.is_empty() || weak.starts_with(rev) || rev.starts_with(weak) {
        return false;
    }
    let name = cfg.resolve(repo).map(|(_, n)| n).unwrap_or_else(|| repo.to_string());
    let name = name.rsplit('/').next().unwrap_or(&name).to_string();
    let Some(dir) = cfg.clone_dir(&name).ok().filter(|d| d.join(".git").exists()) else { return false };
    let key = format!("{}\0{weak}\0{rev}", dir.display());
    if KNOWN.lock().is_ok_and(|k| k.contains(&key)) {
        return true;
    }
    let yes = has(&dir, weak) && has(&dir, rev) && ancestor(&dir, weak, rev) && !ancestor(&dir, rev, weak);
    if yes && let Ok(mut k) = KNOWN.lock() {
        k.insert(key);
    }
    yes
}

thread_local! {
    static LOCAL_ONLY: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// While one is held on this thread, the clones are only read: no `git fetch` runs. The GitHub sync holds
/// one for its whole write transaction (the gates, restaging, the council's checks), so a slow or hanging fetch never
/// holds the database write lock that hooks wait on; `sync::prefetch` fetches what it reads before the transaction.
pub struct LocalOnly(());

pub fn local_only() -> LocalOnly {
    LOCAL_ONLY.with(|n| n.set(n.get() + 1));
    LocalOnly(())
}

impl Drop for LocalOnly {
    fn drop(&mut self) {
        LOCAL_ONLY.with(|n| n.set(n.get().saturating_sub(1)));
    }
}

pub(crate) fn network_allowed() -> bool {
    LOCAL_ONLY.with(|n| n.get() == 0)
}

impl PrClone {
    /// The PR's clone, with its head fetched once when the clone lacks it (unless `local_only` holds).
    pub fn open(cfg: &GhConfig, pr: &Pr) -> Option<PrClone> {
        let c = Self::locate(cfg, pr)?;
        c.fetch_once();
        c.ready().then_some(c)
    }

    fn ready(&self) -> bool {
        has(&self.dir, &self.head)
            && git(&self.dir, &["rev-parse", "--verify", "--quiet", &format!("{}^{{commit}}", self.base)]).is_ok()
    }

    fn locate(cfg: &GhConfig, pr: &Pr) -> Option<PrClone> {
        let name = pr.repo.rsplit('/').next().unwrap_or(&pr.repo);
        let dir = cfg.clone_dir(name).ok().filter(|d| d.join(".git").exists())?;
        let head = pr.head_sha.clone()?;
        let base_branch = pr.base.clone()?;
        let open = matches!(pr.state, PrState::Open | PrState::Draft);
        let base = match (&pr.merge_sha, open) {
            // GitHub's base tip, not the clone's `origin/<base>`, which anyone who can write the clone can move.
            (_, true) => pr.detail.base_sha.clone()?,
            (Some(m), false) => format!("{m}^1"),
            (None, false) => return None,
        };
        Some(PrClone { dir, number: pr.number, head, base, base_branch, open })
    }

    /// A head the clone hasn't seen (a squash merge, or a push since the last fetch) is fetched once per process,
    /// with the base branch for an open PR so a merge of it is recognised.
    fn fetch_once(&self) {
        static FETCHED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
        if !network_allowed() || (has(&self.dir, &self.head) && !self.open) {
            return;
        }
        if self.open && has(&self.dir, &self.head) && has(&self.dir, &self.base) {
            return;
        }
        // Once per head, not once per PR: in a long-lived `loom serve` the PR's next head (each "update
        // branch" merge of the base) was never fetched, so the review and fails_without_fix evidence stopped carrying.
        let key = format!("{}\0{}\0{}\0{}", self.dir.display(), self.number, self.head, self.base);
        if !FETCHED.lock().is_ok_and(|mut f| f.insert(key)) {
            return;
        }
        // A fetch reads the clone's own config for how to reach its origin: one that names a program for git to run
        // there is not followed. The commits come by their ids, so where they come from changes no answer.
        let runs = r"^(core\.sshcommand|core\.gitproxy|remote\.origin\.uploadpack)$";
        if git(&self.dir, &["config", "--local", "--get-regexp", runs]).is_ok() {
            return;
        }
        let pull = format!("refs/pull/{}/head", self.number);
        let base = format!("+refs/heads/{0}:refs/remotes/origin/{0}", self.base_branch);
        let mut args = vec!["fetch", "--quiet", "--no-tags", "origin", pull.as_str()];
        if self.open {
            args.push(&base);
        }
        // Hooks stay off here too: a fetch runs the clone's reference-transaction hook.
        let _ = git(&self.dir, &args);
    }

    /// `sha` is one of the PR's own commits: in its head's history and not in its base's.
    pub fn owns(&self, sha: &str) -> bool {
        has(&self.dir, sha) && ancestor(&self.dir, sha, &self.head) && !ancestor(&self.dir, sha, &self.base)
    }

    /// Whether both commits have the same tracked content.
    pub fn same_tree(&self, reviewed: &str) -> bool {
        let tree = |sha: &str| git(&self.dir, &["rev-parse", "--verify", &format!("{sha}^{{tree}}")]);
        matches!((tree(reviewed), tree(&self.head)), (Ok(old), Ok(head)) if old == head)
    }

    /// A review of `reviewed` still holds on the head when the tree is unchanged, or every commit since is a merge that only brought the base in
    /// (no commit of its own after the review), and the head's tree is exactly a clean merge of the base it holds
    /// into the reviewed head (a patch id ignores whitespace and positions; a tree doesn't). A merge git
    /// can't redo cleanly doesn't carry.
    pub fn carries(&self, reviewed: &str) -> bool {
        let d = &self.dir;
        if !has(d, reviewed) || !ancestor(d, reviewed, &self.head) {
            return false;
        }
        if self.same_tree(reviewed) {
            return true;
        }
        let since =
            git(d, &["rev-list", "--no-merges", &self.head, &format!("^{reviewed}"), &format!("^{}", self.base)]);
        if !matches!(since, Ok(s) if s.trim().is_empty()) {
            return false;
        }
        let Ok(base_in) = git(d, &["merge-base", &self.base, &self.head]) else { return false };
        let redone = git(d, &["merge-tree", "--write-tree", reviewed, base_in.trim()]);
        let tree = git(d, &["rev-parse", &format!("{}^{{tree}}", self.head)]);
        match (redone, tree) {
            (Ok(r), Ok(t)) => r.lines().next().map(str::trim) == Some(t.trim()),
            _ => false,
        }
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
