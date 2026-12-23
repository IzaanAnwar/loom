//! Session work binds to items through what it touches: a commit, push or worktree on a `<key>-n-…` branch, or a
//! commit whose subject names the item, is that item's activity even when no run is bound to it.

use serde_json::Value;

use crate::config::Config;
use crate::domain::event::{NewEvent, ty};
use crate::domain::item_key::{self, ItemKeys};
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
    let keys = ItemKeys::load(cfg, r)?;
    let mut candidates: Vec<String> = Vec::new();
    if let Some(b) = branch {
        let b = b.trim_start_matches("refs/heads/");
        let b = b.rsplit_once(':').map_or(b, |(_, to)| to.trim_start_matches("refs/heads/"));
        candidates.extend(keys.from_branch(b));
    }
    if ev.kind == ty::GIT_COMMIT
        && let Some(msg) = ev.data.get("message").and_then(Value::as_str)
    {
        candidates.extend(link::work_from_title(msg, &keys));
        candidates.extend(link::work_from_text(msg, &keys, link::PR_KEYWORDS));
    }
    Ok(item_key::resolve_all(r, candidates)?.into_iter().next())
}

/// The item a branch is named for (`<key>-n-…`), as its id now, when it exists.
pub fn branch_work(r: &dyn Reader, cfg: &Config, branch: &str) -> Result<Option<String>> {
    match ItemKeys::load(cfg, r)?.from_branch(branch.trim_start_matches("refs/heads/")) {
        Some(id) => item_key::resolve(r, &id),
        None => Ok(None),
    }
}
