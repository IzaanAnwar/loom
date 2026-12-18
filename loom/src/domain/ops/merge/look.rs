//! The owner's one look at a PR its agent merges when one of its checks is his (UI customers see, money or pricing
//! UI). loom asks it once the PR's other checks pass on its head, marked for that PR (GitHub's node id) and head. His
//! own yes counts for the PR from then on; a look closed without one counts as never asked, and one left at an older
//! head closes, so loom asks again on the head there is now. Only his own answer counts, never a copy or relayed words.

use super::super::proven::{self, Confirmation, Proven};
use super::super::{Ctx, Outcome};
use super::Readiness;
use super::lines::{self, Line, LineMark};
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

/// How the look's line starts.
pub const LOOK: &str = "Look at this before it merges: ";
/// How a line's ask starts when the owner looks at the PR's screenshots before it merges.
pub const LOOK_FIRST: &str = "Look at the screenshots";
pub const LOOKS_GOOD: &str = "Looks good";
const NOT_YET: &str = "Not yet";
/// The look's answers, each with what it does.
pub const LOOK_OPTIONS: [(&str, &str); 2] = [
    (LOOKS_GOOD, "Its agent merges it once its checks pass on its head"),
    (NOT_YET, "It stays unmerged; tell its agent what to change, and loom asks again on its next head"),
];

/// `d` approves as the owner's own answer.
fn approved(d: &Decision) -> bool {
    let owners = d.answer_from.as_ref().is_some_and(AnswerFrom::is_owners_own);
    owners && d.answer.as_deref().is_some_and(|a| super::super::decide::gate_approves(d.kind, &d.options, a))
}

/// The owner's yes to his look at `pr`: a look loom asked for this very PR, at any of its heads, answered yes as his
/// own answer (the board, a terminal, his typed prompt, or his confirmed proof).
pub fn looked(r: &dyn Reader, pr: &Pr) -> Result<Option<String>> {
    let done = [DecisionState::Answered, DecisionState::Done];
    let looks = lines::lines(r, &pr.url, Line::Look, &done)?;
    Ok(looks.into_iter().find(|(d, m)| m.same_pr(pr) && approved(d)).map(|(d, _)| d.id))
}

/// Keeps the look at `pr` true after a sync: one left without the owner's yes at an older head, or for another PR
/// at this URL, closes; and when `asks` (its agent merges it and its other checks pass) while his check waits, loom
/// asks it at this head unless a look there is open or answered.
pub(super) fn settle(tx: &mut dyn Tx, loom: &Ctx, pr: &Pr, work: &str, r: &Readiness, asks: bool) -> Result<()> {
    let checks = r.council.iter().flat_map(|v| &v.checks);
    let waits = checks
        .clone()
        .any(|c| c.kind == super::super::council::CheckKind::Owner && c.mark == super::super::council::Mark::Owner);
    let mut asked = false;
    let all = [DecisionState::Open, DecisionState::Answered, DecisionState::Done];
    for (d, mark) in lines::lines(&*tx, &pr.url, Line::Look, &all)? {
        if approved(&d) {
            continue;
        }
        let here = mark.same_pr(pr) && mark.head == pr.head_sha;
        match (here, d.state) {
            (true, DecisionState::Open | DecisionState::Answered) => asked = true,
            (false, DecisionState::Open) => {
                lines::close(tx, loom, &d, ty::DECISION_DROPPED, "the PR moved on: loom asks on its head now")?
            }
            (false, DecisionState::Answered) => {
                lines::close(tx, loom, &d, ty::DECISION_DONE, "the PR moved on: loom asks on its head now")?
            }
            _ => {}
        }
    }
    if asks && waits && pr.state == PrState::Open && !asked && pr.detail.node_id.is_some() {
        let why: Vec<&str> =
            checks.filter(|c| c.kind == super::super::council::CheckKind::Owner).map(|c| c.why.as_str()).collect();
        lines::ask(tx, loom, pr, work, look_line(pr, r, &why), LineMark::of(Line::Look, pr, true))?;
    }
    Ok(())
}

fn look_line(pr: &Pr, r: &Readiness, why: &[&str]) -> DecisionAsk {
    let title = pr.title.as_deref().unwrap_or_default();
    DecisionAsk {
        kind: DecisionKind::Review,
        what: format!("{LOOK}{} ({title})", r.label),
        ask: format!(
            "{LOOK_FIRST} on {} ({}); its checks pass and its agent merges it once you say it looks good",
            pr.url,
            why.join("; ")
        ),
        unblocks: String::new(),
        options: LOOK_OPTIONS.iter().map(|(o, _)| o.to_string()).collect(),
        gate_for: None,
        work_id: None,
    }
}

/// `d` is one of loom's looks.
pub fn is_look(r: &dyn Reader, d: &Decision) -> Result<bool> {
    Ok(lines::line_mark(r, d)?.is_some_and(|m| m.line == Line::Look))
}

/// A copied answer never stands in for the owner's look.
pub fn refuse_copy(r: &dyn Reader, d: &Decision) -> Result<()> {
    match is_look(r, d)? {
        true => Err(Error::refused(format!("{} is the owner's look: only his own answer counts, never a copy", d.id))),
        false => Ok(()),
    }
}

/// An agent's yes to the owner's look, not relayed: it counts only with his proof (`answer_look`).
pub fn look_needs_proof(r: &dyn Reader, ctx: &Ctx, d: &Decision, answer: &str, relayed: bool) -> Result<bool> {
    let approves = super::super::decide::gate_approves(d.kind, &d.options, answer);
    Ok(ctx.actor.kind == ActorKind::Agent && !relayed && approves && is_look(r, d)?)
}

/// What the owner confirms for his yes to look `d` at an agent's command: loom's words for its PR, bound to the look
/// and that PR's node id. Refused once another PR took the URL.
pub fn look_confirmation(r: &dyn Reader, d: &Decision) -> Result<Confirmation> {
    let mark = lines::line_mark(r, d)?
        .filter(|m| m.line == Line::Look)
        .ok_or_else(|| Error::usage(format!("{} is not the owner's look at a PR", d.id)))?;
    let pr = r.pr(&mark.pr)?.filter(|p| mark.same_pr(p)).ok_or_else(|| {
        Error::refused(format!(
            "{} is no longer the PR look {} was asked for: loom asks again for the PR there now",
            mark.pr, d.id
        ))
    })?;
    let title = pr.title.as_deref().map(|t| format!(" ({t})")).unwrap_or_default();
    Ok(Confirmation {
        words: format!("It looks good: {}#{}{title} may merge once its checks pass", pr.repo, pr.number),
        identity: format!("look {} of PR {}", d.id, mark.pr_id.unwrap_or_default()),
    })
}

/// The owner's yes to look `id`, given at an agent's command with his proof of `look_confirmation`, checked again
/// here: recorded as his own answer.
pub fn answer_look(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    id: &str,
    answer: &str,
    confirmed: &Confirmation,
    proven: &Proven,
) -> Result<Outcome<Decision>> {
    let d = super::super::need_decision(&*tx, id)?;
    if !super::super::decide::gate_approves(d.kind, &d.options, answer) {
        return Err(Error::usage(format!("only a yes to {id} takes the owner's proof")));
    }
    let now = look_confirmation(&*tx, &d)?;
    let owner = proven::owner_confirmed(ctx, confirmed, &now, Some(proven))?;
    let how = super::super::decide::How {
        relayed: false,
        context: Some(format!("the owner's proof at an agent's command: {}", proven.prompt())),
        head: None,
    };
    super::super::decide::answer_with(tx, &owner, id, answer, &how)
}

/// The look is the owner's: an agent never answers it, relayed or not. His yes at an agent's command goes through
/// his proof instead (`answer_look`).
pub fn guard_look(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<()> {
    if ctx.actor.kind != ActorKind::Agent || !is_look(r, d)? {
        return Ok(());
    }
    Err(Error::refused(format!(
        "{} is the owner's look: only he answers it, on the board, or by confirming your `loom decide answer {} \
         \"{LOOKS_GOOD}\"` (no --relayed) with his system check",
        d.id, d.id
    )))
}
