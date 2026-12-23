//! The owner proofs loom took, as `owner.proof` events, so prompts per day are counted from the log.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::error::Result;
use crate::owner::Proof;
use crate::store::{EventQuery, Reader, Tx};

/// Records what this process asked the owner.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, proofs: &[Proof]) -> Result<()> {
    for p in proofs {
        let data = json!({
            "act": p.act,
            "critical": p.critical,
            "words": p.words,
            "asked": p.asked,
            "confirmed": p.confirmed,
            "unlocked_until": p.unlocked_until.map(Ts::from_unix_ms),
        });
        emit(tx, ctx, ctx.event(ty::OWNER_PROOF).subject(p.act.as_str()).data(data))?;
    }
    Ok(())
}

/// One UTC day's owner proofs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Day {
    pub day: String,
    /// Dialogs shown.
    pub asked: u64,
    /// Of those, for critical acts.
    pub critical: u64,
    /// Processes whose ordinary act went through on the open window, with no dialog.
    pub on_window: u64,
}

/// The owner's unlock window and his prompts per day.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Status {
    pub unlocked_until: Option<Ts>,
    pub unlock_for: String,
    pub days: Vec<Day>,
}

/// Each of the last `days` days with any proof, newest first.
pub fn per_day(r: &dyn Reader, now: Ts, days: u64) -> Result<Vec<Day>> {
    let since = now.minus(Duration::from_secs(days * 86_400));
    let events =
        r.events(&EventQuery { kinds: vec![ty::OWNER_PROOF.into()], since: Some(since), ..Default::default() })?;
    let mut out: BTreeMap<String, Day> = BTreeMap::new();
    for e in events {
        let day = e.ts.to_string().chars().take(10).collect::<String>();
        let d = out.entry(day.clone()).or_insert(Day { day, asked: 0, critical: 0, on_window: 0 });
        let flag = |k: &str| e.data.get(k).and_then(serde_json::Value::as_bool).unwrap_or(false);
        match flag("asked") {
            true => {
                d.asked += 1;
                d.critical += u64::from(flag("critical"));
            }
            false => d.on_window += 1,
        }
    }
    Ok(out.into_values().rev().collect())
}

pub fn status(r: &dyn Reader, cfg: &crate::config::Config, now: Ts) -> Result<Status> {
    Ok(Status {
        unlocked_until: crate::owner::unlocked_until().map(Ts::from_unix_ms),
        unlock_for: super::settings::get(r, cfg, crate::owner::UNLOCK_FOR)?,
        days: per_day(r, now, 7)?,
    })
}
