//! Where a configured repo's clone is when neither `[gh.clone_dirs]` nor `[gh] clones` has one: a checkout loom has
//! seen, the working folder of one of its runs or sessions, whose origin names the repo. The clone is that checkout's
//! common git dir's worktree, so a linked worktree leads to its main clone. Only folders in the owner's home count,
//! never one in a hidden folder there (tools' caches, scratch clones). Each answer is kept in meta and loaded with
//! the config; the found clone is what a merge gate reads a PR's commits in.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::GhConfig;
use super::cmd::{GitIo, git_with};
use super::release::remote_slug;
use crate::clock::Ts;
use crate::error::{Error, Result};
use crate::store::{Reader, RunQuery, Tx};

/// `gh.clone.<name>`: the clone loom found for repo `name`.
const FOUND: &str = "gh.clone.";
/// The checkouts already read, and the missing repos they were read for.
const READ: &str = "gh.clone_read";
/// How far back the folders of runs and sessions are read.
const WINDOW: Duration = Duration::from_secs(90 * 24 * 3600);

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
struct Read {
    missing: Vec<String>,
    roots: BTreeSet<PathBuf>,
}

/// What a look reads, from the store: the missing repos and the checkouts not read for them yet, each with when it
/// was last worked in.
#[derive(Debug)]
pub struct Plan {
    missing: Vec<(String, String)>,
    roots: BTreeMap<PathBuf, Ts>,
    read: Read,
    gone: Vec<String>,
}

/// One look's outcome: the clones found, and what to remember of it.
#[derive(Debug)]
pub struct Look {
    pub found: Vec<(String, PathBuf)>,
    read: Read,
    gone: Vec<String>,
    changed: bool,
}

/// The clones loom found earlier that are still checkouts, by repo name.
pub fn remembered(r: &dyn Reader) -> Result<BTreeMap<String, PathBuf>> {
    Ok(stored(r)?.into_iter().filter(|(_, dir)| is_checkout(dir)).collect())
}

fn stored(r: &dyn Reader) -> Result<Vec<(String, PathBuf)>> {
    Ok(r.meta_prefix(FOUND)?
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(FOUND)?.to_string(), PathBuf::from(v))))
        .collect())
}

/// The configured repos with no clone that loom may find: `(name, owner/name)`. A repo whose `[gh.clone_dirs]` is
/// set is never looked for: that setting wins whether or not the folder is there.
pub fn missing(gh: &GhConfig) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = gh
        .repos
        .values()
        .filter_map(|entry| {
            let name = GhConfig::repo_name(entry);
            let has = gh.clone_dirs.contains_key(name) || gh.clone_dir(name).is_ok_and(|d| is_checkout(&d));
            (!has).then(|| Some((name.to_string(), gh.repo_full(entry).ok()?))).flatten()
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What to look through for the missing clones: the checkouts the folders of recent runs and sessions are in, under
/// `home`, that were not read for these repos yet. None when no clone is missing.
pub fn plan(r: &dyn Reader, gh: &GhConfig, now: Ts, home: &Path) -> Result<Option<Plan>> {
    let gone: Vec<String> = stored(r)?.into_iter().filter(|(_, d)| !is_checkout(d)).map(|(n, _)| n).collect();
    let missing = missing(gh);
    if missing.is_empty() {
        return Ok((!gone.is_empty()).then(|| Plan { missing, roots: BTreeMap::new(), read: Read::default(), gone }));
    }
    let names: Vec<String> = missing.iter().map(|(n, _)| n.clone()).collect();
    let read: Read = r.meta(READ)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let read = if read.missing == names { read } else { Read { missing: names, roots: BTreeSet::new() } };
    let since = now.minus(WINDOW);
    let runs = r.runs(&RunQuery { seen_after: Some(since), ..Default::default() })?;
    let sessions = r.sessions_since(since)?;
    let runs = runs.into_iter().map(|x| (x.cwd, x.last_seen_at));
    let folders = runs.chain(sessions.into_iter().map(|s| (s.cwd, s.last_seen_at)));
    let mut roots: BTreeMap<PathBuf, Ts> = BTreeMap::new();
    for (folder, at) in folders {
        let Some(root) = folder.filter(|f| in_home(Path::new(f), home)).and_then(|f| checkout_root(Path::new(&f)))
        else {
            continue;
        };
        if !read.roots.contains(&root) {
            let last = roots.entry(root).or_insert(at);
            *last = at.max(*last);
        }
    }
    Ok(Some(Plan { missing, roots, read, gone }))
}

/// Reads each new checkout's origin and clone, outside any database transaction. Where several clones of a repo
/// turn up, the one most of its checkouts lead to wins, then the one worked in last.
pub fn look(gh: &GhConfig, plan: Plan) -> Look {
    let Plan { missing, roots, mut read, gone } = plan;
    // Per repo, per clone: how many checkouts lead to it and when one was last worked in.
    let mut seen: BTreeMap<String, BTreeMap<PathBuf, (usize, Ts)>> = BTreeMap::new();
    for (root, at) in &roots {
        let Some(slug) = origin_slug(gh, root) else { continue };
        let Some((name, _)) = missing.iter().find(|(_, full)| full.eq_ignore_ascii_case(&slug)) else { continue };
        let Some(clone) = main_clone(root) else { continue };
        let tally = seen.entry(name.clone()).or_default().entry(clone).or_insert((0, *at));
        tally.0 += 1;
        tally.1 = tally.1.max(*at);
    }
    let found = seen
        .into_iter()
        .filter_map(|(name, clones)| clones.into_iter().max_by_key(|(_, (n, at))| (*n, *at)).map(|(c, _)| (name, c)))
        .collect();
    let changed = !roots.is_empty() || !gone.is_empty();
    read.roots.extend(roots.into_keys());
    Look { found, read, gone, changed }
}

/// Remembers what a look found and read, and forgets finds that are no longer checkouts.
pub fn keep(tx: &mut dyn Tx, look: &Look) -> Result<()> {
    for name in &look.gone {
        tx.delete_meta(&format!("{FOUND}{name}"))?;
    }
    for (name, dir) in &look.found {
        tx.set_meta(&format!("{FOUND}{name}"), &dir.to_string_lossy())?;
    }
    if look.changed {
        let read = serde_json::to_string(&look.read).map_err(|e| Error::internal(e.to_string()))?;
        tx.set_meta(READ, &read)?;
    }
    Ok(())
}

/// Whether a look has anything to write.
pub fn worth_keeping(look: &Look) -> bool {
    look.changed || !look.found.is_empty()
}

/// The clone `dir` gives repo `full` (`owner/name`): a checkout whose origin names that repo on this GitHub, as the
/// look reads it, taken to its main clone when it is a linked worktree.
pub fn clone_of(gh: &GhConfig, dir: &Path, full: &str) -> Result<PathBuf> {
    if !dir.is_absolute() || !is_checkout(dir) {
        return Err(Error::usage(format!("{} is not a git checkout", dir.display())));
    }
    match origin_slug(gh, dir) {
        Some(slug) if slug.eq_ignore_ascii_case(full) => {}
        Some(slug) => {
            return Err(Error::refused(format!("{} is a clone of {slug}, not of {full}", dir.display())));
        }
        None => {
            return Err(Error::refused(format!(
                "{} has no origin on GitHub naming {full}: loom reads a PR's commits from the clone's origin",
                dir.display()
            )));
        }
    }
    main_clone(dir).ok_or_else(|| Error::usage(format!("{} is not a clone loom can read", dir.display())))
}

fn is_checkout(dir: &Path) -> bool {
    dir.join(".git").exists()
}

/// Inside `home`, and not inside a hidden folder there.
fn in_home(dir: &Path, home: &Path) -> bool {
    let Ok(rest) = dir.strip_prefix(home) else { return false };
    !rest.components().next().is_some_and(|c| c.as_os_str().to_string_lossy().starts_with('.'))
}

/// The checkout `dir` is in: the nearest folder up from it with a `.git`.
fn checkout_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|a| is_checkout(a)).map(Path::to_path_buf)
}

/// git in `dir` with none of loom's own repository variables (a hook's `GIT_DIR`).
fn read_git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git_with(dir, args, &GitIo { isolated: true, ..GitIo::default() }).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The `owner/name` origin names, as configured (`insteadOf` rewrites are how it is reached, not what it is).
fn origin_slug(gh: &GhConfig, root: &Path) -> Option<String> {
    remote_slug(gh, &read_git(root, &["config", "--get", "remote.origin.url"])?)
}

/// The clone a checkout belongs to: the folder holding its common git dir (a linked worktree's main clone).
fn main_clone(root: &Path) -> Option<PathBuf> {
    let common = PathBuf::from(read_git(root, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?);
    let clone = common.parent().filter(|_| common.file_name().is_some_and(|f| f == ".git"))?;
    is_checkout(clone).then(|| clone.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only folders in the home folder count, never one inside a hidden folder there.
    #[test]
    fn only_the_homes_own_folders_are_read() {
        let home = Path::new("/Users/me");
        assert!(in_home(Path::new("/Users/me/Work/app"), home));
        assert!(in_home(Path::new("/Users/me/src/.hidden-in-repo"), home));
        assert!(!in_home(Path::new("/Users/me/.cache/app"), home));
        assert!(!in_home(Path::new("/tmp/app"), home));
        assert!(!in_home(Path::new("/private/var/folders/x/app"), home));
        assert!(!in_home(Path::new("/Users/meow/app"), home));
    }
}
