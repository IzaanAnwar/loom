//! The hooks' side of claims before edits (`ops::file_claim`): which file an edit tool is about to change and what
//! it would leave there, and what a `git commit` is about to record. Anything that can't be read (no git worktree,
//! a detached HEAD, a file too large to judge) is let through unjudged.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::{coord, shell};
use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::file_claim::{self, By, Edit, Verdict};
use crate::error::Result;
use crate::gh::cmd::{GIT_DEADLINE, git};

/// Larger files are claimed unjudged: reading and merging them would slow every edit.
const JUDGED_MAX: u64 = 2 * 1024 * 1024;
/// A commit of more files than this is let through unjudged: a sweeping change (a rename, a format run) is settled
/// at review, not file by file in a hook.
const COMMIT_FILES_MAX: usize = 200;
/// `git commit` options that take a value, so the word after them is no pathspec.
const VALUED: &[&str] = &[
    "-m",
    "--message",
    "-F",
    "--file",
    "-C",
    "--reuse-message",
    "-c",
    "--reedit-message",
    "-t",
    "--template",
    "--author",
    "--date",
    "--fixup",
    "--squash",
    "--trailer",
    "--cleanup",
];
/// What a merge, rebase, cherry-pick or revert in progress leaves in the git dir: its commit settles a conflict
/// git already found, and is never judged.
const IN_PROGRESS: &[&str] = &["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD", "rebase-merge", "rebase-apply"];

/// The refusal for an edit tool's call (Write, Edit, MultiEdit, NotebookEdit) whose change git could not merge with
/// a rival's; `None` lets it through, claiming the file.
pub(super) fn on_edit(app: &mut App, tool: &str, input: &Value, cwd: &str) -> Result<Option<String>> {
    let Some(file) = input.get("file_path").or_else(|| input.get("notebook_path")).and_then(Value::as_str) else {
        return Ok(None);
    };
    let file = Path::new(cwd).join(file);
    let Some((dir, branch)) = worktree(file.parent().unwrap_or(Path::new(cwd))) else { return Ok(None) };
    let Some(path) = file.strip_prefix(&dir).ok().and_then(Path::to_str).map(str::to_string) else { return Ok(None) };
    let proposed = proposed(tool, input, &file);
    judge(app, vec![(dir, branch, path, proposed)], By::Edit)
}

/// The refusal for a `git commit` in `command` whose content git could not merge with a rival's; `None` lets it
/// through. The backstop for edits made by shell commands, which no edit tool's hook sees.
pub(super) fn on_commit(app: &mut App, command: &str, cwd: &str) -> Result<Option<String>> {
    for (dir, working) in commits(command, cwd) {
        let Some((top, branch)) = worktree(Path::new(&dir)) else { continue };
        if in_progress(&top) {
            continue;
        }
        let files = changed(&top, working);
        if files.len() > COMMIT_FILES_MAX {
            continue;
        }
        let edits = files
            .into_iter()
            .map(|path| {
                let proposed = match working {
                    true => read(&top.join(&path)),
                    false => staged(&top, &path),
                };
                (top.clone(), branch.clone(), path, proposed)
            })
            .collect();
        if let Some(text) = judge(app, edits, By::Commit)? {
            return Ok(Some(text));
        }
    }
    Ok(None)
}

type Change = (PathBuf, String, String, Option<String>);

/// Judges the changes in one read, records each verdict, and returns the first refusal.
fn judge(app: &mut App, changes: Vec<Change>, by: By) -> Result<Option<String>> {
    if changes.is_empty() {
        return Ok(None);
    }
    let edits: Vec<Edit> = app.read(|_, ctx| {
        let repo = |dir: &Path| super::repo_in(ctx, &dir.display().to_string());
        Ok(changes
            .into_iter()
            .filter_map(|(dir, branch, path, proposed)| {
                Some(Edit { repo: repo(&dir)?, dir, branch, path, proposed, by })
            })
            .collect())
    })?;
    let verdicts = app.read(|r, ctx| file_claim::judge_all(r, ctx, &edits))?;
    app.write(Source::Hook, |tx, ctx| {
        for (e, v) in edits.iter().zip(&verdicts) {
            file_claim::record(tx, ctx, e, v)?;
        }
        Ok(())
    })?;
    Ok(verdicts.into_iter().find_map(|v| match v {
        Verdict::Refused { text, .. } => Some(text),
        Verdict::Free => None,
    }))
}

/// The worktree top and branch `dir` is in; `None` outside git or on a detached HEAD.
fn worktree(dir: &Path) -> Option<(PathBuf, String)> {
    let top = text(dir, &["rev-parse", "--show-toplevel"])?;
    let branch = text(dir, &["symbolic-ref", "--short", "-q", "HEAD"])?;
    Some((PathBuf::from(top), branch))
}

/// The file as the tool would leave it; `None` when that can't be known (a notebook cell, an old string that isn't
/// there, which the tool itself then refuses, or a file too large to judge).
fn proposed(tool: &str, input: &Value, file: &Path) -> Option<String> {
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    if tool == "Write" {
        return str_of(input, "content");
    }
    let edits: Vec<&Value> = match tool {
        "Edit" => vec![input],
        "MultiEdit" => input.get("edits")?.as_array()?.iter().collect(),
        _ => return None,
    };
    let mut body = read(file).unwrap_or_default();
    for e in edits {
        let (old, new) = (str_of(e, "old_string")?, str_of(e, "new_string")?);
        if old.is_empty() || !body.contains(&old) {
            return None;
        }
        body = match e.get("replace_all").and_then(Value::as_bool).unwrap_or(false) {
            true => body.replace(&old, &new),
            false => body.replacen(&old, &new, 1),
        };
    }
    Some(body)
}

/// A text file's content, when it is small enough to judge; empty when it doesn't exist yet.
fn read(file: &Path) -> Option<String> {
    match std::fs::metadata(file) {
        Ok(m) if m.len() > JUDGED_MAX => None,
        Ok(_) => String::from_utf8(std::fs::read(file).ok()?).ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(String::new()),
        Err(_) => None,
    }
}

/// The staged content of `path`; empty when the commit deletes it.
fn staged(top: &Path, path: &str) -> Option<String> {
    let out = git(top, &["cat-file", "-p", &format!(":{path}")], GIT_DEADLINE).ok()?;
    match out.status.success() {
        true => String::from_utf8(out.stdout).ok().filter(|b| b.len() as u64 <= JUDGED_MAX),
        false => Some(String::new()),
    }
}

/// The files the commit records: staged ones, or with `-a` or a pathspec every changed tracked file (a superset of
/// the pathspec's).
fn changed(top: &Path, working: bool) -> Vec<String> {
    let args: &[&str] = match working {
        true => &["diff", "--name-only", "HEAD"],
        false => &["diff", "--cached", "--name-only"],
    };
    text(top, args).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default()
}

fn in_progress(top: &Path) -> bool {
    IN_PROGRESS.iter().any(|name| text(top, &["rev-parse", "--git-path", name]).is_some_and(|p| top.join(p).exists()))
}

/// Each `git commit` in the line: the directory it runs in, and whether it records the working tree (`-a`, or a
/// pathspec) rather than what is staged.
fn commits(command: &str, cwd: &str) -> Vec<(String, bool)> {
    let simples = shell::expand(command);
    coord::walk(&simples, cwd)
        .into_iter()
        .filter_map(|(s, dir)| {
            let Some(("commit", args)) = shell::git_sub(&s.words) else { return None };
            let dir = coord::git_dir(&s.words, Some(&dir)).unwrap_or(dir);
            Some((dir, records_working_tree(args)))
        })
        .collect()
}

fn records_working_tree(args: &[String]) -> bool {
    let mut valued = false;
    for a in args {
        if std::mem::take(&mut valued) {
            continue;
        }
        if a == "--" {
            return true;
        }
        if a == "--all" || (a.starts_with('-') && !a.starts_with("--") && a[1..].starts_with('a')) {
            return true;
        }
        if VALUED.contains(&a.as_str()) {
            valued = true;
            continue;
        }
        if !a.starts_with('-') {
            return true;
        }
    }
    false
}

fn text(dir: &Path, args: &[&str]) -> Option<String> {
    let out = git(dir, args, GIT_DEADLINE).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_records_the_working_tree_with_all_or_a_pathspec() {
        let words = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        for (args, working) in [
            ("-m fix", false),
            ("-am fix", true),
            ("-a -m fix", true),
            ("--all -m fix", true),
            ("-m fix src/app.rs", true),
            ("-m fix -- src/app.rs", true),
            ("--author me -m fix", false),
            ("--amend --no-edit", false),
            ("-F msg.txt", false),
        ] {
            assert_eq!(records_working_tree(&words(args)), working, "{args}");
        }
    }

    #[test]
    fn an_edit_is_applied_to_the_file_as_the_tool_would() {
        let dir = std::env::temp_dir().join(format!("loom-proposed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.rs");
        std::fs::write(&file, "one\ntwo\none\n").unwrap();
        let edit = |input: Value| proposed("Edit", &input, &file);
        assert_eq!(edit(serde_json::json!({"old_string": "one", "new_string": "1"})).unwrap(), "1\ntwo\none\n");
        assert_eq!(
            edit(serde_json::json!({"old_string": "one", "new_string": "1", "replace_all": true})).unwrap(),
            "1\ntwo\n1\n"
        );
        assert_eq!(
            edit(serde_json::json!({"old_string": "three", "new_string": "3"})),
            None,
            "not there: the tool refuses it"
        );
        let multi = serde_json::json!({"edits": [{"old_string": "two", "new_string": "2"}, {"old_string": "2", "new_string": "II"}]});
        assert_eq!(proposed("MultiEdit", &multi, &file).unwrap(), "one\nII\none\n");
        assert_eq!(proposed("Write", &serde_json::json!({"content": "x"}), &file).unwrap(), "x");
        assert_eq!(proposed("NotebookEdit", &serde_json::json!({"new_source": "x"}), &file), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
