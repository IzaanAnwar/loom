//! When a member's repo rules (`ops::repo_rules`) go into its context. Each member (a session's main agent, or one
//! subagent) has a window: it opens at the start and after a compaction or a clear. A repo's rules go in once per
//! window, on the member's first edit in it or its first shell command that writes there; the advice before an edit or a commit is given once per repo area (top
//! folder and file type) per window. Nothing here blocks a call.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{Input, system};
use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::{self, repo_rules, review::RepoTree};
use crate::error::Result;
use crate::store::{Reader, Tx};

const STATE: &str = "rules.";
const CHARS: &str = "rules.reinject_chars";
const STAGED_MAX: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct State {
    /// Repo roots whose rules went in this window.
    #[serde(default)]
    shown: Vec<String>,
    /// Areas advised this window: `<root>\t<top folder>\t<type>`, or `<root>\tcommit`.
    #[serde(default)]
    advised: Vec<String>,
    /// Every repo root the member edited in, the latest last.
    #[serde(default)]
    edited: Vec<String>,
}

impl State {
    fn open_window(&mut self) {
        self.shown.clear();
        self.advised.clear();
    }
}

fn key(session: &str, agent: Option<&str>) -> String {
    match agent {
        Some(a) => format!("{STATE}{session}/{a}"),
        None => format!("{STATE}{session}"),
    }
}

fn member_key(input: &Input) -> Option<String> {
    Some(key(input.session_id.as_deref()?, input.agent_id.as_deref()))
}

fn load(r: &dyn Reader, key: &str) -> Result<State> {
    Ok(r.meta(key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

fn save(tx: &mut dyn Tx, key: &str, st: &State) -> Result<()> {
    tx.set_meta(key, &serde_json::to_string(st)?)
}

fn cap(r: &dyn Reader, app_cfg: &crate::config::Config) -> usize {
    ops::settings::count(r, app_cfg, CHARS).unwrap_or(1500) as usize
}

fn repo_name(app: &App, root: &Path) -> String {
    let dir = root.display().to_string();
    app.cfg
        .gh
        .repo_for_path(&dir)
        .or_else(|| system::origin_repo(&dir).and_then(|full| full.rsplit('/').next().map(str::to_string)))
        .or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or(dir)
}

fn edited_file(input: &Input) -> Option<&str> {
    ["file_path", "notebook_path"].iter().find_map(|k| input.tool_input.get(*k).and_then(|v| v.as_str()))
}

/// Loads the member's state, changes it and saves it in one write transaction, so hooks running side by side never
/// lose each other's marks. Saves only when something changed.
fn update<T>(app: &mut App, key: &str, f: impl FnOnce(&mut State) -> T) -> Result<T> {
    app.write(Source::Hook, |tx, _| {
        let before = load(&*tx, key)?;
        let mut st = before.clone();
        let out = f(&mut st);
        if st != before {
            save(tx, key, &st)?;
        }
        Ok(out)
    })
}

/// PreToolUse on Edit, Write, MultiEdit and NotebookEdit: the repo's rules on the member's first edit in it this
/// window, else the advice for a repo area not advised yet. One meta read when there is nothing new.
pub fn on_edit(app: &mut App, input: &Input) -> Result<Option<String>> {
    let (Some(key), Some(file)) = (member_key(input), edited_file(input)) else { return Ok(None) };
    let file = Path::new(file);
    let Some(root) = repo_rules::repo_root(file) else { return Ok(None) };
    let Some(rel) = repo_rules::relative(&root, file) else { return Ok(None) };
    let root_s = root.display().to_string();
    let top = rel.split_once('/').map(|(d, _)| d).unwrap_or("");
    let ext = rel.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let area = format!("{root_s}\t{top}\t{ext}");
    let (st, cap) = app.read(|r, ctx| Ok((load(r, &key)?, cap(r, ctx.cfg))))?;
    if st.shown.contains(&root_s) && st.advised.contains(&area) && st.edited.last() == Some(&root_s) {
        return Ok(None);
    }
    let (first, new_area) = update(app, &key, |st| {
        let first = !st.shown.contains(&root_s);
        let new_area = !st.advised.contains(&area);
        if first {
            st.shown.push(root_s.clone());
        }
        if new_area {
            st.advised.push(area.clone());
        }
        st.edited.retain(|r| r != &root_s);
        st.edited.push(root_s.clone());
        (first, new_area)
    })?;
    if !first && !new_area {
        return Ok(None);
    }
    let tree = RepoTree::at(&root);
    let rules = repo_rules::load(&tree, &repo_name(app, &root));
    let lines = repo_rules::path_lines(&tree, std::slice::from_ref(&rel));
    let text = if first {
        repo_rules::packet(&rules, &lines, cap)
    } else {
        repo_rules::advice(&rules, &rel, &lines, cap).unwrap_or_default()
    };
    Ok(Some(text).filter(|t| !t.is_empty()))
}

/// PreToolUse on a Bash call that writes in a repo: its rules, when they didn't go in this window yet. An agent that
/// edits only through the shell gets them too.
pub fn on_shell_write(app: &mut App, input: &Input, written: &[PathBuf]) -> Result<Option<String>> {
    let Some(key) = member_key(input) else { return Ok(None) };
    let mut files: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for path in written {
        if let Some(root) = repo_rules::repo_root(path) {
            let rel = repo_rules::relative(&root, path);
            files.entry(root).or_default().extend(rel);
        }
    }
    if files.is_empty() {
        return Ok(None);
    }
    let (st, cap) = app.read(|r, ctx| Ok((load(r, &key)?, cap(r, ctx.cfg))))?;
    let mut out = Vec::new();
    for (root, files) in files {
        let root_s = root.display().to_string();
        if st.shown.contains(&root_s) {
            continue;
        }
        update(app, &key, |st| {
            st.shown.push(root_s.clone());
            st.edited.retain(|r| r != &root_s);
            st.edited.push(root_s.clone());
        })?;
        let tree = RepoTree::at(&root);
        let rules = repo_rules::load(&tree, &repo_name(app, &root));
        out.push(repo_rules::packet(&rules, &repo_rules::path_lines(&tree, &files), cap));
    }
    Ok(Some(out.join("\n")).filter(|t| !t.is_empty()))
}

/// PreToolUse on a Bash call that commits: the rules for the staged files and AGENTS.md's commit sections, once
/// per repo per window.
pub fn on_commit(app: &mut App, input: &Input, dirs: &[String]) -> Result<Option<String>> {
    let Some(key) = member_key(input) else { return Ok(None) };
    let cap = app.read(|r, ctx| Ok(cap(r, ctx.cfg)))?;
    let mut out = Vec::new();
    for dir in dirs {
        let Some(root) = repo_rules::repo_root(Path::new(dir)) else { continue };
        let root_s = root.display().to_string();
        let area = format!("{root_s}\tcommit");
        let new_area = update(app, &key, |st| {
            let new = !st.advised.contains(&area);
            if new {
                st.advised.push(area.clone());
            }
            new
        })?;
        if !new_area {
            continue;
        }
        let tree = RepoTree::at(&root);
        let rules = repo_rules::load(&tree, &repo_name(app, &root));
        let staged = system::staged_files(&root_s).unwrap_or_default();
        let staged: Vec<String> = staged.into_iter().take(STAGED_MAX).collect();
        if let Some(text) = repo_rules::commit_advice(&rules, &repo_rules::path_lines(&tree, &staged), cap) {
            out.push(text);
        }
    }
    Ok(Some(out.join("\n")).filter(|t| !t.is_empty()))
}

/// SessionStart: a compaction or a clear opens a new window, so the next edit in a repo brings its rules back.
pub fn on_session_start(app: &mut App, input: &Input, how: &str) -> Result<()> {
    if !matches!(how, "compact" | "clear") {
        return Ok(());
    }
    let Some(key) = member_key(input) else { return Ok(()) };
    update(app, &key, State::open_window)
}

/// Whether a subagent's last words are its final hand-back: a SubagentHandback call, or a report that ends with its
/// "Owner needed" section. A progress note a builder ends a turn with is neither (26 Nov: the check fired on them).
pub fn is_final_report(handback: bool, text: &str) -> bool {
    handback || text.to_ascii_lowercase().contains("owner needed")
}

/// A member's window is gone with it.
pub fn forget(tx: &mut dyn Tx, session: &str, agent: Option<&str>) -> Result<()> {
    tx.delete_meta(&key(session, agent))
}
