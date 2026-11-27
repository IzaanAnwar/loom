//! Session work binds to items through what it touches: a commit, push or worktree on a `cer-n-…` branch, or a
//! commit whose subject names the item, is that item's activity even when no run is bound to it.

use serde_json::Value;

use crate::config::Config;
use crate::domain::event::{NewEvent, ty};
use crate::error::Result;
use crate::gh::link;
use crate::store::Reader;

/// The item a git event without one belongs to, if any.
pub fn git_work(r: &dyn Reader, cfg: &Config, ev: &NewEvent) -> Result<Option<String>> {
    let branch = match ev.kind.as_str() {
        ty::GIT_PUSH => ev.subject.as_deref(),
        ty::GIT_COMMIT | ty::WORKTREE_ADDED => ev.data.get("branch").and_then(Value::as_str),
        _ => return Ok(None),
    };
    let prefix = &cfg.work.prefix;
    let mut candidates: Vec<String> = Vec::new();
    if let Some(b) = branch {
        let b = b.trim_start_matches("refs/heads/");
        let b = b.rsplit_once(':').map_or(b, |(_, to)| to.trim_start_matches("refs/heads/"));
        candidates.extend(link::work_from_branch(b, prefix));
    }
    if ev.kind == ty::GIT_COMMIT
        && let Some(msg) = ev.data.get("message").and_then(Value::as_str)
    {
        candidates.extend(link::work_from_title(msg, prefix));
        candidates.extend(link::work_from_text(msg, prefix, link::PR_KEYWORDS));
    }
    for id in candidates {
        if r.work(&id)?.is_some() {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// CER-585: the item a branch is named for (`cer-n-…`), when it exists.
pub fn branch_work(r: &dyn Reader, cfg: &Config, branch: &str) -> Result<Option<String>> {
    match link::work_from_branch(branch.trim_start_matches("refs/heads/"), &cfg.work.prefix) {
        Some(id) if r.work(&id)?.is_some() => Ok(Some(id)),
        _ => Ok(None),
    }
}
