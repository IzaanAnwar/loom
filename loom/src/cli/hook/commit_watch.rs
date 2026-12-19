use serde::{Deserialize, Serialize};

use super::{Input, coord, system};
use crate::cli::app::App;
use crate::clock::{Clock, SystemClock};
use crate::domain::model::Source;
use crate::domain::ops::{self, call};
use crate::error::Result;
use crate::store::Tx;

const PRE_HEAD: &str = "hook.pre_head.";
const BACKGROUND_HEAD: &str = "hook.background_head.";
const BACKGROUND_TTL_SECS: i64 = 24 * 3600;

#[derive(Deserialize, Serialize)]
pub(super) struct Watch {
    start: i64,
    heads: Vec<(String, Option<String>)>,
    /// The branch each of `heads` had at launch, by index.
    #[serde(default)]
    branches: Vec<Option<String>>,
}

impl Watch {
    /// The commits made since the watch started: on HEAD, and on the launch branch's tip when the checkout moved
    /// to another branch before the scan (a background job's commits stay on the branch it ran on).
    fn commits(self) -> Vec<(String, String, Option<String>)> {
        let mut commits: Vec<(String, String, Option<String>)> = Vec::new();
        for (i, (dir, old)) in self.heads.into_iter().enumerate() {
            let current = system::current_branch(&dir);
            let mut tips = Vec::new();
            if let Some(launched) = self.branches.get(i).cloned().flatten().filter(|b| Some(b) != current.as_ref()) {
                tips.push((system::branch_head(&dir, &launched), Some(launched)));
            }
            tips.push((system::head(&dir), current));
            for (tip, branch) in tips {
                let Some(new) = tip.filter(|n| Some(n) != old.as_ref()) else { continue };
                for sha in system::new_commits(&dir, old.as_deref(), &new, self.start) {
                    if !commits.iter().any(|(_, s, _)| *s == sha) {
                        commits.push((dir.clone(), sha, branch.clone()));
                    }
                }
            }
        }
        commits
    }
}

#[derive(Deserialize, Serialize)]
struct BackgroundWatch {
    tool_use_id: String,
    watch: Watch,
}

/// Watches the repos `command` commits in. Returns the background watches that aged out, for the caller to scan.
pub(super) fn start(app: &mut App, tool: &str, command: &str, cwd: &str) -> Result<Vec<Watch>> {
    let heads: Vec<_> = coord::commit_dirs(command, cwd)
        .into_iter()
        .map(|dir| {
            let head = system::head(&dir);
            (dir, head)
        })
        .collect();
    if heads.is_empty() {
        return Ok(Vec::new());
    }
    let branches = heads.iter().map(|(dir, _)| system::current_branch(dir)).collect();
    // Git stamps commits with the wall clock, even when loom's clock is fixed.
    let watch = Watch { start: SystemClock.now().unix_ms() / 1000, heads, branches };
    app.write(Source::Hook, |tx, _| {
        for (key, value) in tx.meta_prefix(PRE_HEAD)? {
            if serde_json::from_str::<Watch>(&value).is_ok_and(|w| w.start >= watch.start - 3600) {
                continue;
            }
            tx.delete_meta(&key)?;
        }
        let mut stale = Vec::new();
        for (key, value) in tx.meta_prefix(BACKGROUND_HEAD)? {
            let saved = serde_json::from_str::<BackgroundWatch>(&value).ok();
            if saved.as_ref().is_some_and(|s| s.watch.start >= watch.start - BACKGROUND_TTL_SECS) {
                continue;
            }
            tx.delete_meta(&key)?;
            if let Some(saved) = saved {
                call::finish(tx, &saved.tool_use_id)?;
                stale.push(saved.watch);
            }
        }
        tx.set_meta(&format!("{PRE_HEAD}{tool}"), &serde_json::to_string(&watch)?)?;
        Ok(stale)
    })
}

fn session_prefix(session: &str) -> String {
    format!("{BACKGROUND_HEAD}{}:{session}:", session.len())
}

fn take(tx: &mut dyn Tx, key: &str) -> Result<Option<String>> {
    let watch = tx.meta(key)?;
    if watch.is_some() {
        tx.delete_meta(key)?;
    }
    Ok(watch)
}

pub(super) fn finish(
    tx: &mut dyn Tx,
    input: &Input,
    started: Option<&str>,
    ended: Option<&str>,
) -> Result<Option<Watch>> {
    let Some(session) = input.session_id.as_deref() else { return Ok(None) };
    if let Some(job) = ended {
        let job_key = format!("{}{job}", session_prefix(session));
        if let Some(raw) = take(tx, &job_key)? {
            let saved: BackgroundWatch = serde_json::from_str(&raw)?;
            call::finish(tx, &saved.tool_use_id)?;
            return Ok(Some(saved.watch));
        }
        return Ok(None);
    }
    let Some(tool_use_id) = input.tool_use_id.as_deref() else { return Ok(None) };
    let Some(raw) = take(tx, &format!("{PRE_HEAD}{tool_use_id}"))? else { return Ok(None) };
    let watch: Watch = serde_json::from_str(&raw)?;
    if let Some(job) = started {
        let saved = BackgroundWatch { tool_use_id: tool_use_id.to_string(), watch };
        tx.set_meta(&format!("{}{job}", session_prefix(session)), &serde_json::to_string(&saved)?)?;
        return Ok(None);
    }
    Ok(Some(watch))
}

/// At session end: the session's background watches whose job end was never polled, removed, for the caller to
/// scan. Every commit their jobs made exists by now.
pub(super) fn forget(tx: &mut dyn Tx, session: &str) -> Result<Vec<Watch>> {
    let mut left = Vec::new();
    for (key, value) in tx.meta_prefix(&session_prefix(session))? {
        tx.delete_meta(&key)?;
        if let Ok(saved) = serde_json::from_str::<BackgroundWatch>(&value) {
            call::finish(tx, &saved.tool_use_id)?;
            left.push(saved.watch);
        }
    }
    Ok(left)
}

/// Flags each commit the watches saw that weakens tests (once per commit) and returns a note for each new flag.
pub(super) fn scan(app: &mut App, watches: impl IntoIterator<Item = Watch>) -> Vec<String> {
    let mut notes = Vec::new();
    for (dir, sha, branch) in watches.into_iter().flat_map(Watch::commits) {
        let diff = system::commit_test_diff(&dir, &sha).unwrap_or_default();
        let findings = ops::claim_check::weakened_tests(&diff);
        if findings.is_empty() {
            continue;
        }
        let recorded = app.write(Source::Hook, |tx, ctx| {
            let work = match branch.as_deref() {
                Some(b) => ops::bind::branch_work(&*tx, ctx.cfg, b)?,
                None => None,
            };
            ops::claim_check::record_weakened(tx, ctx, work.as_deref(), Some(&sha), &findings)
        });
        match recorded {
            Ok(false) => continue,
            Ok(true) => {}
            Err(e) => crate::errln!("loom hook: test check: {}", e.message),
        }
        notes.push(format!(
            "loom: commit {sha} weakens tests ({}); the item's card shows it until a review passes on a later commit",
            findings.join("; ")
        ));
    }
    notes
}
