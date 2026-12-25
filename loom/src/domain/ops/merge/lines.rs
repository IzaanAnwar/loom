//! loom's lines to the owner about one PR: "Ready to merge" when he merges it and it is ready, and his look when its
//! agent merges it (`look`). loom marks each on its asked fact (`LineMark`) and knows its lines only by that mark,
//! never by their words: an agent's decision that reads the same is never one of them.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::super::council::{self, Mark};
use super::super::{Ctx, emit};
use super::{Merger, Readiness, look, readiness, who};
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

/// How the Needs-you line of a ready PR the owner merges starts.
pub const READY: &str = "Ready to merge: ";
/// The key of a line's mark on its asked fact.
const MARK: &str = "merge_line";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Line {
    /// "Ready to merge": the owner merges it.
    #[default]
    Ready,
    /// The owner's look: its agent merges it once he says it looks good.
    Look,
}

/// What loom records on a line it asks: which line, for which PR (its URL and GitHub's node id) at which head, and
/// whether the owner looks at its screenshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineMark {
    pub line: Line,
    pub pr: String,
    pub pr_id: Option<String>,
    pub head: Option<String>,
    pub screenshots: bool,
}

impl LineMark {
    pub(super) fn of(line: Line, pr: &Pr, screenshots: bool) -> LineMark {
        LineMark { line, pr: pr.url.clone(), pr_id: pr.detail.node_id.clone(), head: pr.head_sha.clone(), screenshots }
    }

    /// The mark is for the PR at its URL now: the same GitHub PR, whatever its head.
    pub(super) fn same_pr(&self, pr: &Pr) -> bool {
        self.pr == pr.url && self.pr_id.is_some() && self.pr_id == pr.detail.node_id
    }
}

/// The mark loom put on `d` when it asked it; none for a decision loom didn't ask as one of its lines.
pub fn line_mark(r: &dyn Reader, d: &Decision) -> Result<Option<LineMark>> {
    if d.gate_for.is_some() {
        return Ok(None);
    }
    let q = EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    let loom = super::super::overlap::service().id;
    let asked = r.events(&q)?.into_iter().next().filter(|e| e.actor_id == loom);
    Ok(asked.and_then(|e| serde_json::from_value(e.data.get(MARK)?.clone()).ok()))
}

/// loom's `line`s about the PR at `url` in `states`, each with its mark.
pub(super) fn lines(
    r: &dyn Reader,
    url: &str,
    line: Line,
    states: &[DecisionState],
) -> Result<Vec<(Decision, LineMark)>> {
    let q = DecisionQuery { states: states.to_vec(), unblocks_pr: Some(url.to_string()), ..Default::default() };
    let mut out = Vec::new();
    for d in r.decisions(&q)? {
        if let Some(m) = line_mark(r, &d)?.filter(|m| m.line == line && m.pr == url) {
            out.push((d, m));
        }
    }
    Ok(out)
}

/// After a sync of the owner's PR or new evidence on its item: records its merge council, and keeps its owner lines
/// true. A ready PR the owner merges gets "Ready to merge"; one its agent merges gets the look (`look::settle`).
pub fn settle(tx: &mut dyn Tx, ctx: &Ctx, url: &str) -> Result<()> {
    let Some(pr) = tx.pr(url)? else { return Ok(()) };
    let (Some(work), true) = (pr.work_id.clone(), pr.author_id.as_deref() == Some(ctx.cfg.me.id.as_str())) else {
        return Ok(());
    };
    if !matches!(pr.state, PrState::Open | PrState::Draft) {
        return Ok(());
    }
    let merger = who::line_merger(&*tx, ctx.cfg, &pr, ctx.now)?;
    let throttled = super::super::throttle::covers(&*tx, ctx.cfg, &pr, ctx.now)?;
    let r = readiness(&*tx, ctx.cfg, &pr, merger, false, throttled)?;
    if let Some(v) = &r.council {
        council::record(tx, ctx, &work, v)?;
    }
    let loom = super::super::gate::loom_ctx(tx, ctx)?;
    let open_ready = lines(&*tx, url, Line::Ready, &[DecisionState::Open])?;
    if merger == Merger::Owner && r.ready {
        if open_ready.is_empty() {
            ask(tx, &loom, &pr, &work, ready_line(&pr, &r), LineMark::of(Line::Ready, &pr, r.owner_look))?;
        }
    } else {
        let why = match merger {
            Merger::Agent => "its agent merges it".to_string(),
            Merger::Owner => format!("not ready: {}", r.missing.join("; ")),
        };
        for (d, _) in open_ready {
            close(tx, &loom, &d, ty::DECISION_DROPPED, &why)?;
        }
    }
    let checks = r.council.as_ref().map(|v| v.checks.as_slice()).unwrap_or_default();
    let others_pass = checks.iter().all(|c| c.mark != Mark::Fail);
    // Under full throttle the owner is asked to look only at what it never drops (money UI, a failed check).
    let look_left = checks.iter().any(|c| c.mark == Mark::Owner && !(throttled && super::throttle_drops(c)));
    look::settle(tx, &loom, &pr, &work, &r, merger == Merger::Agent && others_pass && (!throttled || look_left))
}

/// What `settle` reads of the clones for `pr`, read without writing: run before a write transaction under a
/// `gh::cmd::git_memo`, it leaves `settle` no git to run while it holds the write lock.
pub fn warm(r: &dyn Reader, cfg: &crate::config::Config, pr: &Pr, now: crate::clock::Ts) -> Result<()> {
    if pr.work_id.is_none() || pr.author_id.as_deref() != Some(cfg.me.id.as_str()) {
        return Ok(());
    }
    let merger = who::line_merger(r, cfg, pr, now)?;
    let throttled = super::super::throttle::covers(r, cfg, pr, now)?;
    readiness(r, cfg, pr, merger, false, throttled).map(|_| ())
}

fn ready_line(pr: &Pr, r: &Readiness) -> DecisionAsk {
    let title = pr.title.as_deref().unwrap_or_default();
    let how = match r.owner_look {
        true => format!("{} on {}, then merge", look::LOOK_FIRST, pr.url),
        false => format!("Merge it ({})", pr.url),
    };
    DecisionAsk {
        kind: DecisionKind::Command,
        what: format!("{READY}{} ({title})", r.label),
        ask: format!("{how}: `loom pr merge {}`", r.label),
        unblocks: String::new(),
        options: Vec::new(),
        gate_for: None,
        work_id: None,
    }
}

/// Opens one of loom's lines about `pr` on `work`, naming the PR at the end of its `unblocks` (`gate::pr_of`) and
/// carrying `mark` on its asked fact.
pub(super) fn ask(tx: &mut dyn Tx, loom: &Ctx, pr: &Pr, work: &str, ask: DecisionAsk, mark: LineMark) -> Result<()> {
    let ask = DecisionAsk { unblocks: format!("{work} merge ({})", pr.url), work_id: Some(work.to_string()), ..ask };
    super::super::decide::ask_with(tx, loom, &ask, json!({ MARK: mark })).map(|_| ())
}

/// Closes one of loom's lines as loom (`kind`: done or dropped), saying why.
pub(super) fn close(tx: &mut dyn Tx, loom: &Ctx, d: &Decision, kind: &str, why: &str) -> Result<()> {
    let ev = loom.event(kind).decision(&d.id).work(d.work_id.as_deref());
    emit(tx, loom, ev.data(json!({"reason": why}))).map(|_| ())
}

/// The PR merged or closed: its open lines go, a Ready line done once the PR merged; a merge on the local proof its
/// gate passed on (`local_proof::authorized`, `record_merged`) or before CI was green
/// (`waiver::record_merged_before_green`) is recorded on its items.
pub fn retire(tx: &mut dyn Tx, ctx: &Ctx, url: &str, merged: bool) -> Result<()> {
    if let (true, Some(pr)) = (merged, tx.pr(url)?) {
        match super::super::local_proof::authorized(&*tx, &pr)? {
            Some(proof) => super::super::local_proof::record_merged(tx, ctx, &pr, &proof)?,
            None => super::waiver::record_merged_before_green(tx, ctx, &pr)?,
        }
    }
    let open = [DecisionState::Open];
    let mut found = lines(&*tx, url, Line::Ready, &open)?;
    found.extend(lines(&*tx, url, Line::Look, &open)?);
    let loom = super::super::gate::loom_ctx(tx, ctx)?;
    for (d, mark) in found {
        match (merged, mark.line) {
            (true, Line::Ready) => close(tx, &loom, &d, ty::DECISION_DONE, "the PR merged")?,
            (true, Line::Look) => close(tx, &loom, &d, ty::DECISION_DROPPED, "the PR merged")?,
            (false, _) => close(tx, &loom, &d, ty::DECISION_DROPPED, "the PR closed without merging")?,
        }
    }
    // Other asks about this PR went stale with it.
    super::super::needs_you::sweep(tx, ctx).map(|_| ())
}
