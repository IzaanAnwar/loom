//! CER-745 (D-1386): the owner's pick in the question box (AskUserQuestion) on a gate or an owner config change. The
//! PostToolUse hook records the pick as the owner's (`decision.picked`) only when the session runs interactively at
//! the owner's terminal with no agent behind it. The pick answers nothing itself: the asking session's follow-up
//! command (`decide answer D-n`, `config set`) is accepted against it, for the same decision, the same answer and,
//! for a merge gate, the PR head the owner saw.

use serde_json::json;

use super::{Ctx, emit, self_actor};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub decision: String,
    pub answer: String,
    /// The merge gate's PR head when the owner picked.
    pub head: Option<String>,
    /// The session whose question box it was.
    pub session: Option<String>,
    pub tool_use_id: String,
    pub at: Ts,
}

impl Pick {
    /// What an answer taken from this pick says it came from.
    pub fn context(&self) -> String {
        format!("the owner's pick in the question box (AskUserQuestion {})", self.tool_use_id)
    }
}

/// A merge gate's PR head now.
pub fn head_of(r: &dyn Reader, d: &Decision) -> Result<Option<String>> {
    if d.gate_for != Some(GateFor::Merge) {
        return Ok(None);
    }
    Ok(super::gate::pr_of(&d.unblocks).map(|u| r.pr(u)).transpose()?.flatten().and_then(|p| p.head_sha))
}

/// Records the owner's pick on `d` in the question box of `ctx`'s session.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision, answer: &str, tool_use_id: &str) -> Result<()> {
    let head = head_of(&*tx, d)?;
    let owner = Ctx { actor: self_actor(ctx.cfg), on_behalf_of: None, grant: None, ..ctx.clone() };
    let data = json!({"answer": answer, "head": head, "tool_use_id": tool_use_id});
    emit(tx, &owner, owner.event(ty::DECISION_PICKED).decision(&d.id).work(d.work_id.as_deref()).data(data))?;
    Ok(())
}

/// The owner's latest pick on a decision.
pub fn latest(r: &dyn Reader, decision: &str) -> Result<Option<Pick>> {
    let q = EventQuery {
        kinds: vec![ty::DECISION_PICKED.into()],
        decision_id: Some(decision.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().next().map(|e| {
        let text = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::to_string);
        Pick {
            decision: decision.to_string(),
            answer: text("answer").unwrap_or_default(),
            head: text("head"),
            session: e.session_id.clone(),
            tool_use_id: text("tool_use_id").unwrap_or_default(),
            at: e.ts,
        }
    }))
}

/// The owner's pick that covers `answer` to `d` from `session`: picked in that session's question box, the same
/// answer, and for a merge gate the head it still has.
pub fn covering(r: &dyn Reader, d: &Decision, session: Option<&str>, answer: &str) -> Result<Option<Pick>> {
    let Some(p) = latest(r, &d.id)? else { return Ok(None) };
    if session.is_none() || p.session.as_deref() != session {
        return Ok(None);
    }
    if !super::decide::same_answer_to(&d.options, &p.answer, answer) {
        return Ok(None);
    }
    if d.gate_for == Some(GateFor::Merge) {
        let now = head_of(r, d)?;
        let same = matches!((&p.head, &now), (Some(a), Some(b)) if super::gate::same_sha(a, b));
        if !same {
            return Ok(None);
        }
    }
    Ok(Some(p))
}

/// The answered owner config decision (`config set` of an owner key) that asks for exactly `command`, whose answer is
/// a yes the owner picked in the caller's question box: closed as used, so it approves one change. None when there
/// is none.
pub fn approve_command(tx: &mut dyn Tx, ctx: &Ctx, command: &str) -> Result<Option<String>> {
    let wanted = format!("run: `{command}`");
    let q = crate::store::DecisionQuery { states: vec![DecisionState::Answered], ..Default::default() };
    for d in tx.decisions(&q)? {
        if d.kind != DecisionKind::Command || !d.ask.contains(&wanted) {
            continue;
        }
        let Some(answer) = d.answer.as_deref() else { continue };
        let Some(p) = latest(&*tx, &d.id)? else { continue };
        let theirs = p.session.is_some() && p.session == ctx.session_id && p.answer == answer;
        if theirs && super::decide::polarity(answer) == Some(true) {
            let ev = ctx.event(ty::DECISION_DONE).decision(&d.id).data(json!({"applied": command}));
            emit(tx, ctx, ev)?;
            return Ok(Some(d.id));
        }
    }
    Ok(None)
}
