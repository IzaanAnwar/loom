//! "Still needed?": an agent's ask that has waited two days with nothing new is checked with its asker. The asker
//! keeps it (`loom decide still D-n`) or drops it; one it can't confirm (no answer in half a day, or its session
//! ended) moves to a quiet Stale fold, out of the count.

use serde_json::json;

use crate::clock::Ts;
use crate::domain::model::{Decision, DecisionKind, DecisionState};
use crate::domain::ops::{Ctx, emit, gate};
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

/// loom asked the asker whether its ask is still needed (`{text}`).
pub const STILL_ASKED: &str = "needs_you.still_asked";
/// The asker said its ask is still needed.
pub const STILL_NEEDED: &str = "needs_you.still_needed";

/// How long an ask waits before loom checks it with its asker.
const CHECK_AFTER: std::time::Duration = std::time::Duration::from_secs(48 * 3600);
/// How long the asker has to say it is still needed.
const ANSWER_WITHIN: std::time::Duration = std::time::Duration::from_secs(12 * 3600);

/// Whether `d` can go stale at all: only a plain question or a chore. A gate, an approval and any prod or security
/// ask wait for the owner however long it takes, whatever became of their asker.
fn may_go_stale(d: &Decision) -> bool {
    let plain =
        matches!(d.kind, DecisionKind::Decision | DecisionKind::Task | DecisionKind::Command | DecisionKind::Note);
    let stakes = super::order::stakes_of(&format!("{}\n{}", d.what, d.unblocks));
    plain && d.gate_for.is_none() && stakes == super::Stakes::Normal
}

/// When loom last asked about `d`, and when its asker last said it is still needed.
fn last(r: &dyn Reader, d: &Decision) -> Result<(Option<Ts>, Option<Ts>)> {
    let at = |kind: &str| -> Result<Option<Ts>> {
        let q = EventQuery {
            decision_id: Some(d.id.clone()),
            kinds: vec![kind.into()],
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        };
        Ok(r.events(&q)?.into_iter().next().map(|e| e.ts))
    };
    Ok((at(STILL_ASKED)?, at(STILL_NEEDED)?))
}

/// Asks the asker of every agent ask quiet for two days whether it is still needed, once. Returns the ids asked.
pub fn check(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Vec<String>> {
    let q = DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    let mut due = Vec::new();
    for d in tx.decisions(&q)? {
        let Some(asker) = d.asked_by_session.clone().filter(|_| may_go_stale(&d)) else { continue };
        let (asked, kept) = last(&*tx, &d)?;
        let since = [Some(d.opened_at), kept].into_iter().flatten().max().unwrap_or(d.opened_at);
        let already = asked.is_some_and(|a| a >= since);
        if !already && ctx.now.secs_since(since) >= CHECK_AFTER.as_secs() as i64 {
            due.push((d, asker));
        }
    }
    if due.is_empty() {
        return Ok(Vec::new());
    }
    let loom = gate::loom_ctx(tx, ctx)?;
    let mut out = Vec::new();
    for (d, asker) in due {
        let text = format!(
            "Still needed? {} (\"{}\") has waited two days on Needs you. Keep it: `loom decide still {}`; or withdraw \
             it: `loom decide drop {}`. Without an answer it moves to the owner's Stale fold.",
            d.id, d.what, d.id, d.id
        );
        let ev = loom.event(STILL_ASKED).decision(&d.id).work(d.work_id.as_deref()).notify(Some(&asker));
        emit(tx, &loom, ev.data(json!({"text": text})))?;
        out.push(d.id);
    }
    Ok(out)
}

/// Whether `d` is stale: loom asked whether it is still needed and its asker didn't say so in time, or can't.
pub fn is_stale(r: &dyn Reader, d: &Decision, now: Ts) -> Result<bool> {
    // A held ask waits on purpose: it stays where its hold shows.
    if !may_go_stale(d) || super::held(r, &d.id)?.is_some() {
        return Ok(false);
    }
    let (Some(asked), kept) = last(r, d)? else { return Ok(false) };
    if kept.is_some_and(|k| k >= asked) {
        return Ok(false);
    }
    let gone = match d.asked_by_session.as_deref() {
        Some(s) => r.session(s)?.is_none_or(|s| s.ended_at.is_some()),
        None => true,
    };
    Ok(gone || now.secs_since(asked) >= ANSWER_WITHIN.as_secs() as i64)
}

/// The asker says its ask `id` is still needed: it leaves the Stale fold and is checked again in two days. Only
/// the session that asked can say so.
pub fn still(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<()> {
    let d = tx.decision(id)?.ok_or_else(|| Error::not_found("decision", id))?;
    if d.state != DecisionState::Open {
        return Err(Error::refused(format!("{id} is already {}", d.state)));
    }
    if d.asked_by_session.is_none() || d.asked_by_session != ctx.session_id {
        return Err(Error::refused(format!("only the session that asked {id} says whether it is still needed")));
    }
    let ev = ctx.event(STILL_NEEDED).decision(id).work(d.work_id.as_deref());
    emit(tx, ctx, ev.data(json!({})))?;
    Ok(())
}
