//! Full throttle: while on, the merge gate keeps its quality checks (CI or local proof, an independent review on
//! the head, the council's evidence checks) and drops the owner's waits (the look before an agent's merge, and the
//! merge allowlist for the owner's own repos). Only the owner turns it on; anyone may turn it off.

use serde_json::json;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Throttle;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

use super::{Ctx, emit};

/// Full throttle as it stands at `now`: the newest `throttle.on`, unless it ended (`until`) or was turned off.
pub fn active(r: &dyn Reader, now: Ts) -> Result<Option<Throttle>> {
    let q = EventQuery {
        kinds: vec![ty::THROTTLE_ON.into(), ty::THROTTLE_OFF.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let Some(newest) = r.events(&q)?.pop() else { return Ok(None) };
    if newest.kind != ty::THROTTLE_ON {
        return Ok(None);
    }
    let until = newest.data.get("until").and_then(|v| v.as_str()).map(str::parse::<Ts>).transpose()?;
    if until.is_some_and(|u| u <= now) {
        return Ok(None);
    }
    Ok(Some(Throttle { id: newest.id, by: newest.actor_id, since: newest.ts, until }))
}

pub fn is_on(r: &dyn Reader, now: Ts) -> Result<bool> {
    Ok(active(r, now)?.is_some())
}

/// The owner's words for turning it on, as his system check shows them.
pub fn words(until: Option<Ts>) -> String {
    match until {
        Some(u) => format!("turn on full throttle until {u}: agents merge and deploy to QA without asking you"),
        None => "turn on full throttle with no end: agents merge and deploy to QA without asking you".into(),
    }
}

/// Turns it on (or moves its end): the owner's own critical act.
pub fn on(tx: &mut dyn Tx, ctx: &Ctx, until: Option<Ts>) -> Result<Throttle> {
    if !ctx.is_human() {
        return Err(Error::refused(
            "only the owner turns on full throttle, from his own terminal (`loom throttle full`) or the board; an \
             agent never does, whatever access it has",
        ));
    }
    if until.is_some_and(|u| u <= ctx.now) {
        return Err(Error::usage("--for ends in the past"));
    }
    ctx.prove_owner_for(crate::owner::Act::FullThrottle, &words(until))?;
    emit(tx, ctx, ctx.event(ty::THROTTLE_ON).subject("full").data(json!({"until": until})).notify(None))?;
    active(tx, ctx.now)?.ok_or_else(|| Error::internal("full throttle was not recorded"))
}

/// Turns it off; with it off already it changes nothing. Anyone may.
pub fn off(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Option<Throttle>> {
    let Some(t) = active(tx, ctx.now)? else { return Ok(None) };
    emit(tx, ctx, ctx.event(ty::THROTTLE_OFF).subject(t.id.clone()).notify(None))?;
    Ok(Some(t))
}

/// One line for the brief, the status line and the hooks' context.
pub fn line(t: &Throttle) -> String {
    let until = t.until.map(|u| format!(" until {u}")).unwrap_or_default();
    format!(
        "Full throttle on{until} (since {}, by {}): merge your own ready PRs and deploy to QA without asking the \
         owner; decide non-critical things yourself and log them; only critical acts and asks (prod, money, secrets, \
         deletes, grants) wait for him.",
        t.since, t.by
    )
}
