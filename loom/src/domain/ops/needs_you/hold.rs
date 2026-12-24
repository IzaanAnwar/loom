//! A hold on a row: the owner or an agent says a PR or a decision must not be acted on yet, and why. A held row
//! shows "on hold: <reason>" and is never ready; taking the hold off makes it ready again.

use serde_json::json;

use super::super::{Ctx, emit};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// Puts `subject` (a decision id or a PR url) on hold with `reason`, or takes the hold off (`on` false).
pub fn set_hold(tx: &mut dyn Tx, ctx: &Ctx, subject: &str, on: bool, reason: Option<&str>) -> Result<()> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    if on && reason.is_none() {
        return Err(Error::usage("a hold needs its reason: --reason \"<why it must wait>\""));
    }
    if on && !ctx.is_human() && owner_only(&*tx, subject)? {
        return Err(Error::refused(format!(
            "{subject} is a prod or security ask: only the owner puts it on hold, so an agent can't hide its buttons"
        )));
    }
    let ev = ctx.event(super::HOLD_EVENT).subject(subject);
    let ev = match subject.starts_with("D-") {
        true => ev.decision(subject),
        false => ev,
    };
    emit(tx, ctx, ev.data(json!({"on": on, "reason": reason})))?;
    Ok(())
}

/// Whether only the owner may hold `subject`: a release or prod gate, or a decision about prod or security.
fn owner_only(r: &dyn Reader, subject: &str) -> Result<bool> {
    let Some(d) = r.decision(subject)? else { return Ok(false) };
    let critical = crate::owner::Act::of_gate(d.gate_for).critical();
    let stakes = super::order::stakes_of(&format!("{}\n{}", d.what, d.unblocks));
    Ok(critical || stakes != super::Stakes::Normal)
}

/// Why `subject` is on hold, or None when it isn't.
pub fn held(r: &dyn Reader, subject: &str) -> Result<Option<String>> {
    let q = EventQuery {
        kinds: vec![super::HOLD_EVENT.into()],
        subject: Some(subject.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let Some(last) = r.events(&q)?.into_iter().next() else { return Ok(None) };
    if last.data.get("on").and_then(|v| v.as_bool()) != Some(true) {
        return Ok(None);
    }
    Ok(Some(last.data.get("reason").and_then(|v| v.as_str()).unwrap_or("on hold").to_string()))
}
