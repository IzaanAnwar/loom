//! The hooks' side of claims before edits (`ops::file_claim`): what an edit tool or Codex's patch tool is about to
//! leave in the caller's worktree, judged and reserved before it lands and settled when the tool ends. Commits are
//! judged after the command that made them (`commit_watch`, `file_claim::made`). Whatever stops loom answering (its
//! database busy past the hook's deadline, an error) refuses the change as busy: a hook that said nothing would let
//! it through unreserved.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::patch;
use crate::cli::app::App;
use crate::domain::model::Source;
use crate::domain::ops::Ctx;
use crate::domain::ops::file_claim::own::{self, Own};
use crate::domain::ops::file_claim::{
    self, BUDGET_BYTES, BUDGET_TIME, Budget, By, Content, JUDGED_MAX, Ledger, NoAnswer, Proposal, Settle, Verdict, git,
    held,
};
use crate::error::Result;
use crate::store::{Reader, Tx};

/// The store as a hook reaches it.
pub(super) struct Hooked<'a>(pub(super) &'a mut App);

impl Ledger for Hooked<'_> {
    fn read<T>(&mut self, f: impl FnOnce(&dyn Reader, &Ctx) -> Result<T>) -> Result<T> {
        self.0.read(f)
    }

    fn write<T>(&mut self, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> Result<T> {
        self.0.write(Source::Hook, f)
    }
}

/// The hook's budget: up to the deadline its process runs under.
pub(super) fn budget(app: &App) -> Budget {
    match app.db.deadline() {
        Some(at) => Budget::until(at, BUDGET_BYTES),
        None => Budget::new(BUDGET_TIME, BUDGET_BYTES),
    }
}

/// The refusal for an edit tool's call (Write, Edit, MultiEdit) git could not merge with a live rival's version, or
/// could not judge; `None` lets it through, reserved.
pub(super) fn on_edit(app: &mut App, tool: &str, input: &Value, cwd: &str, tool_use: Option<&str>) -> Option<String> {
    answer(edit_refusal(app, tool, input, cwd, tool_use))
}

fn edit_refusal(app: &mut App, tool: &str, input: &Value, cwd: &str, tool_use: Option<&str>) -> Result<Option<String>> {
    let Some(file) = input.get("file_path").and_then(Value::as_str) else { return Ok(None) };
    let b = budget(app);
    let Some(full) = resolve(Path::new(cwd), Path::new(file)) else { return Ok(None) };
    let at = match worktree_of(&full, &b) {
        Ok(Some(at)) => at,
        Ok(None) => return Ok(None),
        Err(e) => return Ok(Some(no_answer(e))),
    };
    let Some(rel) = rel_in(&at.top, &full) else { return Ok(None) };
    let Some(content) = proposed(tool, input, &at.top, &rel) else { return Ok(None) };
    judge(app, at, vec![(rel, None, content)], By::Edit, tool_use, &b)
}

/// The refusal for a Codex patch: every file it adds, updates, moves or deletes, judged as one change in the
/// worktree of its first file.
pub(super) fn on_patch(app: &mut App, input: &Value, cwd: &str, tool_use: Option<&str>) -> Option<String> {
    answer(patch_refusal(app, input, cwd, tool_use))
}

fn patch_refusal(app: &mut App, input: &Value, cwd: &str, tool_use: Option<&str>) -> Result<Option<String>> {
    let Some(ops) = patch::text_of(input).and_then(patch::parse) else { return Ok(None) };
    let b = budget(app);
    // The worktree of the first op that is in one: an op elsewhere never decides the rest (S8).
    let mut at = None;
    for op in &ops {
        let Some(full) = resolve(Path::new(cwd), Path::new(op.path())) else { continue };
        match worktree_of(&full, &b) {
            Ok(Some(found)) => {
                at = Some(found);
                break;
            }
            Ok(None) => {}
            Err(e) => return Ok(Some(no_answer(e))),
        }
    }
    let Some(at) = at else { return Ok(None) };
    let rel = |p: &str| resolve(Path::new(cwd), Path::new(p)).and_then(|full| rel_in(&at.top, &full));
    let mut edits = Vec::new();
    for op in &ops {
        let Some(from) = rel(op.path()) else { continue };
        let before = match own::read(&at.top, &from, JUDGED_MAX) {
            Own::File { bytes, .. } => Some(String::from_utf8(bytes).ok()),
            Own::Missing => None,
            _ => return Ok(Some(file_claim::unplaceable(&format!("loom can't read {from} as a plain file")))),
        };
        let applied = match (op, &before) {
            // Codex writes an added file whether or not one is there: an overwrite.
            (patch::Op::Add { .. }, Some(_)) => op.apply(None),
            _ => op.apply(before.as_ref().map(|t| t.as_deref())),
        };
        let Some(after) = applied else {
            let why = match before {
                Some(None) => format!("{from} is not text loom can place the patch in"),
                _ => format!("loom can't place the patch's change to {from} as Codex would"),
            };
            return Ok(Some(file_claim::unplaceable(&why)));
        };
        let content = after.map_or(Content::Deleted, |t| Content::Bytes(t.into_bytes()));
        match op.moved_to().map(|to| rel(to)) {
            Some(Some(to)) => edits.push((to, Some(from), content)),
            // Moved out of the worktree: here it is a deletion.
            Some(None) => edits.push((from, None, Content::Deleted)),
            None => edits.push((from, None, content)),
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    judge(app, at, edits, By::Patch, tool_use, &b)
}

/// The tool ended: the reservations its call took land when the files are the reserved versions, and clear
/// otherwise. They are found by the call and each path its input names.
pub(super) fn after_tool(
    app: &mut App,
    tool: &str,
    input: &Value,
    cwd: &str,
    tool_use: &str,
    failed: bool,
) -> Result<()> {
    let files: Vec<String> = match tool {
        super::PATCH_TOOL => patch::text_of(input)
            .and_then(patch::parse)
            .map(|ops| {
                ops.iter()
                    .flat_map(|op| [Some(op.path().to_string()), op.moved_to().map(str::to_string)])
                    .flatten()
                    .collect()
            })
            .unwrap_or_default(),
        _ => input.get("file_path").and_then(Value::as_str).map(str::to_string).into_iter().collect(),
    };
    let b = budget(app);
    let Some(first) = files.first().and_then(|f| resolve(Path::new(cwd), Path::new(f))) else { return Ok(()) };
    let Ok(Some(at)) = worktree_of(&first, &b) else { return Ok(()) };
    let keys: Vec<String> = files
        .iter()
        .filter_map(|f| rel_in(&at.top, &resolve(Path::new(cwd), Path::new(f))?))
        .map(|rel| held::take_key(tool_use, &rel))
        .collect();
    let taken = app.read(|r, _| {
        let mut out = Vec::new();
        for key in &keys {
            out.extend(held::pending_by_key(r, key)?);
        }
        Ok(out)
    })?;
    if taken.is_empty() {
        return Ok(());
    }
    let settles: Vec<Settle> = taken
        .iter()
        .map(|res| {
            match !failed && git::blob_now(Path::new(&res.dir), &res.path, &b).is_ok_and(|now| now == res.blob) {
                true => Settle::Land(None),
                false => Settle::Clear("the change did not land"),
            }
        })
        .collect();
    app.write(Source::Hook, |tx, ctx| {
        for (res, how) in taken.iter().zip(&settles) {
            held::settle(tx, ctx, res, how)?;
        }
        Ok(())
    })
}

/// The repo the worktree is a clone of, as claims name it; `Err` when the hook's time is gone.
fn repo_of(app: &mut App, at: &git::At, b: &Budget) -> Result<std::result::Result<Option<String>, NoAnswer>> {
    let Some(left) = b.left() else { return Ok(Err(NoAnswer::OutOfTime)) };
    let Ok(origin) = super::system::origin_url(&at.top, left) else { return Ok(Err(NoAnswer::OutOfTime)) };
    Ok(Ok(app.read(|_, ctx| Ok(file_claim::repo_of_checkout(ctx, &at.top, origin.as_deref())))?))
}

/// Builds the proposal and claims it.
fn judge(
    app: &mut App,
    at: git::At,
    edits: Vec<(String, Option<String>, Content)>,
    by: By,
    tool_use: Option<&str>,
    b: &Budget,
) -> Result<Option<String>> {
    let repo = match repo_of(app, &at, b)? {
        Ok(Some(repo)) => repo,
        Ok(None) => return Ok(None),
        Err(e) => return Ok(Some(no_answer(e))),
    };
    let tree = match git::propose(at, &edits, b) {
        Ok(tree) => tree,
        Err(e) => return Ok(Some(no_answer(e))),
    };
    let p = Proposal { repo, tree, by, tool_use: tool_use.map(str::to_string) };
    Ok(refusal(file_claim::claim(&mut Hooked(app), &p, b)?))
}

fn refusal(v: Verdict) -> Option<String> {
    match v {
        Verdict::Refused { text, .. } => Some(text),
        Verdict::Free => None,
    }
}

/// A claim that could not answer refuses as busy.
fn answer(r: Result<Option<String>>) -> Option<String> {
    r.unwrap_or_else(|e| Some(file_claim::busy_unjudged(&format!("loom gave no answer ({})", e.message))))
}

fn no_answer(e: NoAnswer) -> String {
    file_claim::busy_unjudged(match e {
        NoAnswer::OutOfTime => "loom ran out of time reading the change",
        NoAnswer::Unreadable => "git could not read the change into objects",
        NoAnswer::OldGit => "this git can't judge it (git 2.40 or later is needed)",
    })
}

/// The worktree a resolved path is in, from its deepest folder that exists.
fn worktree_of(full: &Path, b: &Budget) -> std::result::Result<Option<git::At>, NoAnswer> {
    let Some(dir) = full.ancestors().skip(1).find(|d| d.is_dir()) else { return Ok(None) };
    git::worktree(dir, b)
}

/// `file` as an absolute path: its deepest folder that exists resolved, then the rest as given.
fn resolve(cwd: &Path, file: &Path) -> Option<PathBuf> {
    let full = cwd.join(file);
    let mut existing = full.parent()?.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = vec![full.file_name()?.to_os_string()];
    while !existing.is_dir() {
        rest.push(existing.file_name()?.to_os_string());
        existing = existing.parent()?.to_path_buf();
    }
    let mut resolved = std::fs::canonicalize(&existing).ok()?;
    for part in rest.iter().rev() {
        resolved.push(part);
    }
    Some(resolved)
}

/// `full`'s path in the worktree `top`; `None` when it leaves the worktree.
fn rel_in(top: &Path, full: &Path) -> Option<String> {
    let rel = full.strip_prefix(top).ok()?.to_str()?.replace('\\', "/");
    own::beneath(top, &rel)?;
    Some(rel)
}

/// What the tool would leave at `rel`; `None` when that can't be known (a notebook cell, an old string that isn't
/// there, which the tool then refuses itself, or a file that is not one regular text file).
fn proposed(tool: &str, input: &Value, top: &Path, rel: &str) -> Option<Content> {
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let now = own::read(top, rel, JUDGED_MAX);
    if tool == "Write" {
        return match now {
            Own::Missing | Own::File { .. } => Some(Content::Bytes(str_of(input, "content")?.into_bytes())),
            _ => None,
        };
    }
    let edits: Vec<&Value> = match tool {
        "Edit" => vec![input],
        "MultiEdit" => input.get("edits")?.as_array()?.iter().collect(),
        _ => return None,
    };
    let Own::File { bytes, .. } = now else { return None };
    let mut body = String::from_utf8(bytes).ok()?;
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
    Some(Content::Bytes(body.into_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_edit_is_applied_to_the_file_as_the_tool_would() {
        let dir = std::env::temp_dir().join(format!("loom-proposed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(dir).unwrap();
        std::fs::write(dir.join("a.rs"), "one\ntwo\none\n").unwrap();
        let text = |c: Option<Content>| match c {
            Some(Content::Bytes(b)) => Some(String::from_utf8(b).unwrap()),
            _ => None,
        };
        let edit = |input: Value| text(proposed("Edit", &input, &dir, "a.rs"));
        assert_eq!(edit(serde_json::json!({"old_string": "one", "new_string": "1"})).unwrap(), "1\ntwo\none\n");
        assert_eq!(
            edit(serde_json::json!({"old_string": "one", "new_string": "1", "replace_all": true})).unwrap(),
            "1\ntwo\n1\n"
        );
        assert_eq!(edit(serde_json::json!({"old_string": "three", "new_string": "3"})), None, "the tool refuses it");
        let edits = [("two", "2"), ("2", "II")].map(|(o, n)| serde_json::json!({"old_string": o, "new_string": n}));
        let multi = serde_json::json!({ "edits": edits });
        assert_eq!(text(proposed("MultiEdit", &multi, &dir, "a.rs")).unwrap(), "one\nII\none\n");
        assert_eq!(text(proposed("Write", &serde_json::json!({"content": "x"}), &dir, "a.rs")).unwrap(), "x");
        assert_eq!(proposed("NotebookEdit", &serde_json::json!({"new_source": "x"}), &dir, "a.rs"), None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
