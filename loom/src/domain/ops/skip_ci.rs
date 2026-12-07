//! CER-728: the owner's call to merge a PR before its CI finishes. `loom gate skip-ci` asks it once per PR head
//! ("Merge now" / "Wait for CI"); only the owner's own "Merge now" counts (board, question box or typed in a
//! prompt), and only for that head. Checks that already failed still block unless the question named them. The
//! merge is recorded as evidence on the item, so a later red CI reads as the owner's call, not a surprise.

use serde::{Deserialize, Serialize};

use super::{Ctx, decide, evidence, gate};
use crate::domain::event::ty;
use crate::domain::input::{DecisionAsk, EvidenceAdd};
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

pub const MERGE_NOW: &str = "Merge now";
pub const WAIT: &str = "Wait for CI";
const KEY: &str = "skip_ci";
/// The flag on the evidence a merge before CI finished leaves.
pub const FLAG: &str = "ci_skipped_by_owner";

/// What the question was asked about: the PR, its head, and its checks then.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Asked {
    pub pr: String,
    pub head: String,
    #[serde(default)]
    pub pending: Vec<String>,
    #[serde(default)]
    pub failed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SkipCi {
    pub decision: String,
    pub state: DecisionState,
    pub answer: Option<String>,
    /// The owner's own "Merge now" for this head.
    pub approved: bool,
    /// The owner chose to wait for CI.
    pub wait: bool,
    pub asked: Asked,
}

fn asked_of(r: &dyn Reader, id: &str) -> Result<Option<Asked>> {
    let q = EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.first().and_then(|e| serde_json::from_value(e.data.get(KEY)?.clone()).ok()))
}

/// Whether decision `id` is a question to merge before CI finishes.
pub fn is_question(r: &dyn Reader, id: &str) -> Result<bool> {
    Ok(asked_of(r, id)?.is_some())
}

/// Review S2: only the owner answers the question, on the board or in a terminal: an agent's "Wait for CI" would
/// cancel the owner's merge, and its "Merge now" would leave a question the owner can no longer answer.
pub fn guard_answer(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<()> {
    if !is_question(r, &d.id)? {
        return Ok(());
    }
    if ctx.is_human() && matches!(ctx.source, Source::Cli | Source::Ui | Source::Import) {
        return ctx.prove_owner();
    }
    Err(Error::refused(format!(
        "{} asks the owner whether to merge before CI finishes; only the owner answers it, on the board or in a \
         terminal. Wait for it: `loom decide wait {}`",
        d.id, d.id
    )))
}

/// The checks that failed on the PR's head as the last sync read them.
fn failing(pr: &Pr) -> Vec<String> {
    const FAILED: [&str; 6] = ["failure", "error", "cancelled", "timed_out", "action_required", "startup_failure"];
    let mut out: Vec<String> = pr
        .checks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c.get("conclusion").and_then(|v| v.as_str()).is_some_and(|x| FAILED.contains(&x)))
        .filter_map(|c| c.get("name").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The newest question about `pr` at `head` that wasn't dropped.
fn for_head(r: &dyn Reader, work: &str, pr: &str, head: &str) -> Result<Option<(Decision, Asked)>> {
    let q =
        DecisionQuery { work_id: Some(work.to_string()), kinds: vec![DecisionKind::Approval], ..Default::default() };
    let mut found = None;
    for d in r.decisions(&q)?.into_iter().filter(|d| d.state != DecisionState::Dropped && d.gate_for.is_none()) {
        if let Some(a) = asked_of(r, &d.id)?.filter(|a| a.pr == pr && gate::same_sha(&a.head, head)) {
            let newer = found.as_ref().is_none_or(|(f, _): &(Decision, Asked)| d.opened_at >= f.opened_at);
            if newer {
                found = Some((d, a));
            }
        }
    }
    Ok(found)
}

fn says_merge_now(answer: &str) -> bool {
    decide::normalized(answer) == decide::normalized(MERGE_NOW) || decide::polarity(answer) == Some(true)
}

fn view(d: Decision, asked: Asked) -> SkipCi {
    let answered = matches!(d.state, DecisionState::Answered | DecisionState::Done);
    let answer = d.answer.clone().filter(|_| answered);
    let approved = answered && gate::answered_by_owner(&d) && answer.as_deref().is_some_and(says_merge_now);
    let wait = answered && answer.as_deref().is_some_and(|a| !says_merge_now(a));
    SkipCi { decision: d.id, state: d.state, answer, approved, wait, asked }
}

/// The question for `pr_url` at `head`: the one already asked for that head, else a new one to the owner.
pub fn ask(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    pr_url: &str,
    head: &str,
    pending: &[String],
    failed: &[String],
) -> Result<SkipCi> {
    let pr = tx.pr(pr_url)?.ok_or_else(|| Error::not_found("PR", pr_url))?;
    let work = pr.work_id.clone().ok_or_else(|| {
        Error::refused(format!("{pr_url} has no loom work item; link one before asking to merge it early"))
    })?;
    if head.trim().len() < 7 {
        return Err(Error::usage("--head is the PR's head commit (7 or more characters)"));
    }
    if let Some((d, a)) = for_head(&*tx, &work, pr_url, head)? {
        return Ok(view(d, a));
    }
    let label = format!("{}#{}", pr.repo.rsplit('/').next().unwrap_or(&pr.repo), pr.number);
    let title = pr.title.as_deref().map(|t| format!(" ({t})")).unwrap_or_default();
    let mut ci = Vec::new();
    if !pending.is_empty() {
        ci.push(format!("still running: {}", pending.join(", ")));
    }
    if !failed.is_empty() {
        ci.push(format!("failed: {}", failed.join(", ")));
    }
    let ci = if ci.is_empty() { "not finished".to_string() } else { ci.join("; ") };
    let short = &head[..head.len().min(7)];
    let input = DecisionAsk {
        kind: DecisionKind::Approval,
        what: format!("Merge {label}{title} before CI finishes? CI: {ci}."),
        ask: format!(
            "Merge {label}{title} at {short} now, without waiting for CI? CI: {ci}. A check that fails later stays \
             on {work} as a red CI you chose to accept."
        ),
        unblocks: format!("merging {label} at {short} before its checks finish"),
        options: vec![MERGE_NOW.to_string(), WAIT.to_string()],
        gate_for: None,
        work_id: Some(work.clone()),
    };
    let asked =
        Asked { pr: pr_url.to_string(), head: head.to_string(), pending: pending.to_vec(), failed: failed.to_vec() };
    let mut extra = serde_json::Map::new();
    extra.insert(KEY.into(), serde_json::to_value(&asked)?);
    let d = decide::ask_with(tx, ctx, &input, extra.into())?;
    Ok(view(d, asked))
}

/// The owner's own "Merge now" for `pr` at its current head, as the council's CI check and a merge gate's stage
/// read it. A PR whose checks failed passes only when every check failing now was named in the question (review
/// M3: naming one failure never covers another).
pub fn approved_for(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let (Some(work), Some(head)) = (pr.work_id.as_deref(), pr.head_sha.as_deref()) else { return Ok(None) };
    let Some((d, a)) = for_head(r, work, &pr.url, head)? else { return Ok(None) };
    let s = view(d, a);
    let covers = pr.ci != CiState::Failure || {
        let now = failing(pr);
        !now.is_empty() && now.iter().all(|f| s.asked.failed.contains(f))
    };
    Ok((s.approved && covers).then_some(s.decision))
}

/// After the merge: evidence on the item that CI was skipped by the owner's call, once per question.
pub fn record_merged(tx: &mut dyn Tx, ctx: &Ctx, pr_url: &str, head: &str) -> Result<Option<Evidence>> {
    let pr = tx.pr(pr_url)?.ok_or_else(|| Error::not_found("PR", pr_url))?;
    let Some(work) = pr.work_id.clone() else { return Ok(None) };
    let Some((d, a)) = for_head(&*tx, &work, pr_url, head)? else { return Ok(None) };
    let s = view(d, a);
    if !s.approved {
        return Err(Error::refused(format!("{} is not the owner's \"{MERGE_NOW}\"", s.decision)));
    }
    let reference = format!("{pr_url}/checks");
    if tx.evidence(&work)?.iter().any(|e| e.flags.iter().any(|f| f == FLAG) && e.body_md.contains(&s.decision)) {
        return Ok(None);
    }
    let mut body = format!("Merged before CI finished: the owner's call ({}).", s.decision);
    if !s.asked.pending.is_empty() {
        body.push_str(&format!(" Still running then: {}.", s.asked.pending.join(", ")));
    }
    if !s.asked.failed.is_empty() {
        body.push_str(&format!(" Already failed, accepted: {}.", s.asked.failed.join(", ")));
    }
    let input = EvidenceAdd {
        work_id: work,
        kind: EvidenceKind::Ci,
        proof_n: None,
        revision: Some(head.to_string()),
        reference: Some(reference),
        body_md: body,
        ok: false,
        flags: vec![FLAG.to_string()],
    };
    evidence::add(tx, ctx, &input).map(Some)
}
