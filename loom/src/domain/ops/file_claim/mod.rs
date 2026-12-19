//! Claims before edits (CER-901, Weft claims). Overlaps used to be found after both branches had changed a file
//! and pushed (M9: 226 in six weeks, each a rebase someone had to untangle). Now an edit, or a commit as the backstop
//! for edits made by shell commands, is judged before it is made: when git could not merge it with a live rival's
//! change to the same file it is refused, naming who holds the file and how to settle it (`claim.refused`);
//! otherwise it goes through and the file is claimed (`claim.take`), so the next session's edit is judged against
//! this one's worktree, uncommitted edits included.
//!
//! Only a real conflict refuses (26 Nov: notices on overlaps that merged cleanly were noise): two branches may
//! change one file as long as they change different lines. Rivals are the repo's open branches that change the file
//! (`overlap::sides_in`: open PRs, and live sessions' committed worktree diffs) and live sessions' claims on it.
//! A pair stacked on this branch, one session's own branches, a pair settled with `loom coord ack` and work ordered
//! with `loom work order` hold nothing; and what git can't judge never refuses.

mod merge;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::claim::session_live;
use super::overlap::{self, Side};
use super::{Ctx, emit};
use crate::domain::event::ty;
use crate::error::Result;
use crate::gh::cmd::{GIT_DEADLINE, git};
use crate::store::{EventQuery, Reader, Tx};
pub use merge::Version;

/// What is about to change the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// An edit tool (Write, Edit, MultiEdit, NotebookEdit).
    Edit,
    /// A `git commit` of staged content, whatever wrote it.
    Commit,
}

/// One file about to change in a worktree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// The repository's short name, as `[gh.repos]` and overlaps name it.
    pub repo: String,
    /// The worktree's top folder.
    pub dir: PathBuf,
    pub branch: String,
    /// The file, relative to `dir`.
    pub path: String,
    /// The file as the change would leave it; `None` when that can't be known (a notebook cell edit): claimed, never
    /// judged.
    pub proposed: Option<String>,
    pub by: By,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Free,
    /// git could not merge the change with `theirs`; `text` says so and how to settle it.
    Refused {
        theirs: Box<Side>,
        text: String,
    },
}

/// A rival's branch and where its version of the file is read.
struct Rival {
    side: Side,
    version: Version,
}

/// Judges `e` against every rival holding its file. Reads only: git runs, nothing is written (`record` does).
pub fn judge(r: &dyn Reader, ctx: &Ctx, e: &Edit) -> Result<Verdict> {
    let mut all = judge_all(r, ctx, std::slice::from_ref(e))?;
    Ok(all.remove(0))
}

/// `judge` for every file of one change (a commit), reading each repo's open branches once.
pub fn judge_all(r: &dyn Reader, ctx: &Ctx, edits: &[Edit]) -> Result<Vec<Verdict>> {
    let mut sides: BTreeMap<&str, Vec<Side>> = BTreeMap::new();
    let mut out = Vec::with_capacity(edits.len());
    for e in edits {
        let Some(proposed) = e.proposed.as_deref() else {
            out.push(Verdict::Free);
            continue;
        };
        if !sides.contains_key(e.repo.as_str()) {
            sides.insert(&e.repo, overlap::sides_in(r, ctx, &e.repo)?);
        }
        out.push(verdict(r, ctx, e, proposed, &sides[e.repo.as_str()])?);
    }
    Ok(out)
}

fn verdict(r: &dyn Reader, ctx: &Ctx, e: &Edit, proposed: &str, sides: &[Side]) -> Result<Verdict> {
    for rival in rivals(r, ctx, e, sides)? {
        if settled(r, ctx, e, &rival.side)? {
            continue;
        }
        if merge::conflicts(&e.dir, &e.path, proposed, &rival.version) == Some(true) {
            let text = refusal(e, &rival.side, work_of(ctx, &e.branch).as_deref());
            return Ok(Verdict::Refused { theirs: Box::new(rival.side), text });
        }
    }
    Ok(Verdict::Free)
}

/// Records the verdict: the claim a free edit takes (once per session, branch and file), or the refusal (each one:
/// `loom replay` counts them for M9).
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, e: &Edit, v: &Verdict) -> Result<()> {
    let Some(session) = ctx.session_id.as_deref() else { return Ok(()) };
    let mut data = json!({"repo": e.repo, "branch": e.branch, "path": e.path, "by": e.by});
    let event = match v {
        Verdict::Free => {
            data["dir"] = e.dir.display().to_string().into();
            let key = format!("file-claim:{session}:{}:{}:{}", e.repo, e.branch, e.path);
            ctx.event(ty::CLAIM_TAKE).data(data).dedupe(key)
        }
        Verdict::Refused { theirs, .. } => {
            data["theirs"] = json!({"branch": theirs.branch, "pr": theirs.pr, "work": theirs.work_id,
                "session": theirs.session_id, "holder": theirs.holder});
            ctx.event(ty::CLAIM_REFUSED).data(data)
        }
    };
    emit(tx, ctx, event.subject(subject(&e.repo, &e.path)))?;
    Ok(())
}

fn subject(repo: &str, path: &str) -> String {
    format!("file:{repo}:{path}")
}

/// The open branches of the repo changing the file, and live sessions' claims on it, other than the caller's own.
/// A claim's worktree is read in place of its branch's head: it holds the uncommitted edits too.
fn rivals(r: &dyn Reader, ctx: &Ctx, e: &Edit, sides: &[Side]) -> Result<Vec<Rival>> {
    let mine = |s: &Side| s.branch == e.branch || (s.session_id.is_some() && s.session_id == ctx.session_id);
    let mut out: Vec<Rival> = Vec::new();
    for side in sides.iter().cloned() {
        // A branch stacked on this one takes this branch's changes on its own rebase.
        if mine(&side) || !side.files.contains(&e.path) || side.base.as_deref() == Some(e.branch.as_str()) {
            continue;
        }
        let Some(head) = side.head.clone() else { continue };
        out.push(Rival { side, version: Version::Head(head) });
    }
    for claim in claims(r, ctx, e)? {
        match out.iter_mut().find(|x| x.side.branch == claim.side.branch) {
            Some(known) => known.version = claim.version,
            None => out.push(claim),
        }
    }
    Ok(out)
}

/// Live sessions' claims on the file from other branches whose worktree is still on that branch.
fn claims(r: &dyn Reader, ctx: &Ctx, e: &Edit) -> Result<Vec<Rival>> {
    let q = EventQuery {
        kinds: vec![ty::CLAIM_TAKE.into()],
        subject: Some(subject(&e.repo, &e.path)),
        ..Default::default()
    };
    let mut out = Vec::new();
    for ev in r.events(&q)? {
        let field = |k: &str| ev.data.get(k).and_then(Value::as_str).map(str::to_string);
        let (Some(branch), Some(dir), Some(session)) = (field("branch"), field("dir"), ev.session_id.clone()) else {
            continue;
        };
        if branch == e.branch || ctx.session_id.as_deref() == Some(session.as_str()) {
            continue;
        }
        if session_live(r, &session, ctx.now)?.is_none() || !on_branch(Path::new(&dir), &branch) {
            continue;
        }
        let holder = super::msg::handle(r, &super::msg::Member::main(&session))?;
        let side = Side {
            work_id: work_of(ctx, &branch),
            branch,
            base: None,
            pr: None,
            pr_label: None,
            session_id: Some(session),
            holder: Some(holder),
            files: Default::default(),
            head: None,
        };
        out.push(Rival { side, version: Version::Worktree(dir.into()) });
    }
    Ok(out)
}

/// Whether the worktree at `dir` is still checked out on `branch`: a removed worktree, or one switched away, holds
/// nothing.
fn on_branch(dir: &Path, branch: &str) -> bool {
    let out = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"], GIT_DEADLINE);
    out.is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == branch)
}

/// A pair the sessions settled: acknowledged (`loom coord ack`), or its work ordered either way.
fn settled(r: &dyn Reader, ctx: &Ctx, e: &Edit, theirs: &Side) -> Result<bool> {
    if r.has_dedupe(&overlap::ack_key(&e.repo, &e.branch, &theirs.branch))? {
        return Ok(true);
    }
    let (Some(mine), Some(other)) = (work_of(ctx, &e.branch), theirs.work_id.clone()) else { return Ok(false) };
    let after = |a: &str| super::work::ordered_after(r, a);
    Ok(after(&mine)?.as_deref() == Some(other.as_str()) || after(&other)?.as_deref() == Some(mine.as_str()))
}

fn work_of(ctx: &Ctx, branch: &str) -> Option<String> {
    crate::gh::link::work_from_branch(branch, &ctx.cfg.work.prefix)
}

/// What the refused session reads: whose change it would conflict with, and the three ways to settle it.
fn refusal(e: &Edit, theirs: &Side, mine: Option<&str>) -> String {
    let what = match e.by {
        By::Edit => format!("your edit of {}", e.path),
        By::Commit => format!("this commit's change to {}", e.path),
    };
    let who = theirs.holder.as_deref().map(|h| format!("{h}'s ")).unwrap_or_default();
    let label = match &theirs.pr_label {
        Some(pr) => format!("{} ({pr})", theirs.branch),
        None => theirs.branch.clone(),
    };
    let order = match (mine, theirs.work_id.as_deref()) {
        (Some(m), Some(t)) => format!(", order the work (`loom work order {m} --after {t}`)"),
        _ => String::new(),
    };
    let talk = match (&theirs.session_id, &theirs.holder) {
        (Some(_), Some(h)) => format!("`loom room ask --to {h} \"...\"`"),
        _ => "on the PR".to_string(),
    };
    format!(
        "loom: {what} would conflict with {who}branch {label}: git can't merge the two. Nothing was changed. Settle \
         it first: stack your branch on theirs (`git rebase {}`){order}, or agree who lands first ({talk}) and record \
         it (`loom coord ack {} {} {} --why \"...\"`).",
        theirs.branch, e.repo, e.branch, theirs.branch,
    )
}
