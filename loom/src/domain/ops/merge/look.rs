//! The owner's one look at a PR its agent merges when one of its checks is his (UI customers see, money or pricing
//! UI). loom asks it once the PR's other checks pass, bound to that PR by GitHub's node id; only the owner's own yes to
//! that very look counts, never a copy or relayed words.

use serde_json::json;

use super::super::proven::{self, Confirmation, Proven};
use super::super::{Ctx, Outcome};
use super::{Readiness, lines};
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// The owner's look at a PR with an owner check that an agent merges.
pub const LOOK: &str = "Look at this before it merges: ";
/// How a line's ask starts when the owner looks at the PR's screenshots before it merges.
pub const LOOK_FIRST: &str = "Look at the screenshots";
const LOOK_OPTIONS: [&str; 2] = ["Looks good", "Not yet"];

/// The PR a look was asked for: its URL and GitHub's node id, as loom recorded them when it asked.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct LookedAt {
    url: String,
    pr_id: String,
}

impl LookedAt {
    pub(super) fn of(pr: &Pr) -> Option<LookedAt> {
        Some(LookedAt { url: pr.url.clone(), pr_id: pr.detail.node_id.clone()? })
    }

    /// What loom records on the look it asks, read back by `look_of`.
    pub(super) fn fact(&self) -> serde_json::Value {
        json!({"look": self.url, "pr_id": self.pr_id})
    }
}

/// The owner's yes to the look at `pr`: a look loom asked for exactly this PR (`look_of`), answered yes as his own
/// answer (the board, a terminal, his typed prompt, or his confirmed proof), never copied or relayed.
pub fn looked(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let Some(this) = LookedAt::of(pr) else { return Ok(None) };
    for d in lines(r, &pr.url, LOOK, &[DecisionState::Answered, DecisionState::Done])? {
        let owners = d
            .answer_from
            .as_ref()
            .is_some_and(|f| !f.relayed && matches!(f.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Prompt));
        let approves = d.answer.as_deref().is_some_and(|a| super::super::decide::gate_approves(d.kind, &d.options, a));
        if owners && approves && look_of(r, &d)?.as_ref() == Some(&this) {
            return Ok(Some(d.id));
        }
    }
    Ok(None)
}

/// The PR a look is for, from the fact loom recorded when it asked it; none for any other decision.
pub(super) fn look_of(r: &dyn Reader, d: &Decision) -> Result<Option<LookedAt>> {
    let q = EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![ty::DECISION_ASKED.into()],
        limit: Some(1),
        ..Default::default()
    };
    let loom = super::super::overlap::service().id;
    let asked = r.events(&q)?.into_iter().next().filter(|e| e.actor_id == loom);
    Ok(asked.and_then(|e| {
        let text = |k: &str| e.data.get(k)?.as_str().map(str::to_string);
        Some(LookedAt { url: text("look")?, pr_id: text("pr_id")? })
    }))
}

/// A copied answer never stands in for the owner's look.
pub fn refuse_copy(d: &Decision) -> Result<()> {
    match is_look(d) {
        true => Err(Error::refused(format!("{} is the owner's look: only his own answer counts, never a copy", d.id))),
        false => Ok(()),
    }
}

fn is_look(d: &Decision) -> bool {
    d.gate_for.is_none() && d.what.starts_with(LOOK)
}

/// An agent's yes to the owner's look, which counts only with his proof (`answer_look`).
pub fn look_needs_proof(ctx: &Ctx, d: &Decision, answer: &str) -> bool {
    ctx.actor.kind == ActorKind::Agent && is_look(d) && super::super::decide::gate_approves(d.kind, &d.options, answer)
}

/// What the owner confirms for his yes to look `d` at an agent's command: the handover's words for its PR and the
/// asking session, bound to the look, that PR's node id and that session. Refused once the URL names another PR.
pub fn look_confirmation(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<Confirmation> {
    let at = look_of(r, d)?.ok_or_else(|| Error::refused(format!("{} is no look loom asked for a PR", d.id)))?;
    let now = r.pr(&at.url)?.as_ref().and_then(LookedAt::of);
    if now.as_ref() != Some(&at) {
        return Err(Error::refused(format!(
            "{} is no longer the PR look {} was asked for: wait for loom's look at the PR there now",
            at.url, d.id
        )));
    }
    let handover = super::who::handover(r, ctx, &at.url)?.confirmation;
    Ok(Confirmation {
        words: format!("It looks good: {}", handover.words),
        identity: format!("look {} at {}", d.id, handover.identity),
    })
}

/// The owner's look, answered at an agent's command with his proof of `look_confirmation`: recorded as his own answer.
pub fn answer_look(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    id: &str,
    answer: &str,
    confirmed: &Confirmation,
    proven: &Proven,
) -> Result<Outcome<Decision>> {
    let d = super::super::need_decision(&*tx, id)?;
    if !is_look(&d) {
        return Err(Error::usage(format!("{id} is not the owner's look at a PR")));
    }
    let now = look_confirmation(&*tx, ctx, &d)?;
    let owner = proven::owner_confirmed(ctx, confirmed, &now, Some(proven))?;
    let how = super::super::decide::How {
        relayed: false,
        context: Some(format!("the owner's proof at an agent's command: {}", proven.prompt())),
        head: None,
    };
    super::super::decide::answer_with(tx, &owner, id, answer, &how)
}

/// The look is the owner's. An agent's yes counts only with his proof (`answer_look`); any other answer it records
/// relays his words with where he said them.
pub fn guard_look(ctx: &Ctx, d: &Decision, answer: &str, relayed: bool, context: Option<&str>) -> Result<()> {
    if ctx.actor.kind != ActorKind::Agent || !is_look(d) {
        return Ok(());
    }
    if look_needs_proof(ctx, d, answer) {
        return Err(Error::refused(format!(
            "{} is the owner's look: an agent's yes counts only with his own confirmation, never relayed words. Run \
             `loom decide answer {} \"{}\"` (no --relayed) where he can confirm it with his system check, or he answers on \
             the board",
            d.id,
            d.id,
            answer.trim()
        )));
    }
    if relayed && context.is_some_and(|c| !c.trim().is_empty()) {
        return Ok(());
    }
    Err(Error::refused(format!(
        "{} is the owner's look: relay his words, `loom decide answer {} \"<his words>\" --relayed --context \"<where>\"`",
        d.id, d.id
    )))
}

/// The look's line for `pr`, whose checks other than the owner's pass.
pub(super) fn look_line(pr: &Pr, r: &Readiness) -> DecisionAsk {
    let title = pr.title.as_deref().unwrap_or_default();
    let why: Vec<&str> = r
        .council
        .iter()
        .flat_map(|v| &v.checks)
        .filter(|c| c.kind == super::super::council::CheckKind::Owner)
        .map(|c| c.why.as_str())
        .collect();
    DecisionAsk {
        kind: DecisionKind::Review,
        what: format!("{LOOK}{} ({title})", r.label),
        ask: format!(
            "{LOOK_FIRST} on {} ({}); its checks pass and its agent merges it once you say it looks good",
            pr.url,
            why.join("; ")
        ),
        unblocks: String::new(),
        options: LOOK_OPTIONS.iter().map(|o| o.to_string()).collect(),
        gate_for: None,
        work_id: None,
    }
}
