//! CER-314: when a member's repo rules (`ops::repo_rules`) go into its context. Each member (a session's main agent,
//! or one subagent) has a window: it opens at the start, after a compaction or a clear, and every
//! `rules.reinject_every` tool calls. A repo's rules go in once per window, on the member's first edit in it (and,
//! after a compaction or every N calls, for the repo it edited last); the advice before an edit or a commit is given
//! once per repo area (top folder and file type) per window. Nothing here blocks a call.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{Input, system};
use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::{self, repo_rules, review::RepoTree};
use crate::error::Result;
use crate::store::{Reader, Tx};

const STATE: &str = "rules.";
const EVERY: &str = "rules.reinject_every";
const CHARS: &str = "rules.reinject_chars";
const STAGED_MAX: usize = 200;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct State {
    /// Tool calls since the window opened.
    #[serde(default)]
    calls: u64,
    /// Repo roots whose rules went in this window.
    #[serde(default)]
    shown: Vec<String>,
    /// Areas advised this window: `<root>\t<top folder>\t<type>`, or `<root>\tcommit`.
    #[serde(default)]
    advised: Vec<String>,
    /// Every repo root the member edited in, the latest last.
    #[serde(default)]
    edited: Vec<String>,
    /// The rules files each repo's packets and advice named: `<repo name>\t<file>`.
    #[serde(default)]
    named: Vec<String>,
}

impl State {
    fn open_window(&mut self) {
        self.calls = 0;
        self.shown.clear();
        self.advised.clear();
    }

    /// DESIGN.md counts only for a UI file: a packet names it for every change.
    fn note(&mut self, repo: &str, text: &str, ui: bool) {
        for f in repo_rules::named_files(text).into_iter().filter(|f| ui || *f != repo_rules::DESIGN) {
            let key = format!("{repo}\t{f}");
            if !self.named.contains(&key) {
                self.named.push(key);
            }
        }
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

/// The packet for the repo at `root`, and the repo's name.
fn packet_at(app: &App, root: &Path, cap: usize) -> (String, String) {
    let rules = repo_rules::load(&RepoTree::at(root), &repo_name(app, root));
    (repo_rules::packet(&rules, &[], cap), rules.name)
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

/// Records the rules files `text` names for the report check.
fn note(app: &mut App, key: &str, repo: &str, text: &str, ui: bool) -> Result<()> {
    if repo_rules::named_files(text).is_empty() {
        return Ok(());
    }
    update(app, key, |st| st.note(repo, text, ui))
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
    note(app, &key, &rules.name, &text, repo_rules::is_ui(&rel))?;
    Ok(Some(text).filter(|t| !t.is_empty()))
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
            note(app, &key, &rules.name, &text, false)?;
            out.push(text);
        }
    }
    Ok(Some(out.join("\n")).filter(|t| !t.is_empty()))
}

/// PostToolUse, in the call's own transaction: counts the call, and on the Nth opens a new window and names the
/// repo whose rules go back in (the one the member edited last).
pub fn tick(tx: &mut dyn Tx, cfg: &crate::config::Config, input: &Input) -> Result<Option<String>> {
    let Some(key) = member_key(input) else { return Ok(None) };
    let every = ops::settings::count(&*tx, cfg, EVERY)?;
    if every == 0 {
        return Ok(None);
    }
    let mut st = load(&*tx, &key)?;
    st.calls += 1;
    let due = st.calls >= every;
    let root = if due {
        st.open_window();
        st.edited.last().cloned()
    } else {
        None
    };
    if let Some(r) = &root {
        st.shown.push(r.clone());
    }
    save(tx, &key, &st)?;
    Ok(root)
}

/// The packet for the repo `tick` named.
pub fn reinject(app: &mut App, input: &Input, root: &str) -> String {
    let Some(key) = member_key(input) else { return String::new() };
    let cap = app.read(|r, ctx| Ok(cap(r, ctx.cfg))).unwrap_or(1500);
    let (text, name) = packet_at(app, Path::new(root), cap);
    if let Err(e) = note(app, &key, &name, &text, false) {
        eprintln!("loom hook: rules: {}", e.message);
    }
    text
}

/// SessionStart: a compaction or a clear opens a new window; after a compaction the rules of the repo the session
/// edited last (else of its cwd's repo) go back in.
pub fn on_session_start(app: &mut App, input: &Input, how: &str) -> Result<Option<String>> {
    if !matches!(how, "compact" | "clear") {
        return Ok(None);
    }
    let Some(key) = member_key(input) else { return Ok(None) };
    let cap = app.read(|r, ctx| Ok(cap(r, ctx.cfg)))?;
    let cwd_root =
        input.cwd.as_deref().and_then(|c| repo_rules::repo_root(Path::new(c))).map(|p| p.display().to_string());
    let root = update(app, &key, |st| {
        st.open_window();
        let root = st.edited.last().cloned().or(cwd_root).filter(|_| how == "compact");
        if let Some(r) = &root {
            st.shown.push(r.clone());
        }
        root
    })?;
    let Some(root) = root else { return Ok(None) };
    let (text, name) = packet_at(app, Path::new(&root), cap);
    note(app, &key, &name, &text, false)?;
    Ok(Some(text).filter(|t| !t.is_empty()))
}

/// The files the checkout at `root` changes against where it forked from the remote's main line, uncommitted edits
/// included; None when git can't tell.
fn diff_files(root: &Path) -> Option<Vec<String>> {
    let git = |args: &[&str]| -> Option<String> {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let base = ["origin/HEAD", "origin/release", "origin/main"]
        .iter()
        .find_map(|b| git(&["merge-base", "HEAD", b]).filter(|s| !s.is_empty()))?;
    let files = git(&["diff", "--no-ext-diff", "--name-only", &base])?;
    Some(files.lines().map(str::to_string).filter(|l| !l.is_empty()).collect())
}

/// The rules files that apply to what a member's change holds now, per repo name: for each repo it edited in whose
/// diff git can read, the files a packet for exactly the changed paths names (DESIGN.md only with a UI file in it).
/// A repo git can't read is left out, and every rules file shown there still counts (26 Nov: the check named a
/// file whose rules applied only to an edit the diff no longer had).
pub fn diff_scope(app: &mut App, session: &str, agent: &str) -> Result<DiffScope> {
    let st = app.read(|r, _| load(r, &key(session, Some(agent))))?;
    let mut out = DiffScope::new();
    for root in &st.edited {
        let root = Path::new(root);
        let Some(files) = diff_files(root) else { continue };
        let tree = RepoTree::at(root);
        let rules = repo_rules::load(&tree, &repo_name(app, root));
        let ui = files.iter().any(|f| repo_rules::is_ui(f));
        let applies: Vec<&'static str> = match files.is_empty() {
            true => Vec::new(),
            false => {
                let text = repo_rules::packet(&rules, &repo_rules::path_lines(&tree, &files), usize::MAX);
                repo_rules::named_files(&text).into_iter().filter(|f| ui || *f != repo_rules::DESIGN).collect()
            }
        };
        out.insert(rules.name, applies);
    }
    Ok(out)
}

/// The rules files that apply to a member's diff, per repo name (`diff_scope`).
pub type DiffScope = std::collections::BTreeMap<String, Vec<&'static str>>;

/// Whether a subagent's last words are its final hand-back: a SubagentHandback call, or a report that ends with its
/// "Owner needed" section. A progress note a builder ends a turn with is neither (26 Nov: the check fired on them).
pub fn is_final_report(handback: bool, text: &str) -> bool {
    handback || text.to_ascii_lowercase().contains("owner needed")
}

/// What a builder's final report misses: no "Rules followed" section, or one that leaves out rules files its
/// edits were shown and its diff still needs (`scope`). None when it edited in no repo with rules, or its report
/// names them all.
pub fn report_gap(
    r: &dyn Reader,
    session: &str,
    agent: &str,
    report: &str,
    scope: &DiffScope,
) -> Result<Option<String>> {
    let st = load(r, &key(session, Some(agent)))?;
    let touched: Vec<(String, String)> = st
        .named
        .iter()
        .filter_map(|n| n.split_once('\t'))
        .filter(|(repo, f)| scope.get(*repo).is_none_or(|applies| applies.contains(f)))
        .map(|(repo, f)| (repo.to_string(), f.to_string()))
        .collect();
    if touched.is_empty() {
        return Ok(None);
    }
    let list =
        |items: &[&(String, String)]| items.iter().map(|(r, f)| format!("{r} {f}")).collect::<Vec<_>>().join(", ");
    let all: Vec<&(String, String)> = touched.iter().collect();
    let Some(section) = repo_rules::rules_followed(report) else {
        return Ok(Some(format!("has no \"Rules followed\" section; its change touched {}", list(&all))));
    };
    let lower = section.to_ascii_lowercase();
    let missing: Vec<&(String, String)> =
        touched.iter().filter(|(_, f)| !lower.contains(&f.to_ascii_lowercase())).collect();
    Ok((!missing.is_empty()).then(|| format!("\"Rules followed\" leaves out {}", list(&missing))))
}

/// A member's window is gone with it.
pub fn forget(tx: &mut dyn Tx, session: &str, agent: Option<&str>) -> Result<()> {
    tx.delete_meta(&key(session, agent))
}
