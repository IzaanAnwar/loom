//! Full access for agents. The owner grants it from a terminal (`loom grant full-access`); while it is
//! active, agent callers pass the owner-only checks through `Ctx::as_owner`, and every event they write
//! there carries `on_behalf_of` and `grant`. The grant is the `grant.given` event; `grant.revoked` ends it,
//! and so does its `until`.

use serde_json::json;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Grant;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

use super::{Ctx, emit};

/// The newest grant, active or not; `None` when none was ever given.
pub fn latest(r: &dyn Reader, now: Ts) -> Result<Option<Grant>> {
    let newest = |kind: &str, subject: Option<String>| {
        r.events(&EventQuery {
            kinds: vec![kind.to_string()],
            subject,
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        })
        .map(|mut v| v.pop())
    };
    let Some(given) = newest(ty::GRANT_GIVEN, None)? else { return Ok(None) };
    let until = given.data.get("until").and_then(|v| v.as_str()).map(str::parse::<Ts>).transpose()?;
    let revoked = newest(ty::GRANT_REVOKED, Some(given.id.clone()))?;
    Ok(Some(Grant {
        active: revoked.is_none() && until.is_none_or(|u| now < u),
        id: given.id,
        granted_by: given.actor_id,
        granted_at: given.ts,
        until,
        revoked_by: revoked.as_ref().map(|e| e.actor_id.clone()),
        revoked_at: revoked.map(|e| e.ts),
    }))
}

pub fn active(r: &dyn Reader, now: Ts) -> Result<Option<Grant>> {
    Ok(latest(r, now)?.filter(|g| g.active))
}

/// Only a human caller grants or revokes: an agent must never widen its own access.
fn human_only(ctx: &Ctx, what: &str, words: Option<&str>) -> Result<()> {
    if ctx.is_human() {
        // Widening agents' access is critical (`owner::Act::Grant`), asked every time; taking it back is ordinary.
        return match words {
            Some(w) => ctx.prove_owner_for(crate::owner::Act::Grant, w),
            None => ctx.prove_owner(),
        };
    }
    Err(Error::refused(format!(
        "only the owner can {what} agents' full access, from a terminal outside Claude Code (this caller is {})",
        ctx.actor.id
    )))
}

/// A new grant; it replaces an active one (to change its expiry).
pub fn give(tx: &mut dyn Tx, ctx: &Ctx, until: Option<Ts>) -> Result<Grant> {
    let words = match until {
        Some(u) => format!("give agents full access until {u}"),
        None => "give agents full access with no end".to_string(),
    };
    human_only(ctx, "grant", Some(&words))?;
    if until.is_some_and(|u| u <= ctx.now) {
        return Err(Error::usage("--until is in the past"));
    }
    let ev = ctx.event(ty::GRANT_GIVEN).subject("full_access").data(json!({"until": until}));
    emit(tx, ctx, ev.notify(None))?;
    latest(tx, ctx.now)?.ok_or_else(|| Error::internal("the grant was not recorded"))
}

/// Ends the active grant; with none active it changes nothing.
pub fn revoke(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Option<Grant>> {
    human_only(ctx, "revoke", None)?;
    if let Some(g) = active(tx, ctx.now)? {
        emit(tx, ctx, ctx.event(ty::GRANT_REVOKED).subject(g.id).notify(None))?;
    }
    latest(tx, ctx.now)
}

/// Records an owner-only action that writes nothing else (`serve`, `ui`) taken under the grant.
pub fn used(tx: &mut dyn Tx, ctx: &Ctx, what: &str) -> Result<()> {
    if ctx.on_behalf_of.is_some() {
        emit(tx, ctx, ctx.event(ty::GRANT_USED).subject(what))?;
    }
    Ok(())
}
