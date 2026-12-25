//! Where a configured repo's clone is when `[gh] clones` has none: a checkout loom has seen, the working folder of
//! one of its runs or sessions, whose origin names the repo. The clone is that checkout's common git dir's
//! worktree, so a linked worktree leads to its main clone. Each answer is kept in meta and loaded with the config.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::GhConfig;
use super::release::{git, remote_slug};
use crate::clock::Ts;
use crate::error::Result;
use crate::store::{Reader, RunQuery, Tx};

/// `gh.clone.<name>`: the clone loom found for repo `name`.
const FOUND: &str = "gh.clone.";
/// The last look: when it was and which repos it looked for, so the next one reads only folders seen since.
const LOOKED: &str = "gh.clone_looked";

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Looked {
    at: Ts,
    missing: Vec<String>,
}

/// One look for missing clones: what it found, and what to remember of it.
#[derive(Debug)]
pub struct Look {
    pub found: Vec<(String, PathBuf)>,
    looked: Looked,
    /// Checkouts it read: none means nothing new to remember.
    read: usize,
}

/// The clones loom found earlier that are still checkouts, by repo name.
pub fn remembered(r: &dyn Reader) -> Result<BTreeMap<String, PathBuf>> {
    Ok(r.meta_prefix(FOUND)?
        .into_iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(FOUND)?.to_string(), PathBuf::from(v))))
        .filter(|(_, dir)| dir.join(".git").exists())
        .collect())
}

/// The configured repos with no clone, configured or found: `(name, owner/name)`.
pub fn missing(gh: &GhConfig) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = gh
        .repos
        .values()
        .filter_map(|entry| {
            let name = GhConfig::repo_name(entry);
            let has = gh.clone_dir(name).is_ok_and(|d| d.join(".git").exists());
            (!has).then(|| Some((name.to_string(), gh.repo_full(entry).ok()?))).flatten()
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Looks for the missing clones in the folders loom's runs and sessions worked in: all of them the first time, or
/// when the missing repos changed, else only those started since the last look. None when no clone is missing.
pub fn look(r: &dyn Reader, gh: &GhConfig, now: Ts) -> Result<Option<Look>> {
    let missing = missing(gh);
    if missing.is_empty() {
        return Ok(None);
    }
    let names: Vec<String> = missing.iter().map(|(n, _)| n.clone()).collect();
    let last: Option<Looked> = r.meta(LOOKED)?.and_then(|v| serde_json::from_str(&v).ok());
    let since = last.filter(|l| l.missing == names).map(|l| l.at);
    // A run's or session's folder is set when it starts, so only those started since bring new folders.
    let mut folders = BTreeSet::new();
    for run in r.runs(&RunQuery { started_after: since, ..Default::default() })? {
        folders.extend(run.cwd);
    }
    let epoch = Ts::from_unix_ms(0);
    for s in r.sessions_since(since.unwrap_or(epoch))? {
        if since.is_none_or(|at| s.started_at >= at) {
            folders.extend(s.cwd);
        }
    }
    let roots: BTreeSet<PathBuf> = folders.iter().filter_map(|f| checkout_root(Path::new(f))).collect();
    let mut found = Vec::new();
    let mut read = 0;
    for root in &roots {
        if found.len() == missing.len() {
            break;
        }
        read += 1;
        let Some(slug) = origin_slug(gh, root) else { continue };
        let Some((name, _)) = missing.iter().find(|(_, full)| full.eq_ignore_ascii_case(&slug)) else { continue };
        if found.iter().any(|(n, _)| n == name) {
            continue;
        }
        if let Some(clone) = main_clone(root) {
            found.push((name.clone(), clone));
        }
    }
    Ok(Some(Look { found, looked: Looked { at: now, missing: names }, read }))
}

/// Remembers what a look found, and that it looked.
pub fn keep(tx: &mut dyn Tx, look: &Look) -> Result<()> {
    for (name, dir) in &look.found {
        tx.set_meta(&format!("{FOUND}{name}"), &dir.to_string_lossy())?;
    }
    if worth_keeping(look) {
        let looked = serde_json::to_string(&look.looked).map_err(|e| crate::error::Error::internal(e.to_string()))?;
        tx.set_meta(LOOKED, &looked)?;
    }
    Ok(())
}

/// Whether a look has anything to write.
pub fn worth_keeping(look: &Look) -> bool {
    look.read > 0 || !look.found.is_empty()
}

/// The checkout `dir` is in: the nearest folder up from it with a `.git`.
fn checkout_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|a| a.join(".git").exists()).map(Path::to_path_buf)
}

/// The `owner/name` origin names, as configured (`insteadOf` rewrites are how it is reached, not what it is).
fn origin_slug(gh: &GhConfig, root: &Path) -> Option<String> {
    let url = git(root, &["config", "--get", "remote.origin.url"]).ok()?;
    remote_slug(gh, url.trim())
}

/// The clone a checkout belongs to: the folder holding its common git dir (a linked worktree's main clone).
fn main_clone(root: &Path) -> Option<PathBuf> {
    let common = git(root, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).ok()?;
    let common = PathBuf::from(common.trim());
    let clone = common.parent().filter(|_| common.file_name().is_some_and(|f| f == ".git"))?;
    clone.join(".git").exists().then(|| clone.to_path_buf())
}
