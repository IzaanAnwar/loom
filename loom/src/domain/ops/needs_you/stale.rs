//! Stale rows close themselves: a row asking about a PR that has merged or closed, or one whose time is past. loom
//! drops the decision with a note saying why, and its asking session hears of it.

use serde_json::json;

use super::super::{Ctx, emit, gate, merge, proof};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, Reader, Tx};

/// The PR a decision asks to merge or look at, as recorded when it was asked: loom's own merge or look line's PR, or
/// the ask's `--pr`. Never read from its words.
pub(super) fn asked_pr(r: &dyn Reader, d: &Decision) -> Result<Option<String>> {
    if let Some(m) = merge::line_mark(r, d)? {
        return Ok(Some(m.pr));
    }
    Ok(super::rows::extras(r, &d.id)?.pr)
}

/// Why open decision `d` is stale, or None while it still asks something: its time passed, or the PR it was asked
/// about merged or closed after it was asked.
pub fn stale_why(r: &dyn Reader, cfg: &Config, d: &Decision, now: Ts) -> Result<Option<String>> {
    if d.state != DecisionState::Open || d.kind == DecisionKind::Note {
        return Ok(None);
    }
    if let Some(until) = super::rows::extras(r, &d.id)?.until
        && until < now
    {
        return Ok(Some(format!("its time passed ({until})")));
    }
    // A release, prod or done gate outlives its PR's merge: only its time makes it stale.
    if matches!(d.gate_for, Some(GateFor::Release | GateFor::Prod | GateFor::Done)) {
        return Ok(None);
    }
    let Some(pr) = asked_pr(r, d)?.map(|url| r.pr(&url)).transpose()?.flatten() else { return Ok(None) };
    let label = proof::label(cfg, &pr);
    let ended = match pr.state {
        PrState::Merged => Some((pr.merged_at, format!("{label} merged"))),
        PrState::Closed => Some((pr.detail.closed_at, format!("{label} closed without merging"))),
        _ => None,
    };
    // A question asked after the PR ended is about what came after, not about the PR.
    Ok(ended.filter(|(at, _)| at.is_none_or(|at| d.opened_at <= at)).map(|(_, why)| why))
}

/// Closes every stale open decision as loom, with a note; returns each closed id with why.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<(String, String)>> {
    let q = DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    let mut stale = Vec::new();
    for d in tx.decisions(&q)? {
        if let Some(why) = stale_why(&*tx, ctx.cfg, &d, ctx.now)? {
            stale.push((d, why));
        }
    }
    // Asks quiet for two days are checked with their askers: one they can't confirm moves to the Stale fold.
    super::still::check(tx, ctx)?;
    if stale.is_empty() {
        return Ok(Vec::new());
    }
    let loom = gate::loom_ctx(tx, ctx)?;
    let mut out = Vec::new();
    for (d, why) in stale {
        let note = format!("closed as stale: {why}");
        let ev = loom.event(ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
        let ev = ev.data(json!({"reason": note, super::STALE_REASON: true}));
        let ev = match d.asked_by_session.as_deref() {
            Some(asker) => ev.notify(Some(asker)),
            None => ev,
        };
        emit(tx, &loom, ev)?;
        out.push((d.id, why));
    }
    Ok(out)
}
