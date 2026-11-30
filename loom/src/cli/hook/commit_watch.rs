use serde::{Deserialize, Serialize};

use super::{Input, coord, system};
use crate::cli::app::App;
use crate::clock::{Clock, SystemClock};
use crate::domain::{model::Source, ops::call};
use crate::error::Result;
use crate::store::Tx;

const PRE_HEAD: &str = "hook.pre_head.";
const BACKGROUND_HEAD: &str = "hook.background_head.";

#[derive(Deserialize, Serialize)]
pub(super) struct Watch {
    start: i64,
    heads: Vec<(String, Option<String>)>,
}

impl Watch {
    pub(super) fn commits(self) -> Vec<(String, String, Option<String>)> {
        let mut commits = Vec::new();
        for (dir, old) in self.heads {
            let Some(new) = system::head(&dir).filter(|n| Some(n) != old.as_ref()) else { continue };
            let branch = system::current_branch(&dir);
            for sha in system::new_commits(&dir, old.as_deref(), &new, self.start) {
                commits.push((dir.clone(), sha, branch.clone()));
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

pub(super) fn start(app: &mut App, tool: &str, command: &str, cwd: &str) -> Result<()> {
    let heads: Vec<_> = coord::commit_dirs(command, cwd)
        .into_iter()
        .map(|dir| {
            let head = system::head(&dir);
            (dir, head)
        })
        .collect();
    if heads.is_empty() {
        return Ok(());
    }
    // Git stamps commits with the wall clock, even when loom's clock is fixed.
    let watch = Watch { start: SystemClock.now().unix_ms() / 1000, heads };
    app.write(Source::Hook, |tx, _| {
        for (key, value) in tx.meta_prefix(PRE_HEAD)? {
            if serde_json::from_str::<Watch>(&value).is_ok_and(|w| w.start >= watch.start - 3600) {
                continue;
            }
            tx.delete_meta(&key)?;
        }
        tx.set_meta(&format!("{PRE_HEAD}{tool}"), &serde_json::to_string(&watch)?)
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

pub(super) fn forget(tx: &mut dyn Tx, session: &str) -> Result<()> {
    for (key, _) in tx.meta_prefix(&session_prefix(session))? {
        tx.delete_meta(&key)?;
    }
    Ok(())
}
