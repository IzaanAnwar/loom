//! Git does the judging. A proposed change becomes git objects (a blob made with `hash-object --path`, so the path's
//! attributes normalise it as `git add` would, and a tree of HEAD with that blob) in a private scratch store that
//! reads the caller's repo as an alternate; they are copied into the caller's repo only once the change is reserved
//! (`Staged::keep`), so a refused change leaves nothing behind. A rival is the tree its reservation or PR names.
//! Whether the two merge is `git merge-tree` over their merge base: git's own rules for content, delete/modify,
//! binary files, modes and renames. Its result objects go to another scratch store, removed afterwards; a rival in
//! another clone is read through that clone's object directory as a read-only alternate.
//!
//! Every git call is isolated from git's repository variables in loom's own environment (a git hook's `GIT_DIR`):
//! git finds the repo from the folder it is given, and nothing else.
//!
//! Kept objects follow git's own lifecycle: reachable from no ref, `git gc` prunes them only past its prune window
//! (two weeks by default), longer than a reservation lives in practice. One pruned early makes the reservation
//! unreadable, which refuses loudly (`Reason::Unreadable`); it never passes silently.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use super::own::{self, LINK_MODE, Own};
use crate::gh::cmd::{GitIo, git_with};

/// The time and bytes one hook may spend judging: every git call takes what is left, and none starts once it is
/// gone.
#[derive(Debug)]
pub struct Budget {
    deadline: Instant,
    bytes: std::cell::Cell<u64>,
}

impl Budget {
    pub fn new(time: Duration, bytes: u64) -> Budget {
        Budget::until(Instant::now() + time, bytes)
    }

    pub fn until(deadline: Instant, bytes: u64) -> Budget {
        Budget { deadline, bytes: std::cell::Cell::new(bytes) }
    }

    /// At most `time` of what is left, with the bytes left: a step that may be skipped gets no more.
    pub fn slice(&self, time: Duration) -> Budget {
        Budget::until(self.deadline.min(Instant::now() + time), self.bytes.get())
    }

    pub fn left(&self) -> Option<Duration> {
        self.deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())
    }

    /// Takes `n` bytes, or none when fewer are left.
    pub fn spend(&self, n: u64) -> bool {
        let left = self.bytes.get();
        let ok = n <= left;
        if ok {
            self.bytes.set(left - n);
        }
        ok
    }

    fn bytes_left(&self) -> u64 {
        self.bytes.get()
    }
}

/// Why git gave no answer: the budget ran out (the caller refuses as busy), git can't read what it needs (a commit or
/// object it lacks, a store that reads others), which refuses as unreadable, or git is too old to judge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoAnswer {
    OutOfTime,
    Unreadable,
    /// git can't run `merge-tree --write-tree` as loom asks (before 2.40): the judgement can't be made here.
    OldGit,
}

/// One file of a proposal: its path, the path it was renamed from, and the blob it would hold (`None`: deleted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub was: Option<String>,
    pub blob: Option<Blob>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    pub id: String,
    pub mode: String,
}

/// A worktree's proposed state: its objects staged in a scratch store until the change is reserved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tree {
    /// The worktree top, canonical.
    pub dir: PathBuf,
    /// Its repo's object directory, canonical: a rival reads this one's objects through it.
    pub objects: PathBuf,
    pub branch: Option<String>,
    pub head: String,
    pub tree: String,
    pub changes: Vec<Change>,
    /// The scratch store of an edit's proposed objects; `None` for a commit's, which are in the repo already.
    pub staged: Option<Staged>,
}

/// A worktree as a proposal starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct At {
    /// Its top folder, canonical.
    pub top: PathBuf,
    /// Its repo's object directory, canonical.
    pub objects: PathBuf,
    pub branch: Option<String>,
    pub head: String,
}

/// The worktree `dir` is in: its top, object directory, HEAD and branch, from one `rev-parse`. `None` outside git
/// or before a first commit.
pub fn worktree(dir: &Path, b: &Budget) -> Result<Option<At>, NoAnswer> {
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--show-toplevel",
        "--git-path",
        "objects",
        "HEAD^{commit}",
        "--symbolic-full-name",
        "HEAD",
    ];
    let Some(text) = out(dir, &args, &[], None, b)? else { return Ok(None) };
    let mut lines = text.lines();
    let (Some(top), Some(objects), Some(head), Some(full)) = (lines.next(), lines.next(), lines.next(), lines.next())
    else {
        return Ok(None);
    };
    Ok(Some(At {
        top: canonical(Path::new(top)),
        objects: canonical(Path::new(objects)),
        branch: full.strip_prefix("refs/heads/").map(str::to_string),
        head: head.to_string(),
    }))
}

/// What an edit leaves at a path: new bytes, a symlink target, or nothing (deleted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    Bytes(Vec<u8>),
    Link(Vec<u8>),
    Deleted,
}

/// The tree HEAD would become with `edits` applied, its objects staged.
pub fn propose(at: At, edits: &[(String, Option<String>, Content)], b: &Budget) -> Result<Tree, NoAnswer> {
    let At { top: dir, objects, branch, head } = at;
    let staged = Staged::new(&objects)?;
    let mut env = staged.env();
    env.push(("GIT_INDEX_FILE", staged.dir().join("index").into_os_string()));
    need(&dir, &["read-tree", &head], &env, None, b)?;
    let gone = "0".repeat(40);
    let mut changes = Vec::new();
    let mut infos = String::new();
    for (path, was, content) in edits {
        let blob = match content {
            Content::Deleted => None,
            Content::Bytes(bytes) => {
                let mode = own::mode(&dir, path).unwrap_or(own::FILE_MODE).to_string();
                Some(Blob { id: hash(&dir, path, bytes, Filters::Path, Some(&env), b)?, mode })
            }
            Content::Link(target) => {
                Some(Blob { id: hash(&dir, path, target, Filters::None, Some(&env), b)?, mode: LINK_MODE.into() })
            }
        };
        if let Some(old) = was {
            infos.push_str(&format!("0 {gone}\t{old}\0"));
        }
        match &blob {
            Some(bl) => infos.push_str(&format!("{} {}\t{path}\0", bl.mode, bl.id)),
            None => infos.push_str(&format!("0 {gone}\t{path}\0")),
        }
        changes.push(Change { path: path.clone(), was: was.clone(), blob });
    }
    need(&dir, &["update-index", "-z", "--index-info"], &env, Some(infos.as_bytes()), b)?;
    let tree = need(&dir, &["write-tree"], &env, None, b)?.trim().to_string();
    Ok(Tree { dir, objects, branch, head, tree, changes, staged: Some(staged) })
}

/// A rival's version: the commit its work is on (for the merge base), the tree it proposes, and where its objects
/// are when they are not in the caller's repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theirs {
    pub head: String,
    pub tree: String,
    pub objects: Option<PathBuf>,
}

/// Whether `ours` and `theirs` conflict on any of `ours`'s changed paths: `Ok(true)` on a conflict, `Ok(false)` when
/// git merges them.
pub fn conflicts(ours: &Tree, theirs: &Theirs, b: &Budget) -> Result<bool, NoAnswer> {
    Ok(!conflicted(ours, theirs, b)?.is_empty())
}

/// The paths of `ours`'s changes that conflict with `theirs` (empty when git merges them).
pub fn conflicted(ours: &Tree, theirs: &Theirs, b: &Budget) -> Result<BTreeSet<String>, NoAnswer> {
    conflicted_onto(ours, theirs, None, b)
}

/// The paths of `ours`'s changes that conflict with `theirs`, as `git merge` would merge the two: each tree is
/// committed on its head in a scratch store, so git finds the merge base itself (for a criss-cross history, the
/// virtual one). With `onto`, `theirs` is first taken as it would stand once it merged that commit, with `onto`'s side
/// where the two conflict: that conflict is the rival's own to settle, so only what `ours` adds is charged. A git that
/// can't take `-X` judges `theirs` as it is.
///
/// A store that reads further stores, before or after git ran, or an object git lacks, is unreadable: the judgement
/// would rest on objects nobody named. A git that can't take `merge-tree --write-tree` (exit 129) is too old to judge.
pub fn conflicted_onto(
    ours: &Tree,
    theirs: &Theirs,
    onto: Option<&str>,
    b: &Budget,
) -> Result<BTreeSet<String>, NoAnswer> {
    let mut stores = vec![ours.objects.clone()];
    if let Some(other) = theirs.objects.as_ref().filter(|o| **o != ours.objects) {
        stores.push(other.clone());
    }
    let readable = || stores.iter().all(|s| readable_store(s));
    if !readable() {
        return Err(NoAnswer::Unreadable);
    }
    let scratch = Scratch::new()?;
    let scratch_objects = scratch.0.join("objects");
    std::fs::create_dir(&scratch_objects).map_err(|_| NoAnswer::Unreadable)?;
    let mut alternates: Vec<PathBuf> = ours.staged.iter().map(Staged::objects).collect();
    alternates.extend(stores.iter().cloned());
    let joined = std::env::join_paths(&alternates).map_err(|_| NoAnswer::Unreadable)?;
    let env =
        [("GIT_OBJECT_DIRECTORY", scratch_objects.into_os_string()), ("GIT_ALTERNATE_OBJECT_DIRECTORIES", joined)];
    let dir = &ours.dir;
    let mine_c = scratch_commit(dir, &ours.tree, &[&ours.head], &env, b)?;
    let mut theirs_c = scratch_commit(dir, &theirs.tree, &[&theirs.head], &env, b)?;
    if let Some(onto) = onto {
        let o = run(dir, &["merge-tree", "--write-tree", "-X", "ours", onto, &theirs_c], &env, None, b)?;
        let tree = String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or_default().trim().to_string();
        match o.status.code() {
            Some(0 | 1) if is_oid(&tree) => theirs_c = scratch_commit(dir, &tree, &[onto, &theirs_c], &env, b)?,
            Some(129) => {}
            _ => return Err(NoAnswer::Unreadable),
        }
    }
    let args = ["merge-tree", "--write-tree", "--name-only", "-z", &mine_c, &theirs_c];
    let o = run(dir, &args, &env, None, b)?;
    if !readable() {
        return Err(NoAnswer::Unreadable);
    }
    let mine: Vec<&str> =
        ours.changes.iter().flat_map(|c| [Some(c.path.as_str()), c.was.as_deref()]).flatten().collect();
    match o.status.code() {
        Some(0) => Ok(BTreeSet::new()),
        Some(1) => Ok(conflicts_on(&String::from_utf8_lossy(&o.stdout), &mine)),
        Some(129) => Err(NoAnswer::OldGit),
        _ => Err(NoAnswer::Unreadable),
    }
}

/// A commit of `tree` (or a commit's tree) on `parents` in `env`'s scratch store, unsigned whatever the user's config
/// says.
fn scratch_commit(dir: &Path, tree: &str, parents: &[&str], env: &Env, b: &Budget) -> Result<String, NoAnswer> {
    let mut with_id = env.to_vec();
    for key in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] {
        with_id.push((key, "loom".into()));
    }
    for key in ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] {
        with_id.push((key, "loom@localhost".into()));
    }
    let tree = format!("{tree}^{{tree}}");
    let mut args = vec!["commit-tree", "--no-gpg-sign", tree.as_str()];
    for p in parents {
        args.extend(["-p", p]);
    }
    args.extend(["-m", "loom"]);
    let commit = need(dir, &args, &with_id, None, b)?.trim().to_string();
    if is_oid(&commit) { Ok(commit) } else { Err(NoAnswer::Unreadable) }
}

/// Whether any conflict `git merge-tree --name-only -z` reports names one of `mine`. Its messages name every path a
/// conflict involves, so a rival that renamed one of `mine` away conflicts with `mine` too, not only with its new name.
/// The output is the tree, the conflicted names up to an empty one, then per message its path count, the paths, its
/// type and its text.
fn conflicts_on(out: &str, mine: &[&str]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut parts = out.split('\0').skip(1);
    for p in parts.by_ref().take_while(|p| !p.is_empty()) {
        if mine.contains(&p) {
            found.insert(p.to_string());
        }
    }
    while let Some(count) = parts.next().and_then(|n| n.parse::<usize>().ok()) {
        let paths: Vec<&str> = parts.by_ref().take(count).collect();
        let kind = parts.next().unwrap_or("");
        parts.next();
        if kind.starts_with("CONFLICT") && paths.iter().any(|p| mine.contains(p)) {
            found.extend(paths.iter().filter(|p| mine.contains(p)).map(|p| p.to_string()));
        }
    }
    found
}

/// An object directory read as exactly itself: it exists and chains to no further alternates.
fn readable_store(objects: &Path) -> bool {
    objects.is_dir() && !objects.join("info").join("alternates").exists()
}

/// The blob the worktree's file at `path` is now (`None`: missing), as `git add` would record it; nothing is
/// written. What a tool's reservation is checked against once the tool ends.
pub fn blob_now(dir: &Path, path: &str, b: &Budget) -> Result<Option<String>, NoAnswer> {
    match own::read(dir, path, super::JUDGED_MAX) {
        Own::Missing => Ok(None),
        Own::File { bytes, .. } => hash(dir, path, &bytes, Filters::Path, None, b).map(Some),
        Own::Link { target } => hash(dir, path, &target, Filters::None, None, b).map(Some),
        Own::Unjudgeable(_) => Err(NoAnswer::Unreadable),
    }
}

/// One path of a checkout as its holder left it: whether the worktree and index match HEAD there, and HEAD's blob.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    pub path: String,
    pub clean: bool,
    pub at_head: Option<String>,
}

/// `paths` in the worktree `top`: two git calls whatever their number, taking no lock git's own commands wait on.
pub fn checked(top: &Path, paths: &[&str], b: &Budget) -> Result<Vec<Checked>, NoAnswer> {
    let mut args = vec!["ls-tree", "-z", "HEAD", "--"];
    args.extend_from_slice(paths);
    let listed = need(top, &args, &[], None, b)?;
    let at_head: Vec<(&str, &str)> = listed
        .split('\0')
        .filter_map(|entry| {
            let (meta, path) = entry.split_once('\t')?;
            Some((path, meta.split(' ').nth(2)?))
        })
        .collect();
    let mut args = vec!["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--"];
    args.extend_from_slice(paths);
    let status = need(top, &args, &[], None, b)?;
    let dirty: Vec<&str> = status.split('\0').filter_map(|e| e.get(3..)).collect();
    Ok(paths
        .iter()
        .map(|p| Checked {
            path: p.to_string(),
            clean: !dirty.contains(p),
            at_head: at_head.iter().find(|(path, _)| path == p).map(|(_, id)| id.to_string()),
        })
        .collect())
}

/// One commit `new_commits` printed: its tree, parents, and the paths it changed with the blob and mode each left
/// (`None`: deleted). For a merge, `-c`: every path both sides changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub tree: String,
    pub parents: Vec<String>,
    pub changes: Vec<Change>,
}

/// The `origin` remote's URL as git reads it (`url.*.insteadOf` applied, includes followed); `None`: it has none.
pub fn origin_url(dir: &Path, b: &Budget) -> Result<Option<String>, NoAnswer> {
    let url = out(dir, &["remote", "get-url", "origin"], &[], None, b)?;
    Ok(url.map(|u| u.trim().to_string()).filter(|u| !u.is_empty()))
}

/// Every ref under refs/heads, refs/remotes and refs/tags, by name: one process.
pub fn refs(dir: &Path, b: &Budget) -> Result<BTreeMap<String, String>, NoAnswer> {
    let args = ["for-each-ref", "--format=%(objectname) %(refname)", "refs/heads", "refs/remotes", "refs/tags"];
    let text = need(dir, &args, &[], None, b)?;
    Ok(text
        .lines()
        .filter_map(|l| {
            let (sha, name) = l.split_once(' ')?;
            Some((name.to_string(), sha.to_string()))
        })
        .collect())
}

/// The commits reachable from `news` and from nothing in `known`, with their trees, parents and paths, newest first:
/// one process (plan r7 §2.3a, `^` lines because git before 2.42 refuses `--not` on stdin). The flags pin what user
/// config would change (P4): full ids, a root commit's paths, no signature text in the output.
pub fn new_commits(dir: &Path, news: &[String], known: &[String], b: &Budget) -> Result<Vec<Commit>, NoAnswer> {
    let mut input = String::new();
    for n in news {
        input.push_str(n);
        input.push('\n');
    }
    for k in known {
        input.push('^');
        input.push_str(k);
        input.push('\n');
    }
    let args = [
        "-c",
        "log.showRoot=true",
        "-c",
        "log.showSignature=false",
        "-c",
        "diff.renames=true",
        "log",
        "--stdin",
        "--ignore-missing",
        "-z",
        "--raw",
        "-c",
        "-M",
        "--no-abbrev",
        "--root",
        "--no-show-signature",
        "--no-color",
        "--format=%H %T %P",
    ];
    let text = need(dir, &args, &[], Some(input.as_bytes()), b)?;
    Ok(parse_log(&text))
}

/// `git log -z --raw -c --format='%H %T %P'`: a header, then per path `:meta\0path\0` (two paths for a rename or a
/// copy; a merge's `::meta` has one), the first after a newline.
fn parse_log(text: &str) -> Vec<Commit> {
    let mut out: Vec<Commit> = Vec::new();
    let mut toks = text.split('\0');
    while let Some(t) = toks.next() {
        let t = t.strip_prefix('\n').unwrap_or(t);
        if t.is_empty() {
            continue;
        }
        if let Some(meta) = t.strip_prefix(':') {
            let combined = meta.starts_with(':');
            let fields: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
            let status = fields.last().copied().unwrap_or("");
            let two = !combined && (status.starts_with('R') || status.starts_with('C'));
            let first = toks.next().unwrap_or("").to_string();
            let (was, path) = match two {
                true => (status.starts_with('R').then_some(first), toks.next().unwrap_or("").to_string()),
                false => (None, first),
            };
            let n = fields.len().saturating_sub(1);
            let (mode, id) = match n >= 2 {
                true => (fields[n / 2 - 1], fields[n - 1]),
                false => ("", ""),
            };
            let deleted = id.bytes().all(|b| b == b'0') || status.starts_with('D');
            let blob = (!deleted).then(|| Blob { id: id.to_string(), mode: mode.to_string() });
            if let Some(c) = out.last_mut() {
                c.changes.push(Change { path, was, blob });
            }
            continue;
        }
        let mut words = t.split(' ');
        let (Some(sha), Some(tree)) = (words.next(), words.next()) else { continue };
        out.push(Commit {
            sha: sha.to_string(),
            tree: tree.to_string(),
            parents: words.filter(|w| !w.is_empty()).map(str::to_string).collect(),
            changes: Vec::new(),
        });
    }
    out
}

/// Each of `shas`' parents, from one process.
pub fn parents(dir: &Path, shas: &[String], b: &Budget) -> Result<BTreeMap<String, Vec<String>>, NoAnswer> {
    let input: String = shas.iter().map(|s| format!("{s}\n")).collect();
    let args = ["log", "--no-walk=unsorted", "--stdin", "--ignore-missing", "--format=%H %P"];
    let text = need(dir, &args, &[], Some(input.as_bytes()), b)?;
    Ok(text
        .lines()
        .filter_map(|l| {
            let mut w = l.split(' ');
            Some((w.next()?.to_string(), w.filter(|x| !x.is_empty()).map(str::to_string).collect()))
        })
        .collect())
}

/// A remote-tracking ref that holds `sha` (it was published), and its value.
pub fn published(dir: &Path, sha: &str, b: &Budget) -> Result<Option<(String, String)>, NoAnswer> {
    let contains = format!("--contains={sha}");
    let args = ["for-each-ref", &contains, "--format=%(refname) %(objectname)", "refs/remotes"];
    let text = out(dir, &args, &[], None, b)?.unwrap_or_default();
    Ok(text.lines().find_map(|l| {
        let (name, value) = l.split_once(' ')?;
        (!name.ends_with("/HEAD")).then(|| (name.to_string(), value.to_string()))
    }))
}

/// HEAD's reflog in a reftable repo, oldest first: `(new, ts, message)`.
pub fn reflog_show(dir: &Path, b: &Budget) -> Result<Vec<(String, i64, String)>, NoAnswer> {
    let args = ["reflog", "show", "--date=raw", "--format=%H%x09%gd%x09%gs", "HEAD"];
    let text = out(dir, &args, &[], None, b)?.unwrap_or_default();
    let mut list: Vec<(String, i64, String)> = text
        .lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, '\t');
            let new = parts.next()?.to_string();
            let gd = parts.next()?;
            let ts = gd.split('{').nth(1)?.split_whitespace().next()?.parse().ok()?;
            Some((new, ts, parts.next().unwrap_or("").to_string()))
        })
        .collect();
    list.reverse();
    Ok(list)
}

/// Of `shas`, those no ref holds: gone from the store, or reachable from no ref (one `cat-file --batch-check` and
/// one `rev-list --stdin --not --all`, matched by set: rev-list also prints unreachable ancestors).
pub fn unheld(dir: &Path, shas: &[String], b: &Budget) -> Result<BTreeSet<String>, NoAnswer> {
    let input: String = shas.iter().map(|s| format!("{s}\n")).collect();
    let checked = need(dir, &["cat-file", "--batch-check"], &[], Some(input.as_bytes()), b)?;
    let mut gone: BTreeSet<String> = BTreeSet::new();
    let mut present = String::new();
    for l in checked.lines() {
        match l.strip_suffix(" missing") {
            Some(sha) => {
                gone.insert(sha.to_string());
            }
            None => {
                if let Some(sha) = l.split(' ').next() {
                    present.push_str(sha);
                    present.push('\n');
                }
            }
        }
    }
    if !present.is_empty() {
        let listed = need(dir, &["rev-list", "--stdin", "--not", "--all"], &[], Some(present.as_bytes()), b)?;
        let asked: BTreeSet<&str> = shas.iter().map(String::as_str).collect();
        gone.extend(listed.lines().filter(|l| asked.contains(l)).map(str::to_string));
    }
    Ok(gone)
}

/// Where a reservation's version of one path stands, as the caller's repo sees it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Since {
    /// The caller's head has it already: the same blob at the path, or the commit it landed in. Nothing to judge.
    Contained,
    /// Its branch's tip here (`refs/heads/`, else `origin/`) holds that blob or has moved past its commit: judge the
    /// tip, the branch's current state, not the base the reservation was made on.
    Tip { head: String, tree: String },
    /// Neither: judge it as it was reserved.
    Unknown,
}

/// Where the reserved `blob` of `path` (of `mode`, landed in `commit`, on `branch`) stands from `ours`'s repo.
///
/// One `cat-file --batch-check` reads the blobs, their modes and the tips; a named commit adds up to three
/// `merge-base --is-ancestor` calls. The same bytes as another type (a file where a link was reserved) are not the
/// same version. A git too old for `%(objectmode)` (before 2.43) gives no answer, and the reservation is judged as
/// reserved.
pub fn since(
    ours: &Tree,
    path: &str,
    blob: Option<&str>,
    mode: Option<&str>,
    commit: Option<&str>,
    branch: Option<&str>,
    b: &Budget,
) -> Result<Since, NoAnswer> {
    if path.contains('\n') {
        return Ok(Since::Unknown);
    }
    let tips: Vec<String> =
        branch.map(|br| vec![format!("refs/heads/{br}"), format!("refs/remotes/origin/{br}")]).unwrap_or_default();
    let mut names = vec![format!("{}:{path}", ours.head)];
    for t in &tips {
        names.extend([t.clone(), format!("{t}^{{tree}}"), format!("{t}:{path}")]);
    }
    let input: String = names.iter().map(|n| format!("{n}\n")).collect();
    let format = "--batch-check=%(objectname) %(objectmode)";
    let text = need(&ours.dir, &["cat-file", format], &[], Some(input.as_bytes()), b)?;
    let found: Vec<Option<(&str, &str)>> = text
        .lines()
        .map(|l| {
            let (id, mode) = l.trim_end().split_once(' ').unwrap_or((l.trim_end(), ""));
            is_oid(id).then_some((id, mode))
        })
        .collect();
    let id = |i: usize| found.get(i).copied().flatten().map(|(id, _)| id);
    let same = |i: usize| match (found.get(i).copied().flatten(), blob) {
        (Some((id, m)), Some(want)) => id == want && mode.is_none_or(|x| x == m),
        _ => false,
    };
    if same(0) {
        return Ok(Since::Contained);
    }
    let commit = commit.filter(|c| is_oid(c));
    let is_ancestor = |of: &str, to: &str| -> Result<bool, NoAnswer> {
        Ok(out(&ours.dir, &["merge-base", "--is-ancestor", of, to], &[], None, b)?.is_some())
    };
    if let Some(c) = commit
        && is_ancestor(c, &ours.head)?
    {
        return Ok(Since::Contained);
    }
    let tip = |i: usize| Some((id(1 + 3 * i)?, id(2 + 3 * i)?));
    for i in 0..tips.len() {
        if let Some((head, tree)) = tip(i)
            && same(3 + 3 * i)
        {
            return Ok(Since::Tip { head: head.to_string(), tree: tree.to_string() });
        }
    }
    // A branch that moved past the reserved commit is judged at its tip: the snapshot may predate a merge.
    if let Some(c) = commit {
        for i in 0..tips.len() {
            if let Some((head, tree)) = tip(i)
                && head != c
                && is_ancestor(c, head)?
            {
                return Ok(Since::Tip { head: head.to_string(), tree: tree.to_string() });
            }
        }
    }
    Ok(Since::Unknown)
}

fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|c| c.is_ascii_hexdigit())
}

/// The paths `head` can't merge with `base_tip` as they stand (empty when git merges them).
pub fn base_conflicts(dir: &Path, base_tip: &str, head: &str, b: &Budget) -> Result<BTreeSet<String>, NoAnswer> {
    let o = run(dir, &["merge-tree", "--write-tree", "--name-only", "-z", base_tip, head], &[], None, b)?;
    match o.status.code() {
        Some(0) => Ok(BTreeSet::new()),
        Some(1) => Ok(String::from_utf8_lossy(&o.stdout)
            .split('\0')
            .skip(1)
            .take_while(|p| !p.is_empty())
            .map(str::to_string)
            .collect()),
        Some(129) => Err(NoAnswer::OldGit),
        _ => Err(NoAnswer::Unreadable),
    }
}

/// The merge base of two commits, when git finds one.
pub fn merge_base(dir: &Path, a: &str, b2: &str, b: &Budget) -> Result<Option<String>, NoAnswer> {
    Ok(out(dir, &["merge-base", a, b2], &[], None, b)?.map(|s| s.trim().to_string()))
}

/// What a judgement learned about branches, kept for its length: many reservations share one branch and commit.
#[derive(Debug, Default)]
pub struct Branches {
    named: BTreeMap<(PathBuf, String), bool>,
    reached: BTreeMap<(PathBuf, String), Option<bool>>,
}

impl Branches {
    /// Whether nothing of `commit`, made on `branch`, can land from a branch any more: the caller's repo (`dir`) and
    /// the rival's own (`objects`'s, when it still exists) both lack `branch`, locally and as `origin`'s, and no
    /// branch of theirs reaches `commit`. A commit neither repo has is not called abandoned.
    pub fn abandoned(
        &mut self,
        dir: &Path,
        objects: &Path,
        branch: &str,
        commit: &str,
        b: &Budget,
    ) -> Result<bool, NoAnswer> {
        let repos: Vec<&Path> = std::iter::once(dir).chain(objects.parent().filter(|r| r.is_dir())).collect();
        for repo in &repos {
            if self.has(repo, branch, b)? {
                return Ok(false);
            }
        }
        let mut seen = false;
        for repo in &repos {
            match self.reach(repo, commit, b)? {
                Some(true) => return Ok(false),
                Some(false) => seen = true,
                None => {}
            }
        }
        Ok(seen)
    }

    /// Whether `repo` has `branch`, locally or as `origin`'s.
    fn has(&mut self, repo: &Path, branch: &str, b: &Budget) -> Result<bool, NoAnswer> {
        let key = (repo.to_path_buf(), branch.to_string());
        if let Some(known) = self.named.get(&key) {
            return Ok(*known);
        }
        let refs = [format!("refs/heads/{branch}"), format!("refs/remotes/origin/{branch}")];
        let args = ["for-each-ref", "--format=%(refname)", refs[0].as_str(), refs[1].as_str()];
        let has = need(repo, &args, &[], None, b)?.lines().any(|l| refs.iter().any(|r| r == l.trim()));
        self.named.insert(key, has);
        Ok(has)
    }

    /// Whether a local or `origin` branch of `repo` reaches `commit`; `None` when `repo` lacks the commit.
    fn reach(&mut self, repo: &Path, commit: &str, b: &Budget) -> Result<Option<bool>, NoAnswer> {
        let key = (repo.to_path_buf(), commit.to_string());
        if let Some(known) = self.reached.get(&key) {
            return Ok(*known);
        }
        let reached = if has_commit(repo, commit, b)? {
            let contains = format!("--contains={commit}");
            let args =
                ["for-each-ref", "--count=1", &contains, "--format=%(refname)", "refs/heads", "refs/remotes/origin"];
            Some(!need(repo, &args, &[], None, b)?.trim().is_empty())
        } else {
            None
        };
        self.reached.insert(key, reached);
        Ok(reached)
    }
}

/// Whether `sha` names a commit in this repo.
pub fn has_commit(dir: &Path, sha: &str, b: &Budget) -> Result<bool, NoAnswer> {
    Ok(out(dir, &["cat-file", "-e", &format!("{sha}^{{commit}}")], &[], None, b)?.is_some())
}

/// Fetches a PR's head and its base into FETCH_HEAD; the head it fetched.
pub fn fetch_pr(dir: &Path, number: i64, base: &str, b: &Budget) -> Result<Option<String>, NoAnswer> {
    let head = format!("refs/pull/{number}/head");
    let base = format!("refs/heads/{base}");
    out(dir, &["fetch", "--no-tags", "-q", "origin", &head, &base], &[], None, b)?;
    let text = std::fs::read_to_string(
        out(dir, &["rev-parse", "--path-format=absolute", "--git-path", "FETCH_HEAD"], &[], None, b)?
            .unwrap_or_default()
            .trim(),
    )
    .unwrap_or_default();
    Ok(text.lines().next().and_then(|l| l.split_whitespace().next()).map(str::to_string))
}

/// Whether an object directory reads further stores (`info/alternates`): what git judges with it then rests on
/// objects nobody named.
pub fn reads_others(objects: &Path) -> bool {
    objects.join("info").join("alternates").exists()
}

enum Filters {
    /// The path's attributes normalise the bytes, as `git add` does.
    Path,
    /// A link target, stored as it is.
    None,
}

/// The blob id of `bytes` at `path`; written to the store `write` names when given.
fn hash(
    dir: &Path,
    path: &str,
    bytes: &[u8],
    filters: Filters,
    write: Option<&Env>,
    b: &Budget,
) -> Result<String, NoAnswer> {
    if !b.spend(bytes.len() as u64) {
        return Err(NoAnswer::OutOfTime);
    }
    let path_arg = format!("--path={path}");
    let mut args = vec!["hash-object"];
    if write.is_some() {
        args.push("-w");
    }
    match filters {
        Filters::Path => args.push(&path_arg),
        Filters::None => args.push("--no-filters"),
    }
    args.push("--stdin");
    Ok(need(dir, &args, write.unwrap_or(&[]), Some(bytes), b)?.trim().to_string())
}

type Env = [(&'static str, OsString)];

fn run(
    dir: &Path,
    args: &[&str],
    env: &Env,
    stdin: Option<&[u8]>,
    b: &Budget,
) -> Result<std::process::Output, NoAnswer> {
    let deadline = b.left().ok_or(NoAnswer::OutOfTime)?;
    let io = GitIo { env: env.to_vec(), stdin, deadline, max_out: b.bytes_left(), isolated: true, ..GitIo::default() };
    match git_with(dir, args, &io) {
        Ok(o) => {
            b.spend(o.stdout.len() as u64);
            Ok(o)
        }
        Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::FileTooLarge) => {
            Err(NoAnswer::OutOfTime)
        }
        Err(_) => Err(NoAnswer::Unreadable),
    }
}

/// git's stdout when it succeeds; `None` when it says no.
fn out(dir: &Path, args: &[&str], env: &Env, stdin: Option<&[u8]>, b: &Budget) -> Result<Option<String>, NoAnswer> {
    let o = run(dir, args, env, stdin, b)?;
    Ok(o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned()))
}

/// git's stdout, which it must give.
fn need(dir: &Path, args: &[&str], env: &Env, stdin: Option<&[u8]>, b: &Budget) -> Result<String, NoAnswer> {
    out(dir, args, env, stdin, b)?.ok_or(NoAnswer::Unreadable)
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// A proposal's objects, written to a scratch store that reads the caller's repo as an alternate, until the change
/// is reserved and they are kept.
#[derive(Clone, Debug)]
pub struct Staged {
    scratch: Arc<Scratch>,
    repo: PathBuf,
}

impl PartialEq for Staged {
    fn eq(&self, other: &Staged) -> bool {
        self.scratch.0 == other.scratch.0
    }
}

impl Eq for Staged {}

impl Staged {
    fn new(repo: &Path) -> Result<Staged, NoAnswer> {
        let scratch = Scratch::new()?;
        std::fs::create_dir(scratch.0.join("objects")).map_err(|_| NoAnswer::Unreadable)?;
        Ok(Staged { scratch: Arc::new(scratch), repo: repo.to_path_buf() })
    }

    fn dir(&self) -> &Path {
        &self.scratch.0
    }

    /// The scratch store's object directory.
    pub fn objects(&self) -> PathBuf {
        self.dir().join("objects")
    }

    /// git writing to the scratch store, reading the caller's repo besides.
    fn env(&self) -> Vec<(&'static str, OsString)> {
        vec![
            ("GIT_OBJECT_DIRECTORY", self.objects().into_os_string()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", self.repo.clone().into_os_string()),
        ]
    }

    /// Copies the staged objects into the caller's repo, each one whole or not at all (written beside its place,
    /// then linked into it; one already there is left as it is): the reservation names them.
    pub fn keep(&self) -> Result<(), NoAnswer> {
        let Ok(fans) = std::fs::read_dir(self.objects()) else { return Ok(()) };
        for fan in fans.flatten() {
            let name = fan.file_name();
            let Some(fan_name) = name.to_str().filter(|n| n.len() == 2) else { continue };
            let into = self.repo.join(fan_name);
            for obj in std::fs::read_dir(fan.path()).map_err(|_| NoAnswer::Unreadable)?.flatten() {
                let target = into.join(obj.file_name());
                if target.exists() {
                    continue;
                }
                std::fs::create_dir_all(&into).map_err(|_| NoAnswer::Unreadable)?;
                let tmp = into.join(format!("tmp_obj_loom_{}", nonce()));
                std::fs::copy(obj.path(), &tmp).map_err(|_| NoAnswer::Unreadable)?;
                let linked = std::fs::hard_link(&tmp, &target);
                let _ = std::fs::remove_file(&tmp);
                match linked {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(_) => return Err(NoAnswer::Unreadable),
                }
            }
        }
        Ok(())
    }
}

/// A private folder (an index, scratch objects), removed when dropped. Its name is never reused: a hook killed
/// before it removed its folder leaves one no later hook collides with, and a later hook removes it.
#[derive(Debug)]
struct Scratch(PathBuf);

const SCRATCH_PREFIX: &str = "loom-claim-";
/// A scratch folder older than this belongs to a hook that is gone: no hook lives past its runtime's timeout.
const SCRATCH_STALE: Duration = Duration::from_secs(3600);

impl Scratch {
    fn new() -> Result<Scratch, NoAnswer> {
        static SWEPT: std::sync::Once = std::sync::Once::new();
        SWEPT.call_once(sweep_stale);
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        for _ in 0..8 {
            let dir = std::env::temp_dir().join(format!("{SCRATCH_PREFIX}{}", nonce()));
            match builder.create(&dir) {
                Ok(()) => return Ok(Scratch(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(NoAnswer::Unreadable),
            }
        }
        Err(NoAnswer::Unreadable)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A name part no other process or call picks: random bytes from the system, else the process and a counter (a name
/// taken is skipped).
fn nonce() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let mut bytes = [0u8; 12];
    match crate::sys::random(&mut bytes) {
        Ok(()) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
        Err(_) => format!("{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)),
    }
}

/// Removes this user's scratch folders that outlived their hook.
fn sweep_stale() {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else { return };
    for e in entries.flatten() {
        if !e.file_name().to_str().is_some_and(|n| n.starts_with(SCRATCH_PREFIX)) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(e.path()) else { continue };
        let stale = meta.modified().ok().and_then(|m| m.elapsed().ok()).is_some_and(|age| age > SCRATCH_STALE);
        if meta.file_type().is_dir() && stale && own::owned_by_me(&meta) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    use super::{Budget, Since, Tree, conflicts_on, since};

    fn git(dir: &Path, args: &[&str]) -> String {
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

    fn commit(dir: &Path, text: &str) -> String {
        std::fs::write(dir.join("f"), text).unwrap();
        git(dir, &["commit", "-qam", text]);
        git(dir, &["rev-parse", "HEAD"])
    }

    /// A scratch repo, removed when dropped.
    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn scratch_repo(name: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("loom-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        git(&dir, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("f"), "base\n").unwrap();
        git(&dir, &["add", "f"]);
        git(&dir, &["commit", "-qm", "base"]);
        Repo(dir)
    }

    fn tree_on(repo: &Path, branch: &str, head: String) -> Tree {
        Tree {
            dir: repo.to_path_buf(),
            objects: repo.join(".git/objects"),
            branch: Some(branch.into()),
            head,
            tree: String::new(),
            changes: Vec::new(),
            staged: None,
        }
    }

    #[test]
    fn a_commit_reservation_is_judged_at_a_tip_that_moved_past_it() {
        let repo = scratch_repo("since-moved");
        let dir = &repo.0;
        git(dir, &["switch", "-qc", "rival"]);
        let reserved = commit(dir, "reserved\n");
        let blob = git(dir, &["rev-parse", "HEAD:f"]);
        let tip = commit(dir, "later\n");
        let tip_tree = git(dir, &["rev-parse", "HEAD^{tree}"]);
        git(dir, &["switch", "-q", "main"]);
        let ours = tree_on(dir, "main", commit(dir, "mine\n"));
        let b = Budget::new(Duration::from_secs(10), u64::MAX);
        let judge = |c: Option<&str>| since(&ours, "f", Some(&blob), None, c, Some("rival"), &b).unwrap();
        assert_eq!(judge(Some(&reserved)), Since::Tip { head: tip, tree: tip_tree });
        assert_eq!(judge(None), Since::Unknown, "an edit reservation names no commit");
    }

    #[test]
    fn a_rewritten_branch_is_judged_as_reserved() {
        let repo = scratch_repo("since-rewritten");
        let dir = &repo.0;
        git(dir, &["switch", "-qc", "rival"]);
        let reserved = commit(dir, "reserved\n");
        let blob = git(dir, &["rev-parse", "HEAD:f"]);
        git(dir, &["reset", "-q", "--hard", "main"]);
        commit(dir, "rewritten\n");
        git(dir, &["switch", "-q", "main"]);
        let ours = tree_on(dir, "main", commit(dir, "mine\n"));
        let b = Budget::new(Duration::from_secs(10), u64::MAX);
        let got = since(&ours, "f", Some(&blob), None, Some(&reserved), Some("rival"), &b).unwrap();
        assert_eq!(got, Since::Unknown);
    }

    #[test]
    fn a_conflict_counts_when_any_path_it_involves_is_mine() {
        let rename_delete =
            "b058\0g\0\02\0g\0f\0CONFLICT (rename/delete)\0f renamed to g in ren, but deleted in del.\n\0";
        let elsewhere = "b058\0h\0\01\0h\0CONFLICT (contents)\0Merge conflict in h\n\0";
        let merged_only = "b058\0\01\0f\0Auto-merging\0Auto-merging f\n\0";
        let cases: &[(&str, &str, &[&str], bool)] = &[
            ("a rival renamed my deleted file away", rename_delete, &["f"], true),
            ("the conflicted name is mine", rename_delete, &["g"], true),
            ("a conflict in a file I don't change", elsewhere, &["f"], false),
            ("an auto-merge is no conflict", merged_only, &["f"], false),
            ("a name with a tab", "b058\0a\tb\0\0", &["a\tb"], true),
        ];
        for (case, out, mine, want) in cases {
            assert_eq!(!conflicts_on(out, mine).is_empty(), *want, "{case}");
        }
    }
}
