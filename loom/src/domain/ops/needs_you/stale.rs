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

/// The PRs a decision asks about: loom's merge line's PR, the PR its why ends naming, and a PR its headline names when
/// the headline is about merging.
pub(super) fn asked_prs(r: &dyn Reader, cfg: &Config, d: &Decision) -> Result<Vec<String>> {
    let mut out: Vec<String> = merge::line_mark(r, d)?.map(|m| m.pr).into_iter().collect();
    out.extend(gate::pr_of(&d.unblocks).map(str::to_string));
    if d.what.to_lowercase().contains("merge") {
        let words = d.what.split(|c: char| c.is_whitespace() || "()[]{},;\"'`<>".contains(c));
        out.extend(words.filter(|w| w.contains('#') || w.contains("/pull/")).filter_map(|w| proof::pr_url(cfg, w)));
    }
    out.dedup();
    Ok(out)
}

/// Why open decision `d` is stale, or None while it still asks something. A release, prod or done gate outlives its
/// PR's merge, so only its time can make it stale.
pub fn stale_why(r: &dyn Reader, cfg: &Config, d: &Decision, now: Ts) -> Result<Option<String>> {
    if d.state != DecisionState::Open || d.kind == DecisionKind::Note {
        return Ok(None);
    }
    if let Some(until) = super::rows::extras(r, &d.id)?.until
        && until < now
    {
        return Ok(Some(format!("its time passed ({until})")));
    }
    if matches!(d.gate_for, Some(GateFor::Release | GateFor::Prod | GateFor::Done)) {
        return Ok(None);
    }
    for url in asked_prs(r, cfg, d)? {
        let Some(pr) = r.pr(&url)? else { continue };
        let label = proof::label(cfg, &pr);
        match pr.state {
            PrState::Merged => return Ok(Some(format!("{label} merged"))),
            PrState::Closed => return Ok(Some(format!("{label} closed without merging"))),
            _ => {}
        }
    }
    Ok(None)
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
