use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

use super::Ctx;

/// Records a usage window's sample for `account`, else for the calling session's account (unknown: `""`).
pub fn sample(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    window: &str,
    pct: f64,
    resets_at: Option<Ts>,
    account: Option<&str>,
) -> Result<UsageSample> {
    if !(0.0..=100.0).contains(&pct) {
        return Err(Error::usage(format!("--pct {pct} is not a percentage")));
    }
    let account = match account.map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) if a.len() > 128 || a.contains(['/', '\\']) => {
            return Err(Error::usage("--account is a Claude config dir's name, such as .claude-work"));
        }
        Some(a) => a.to_string(),
        None => account_of(&*tx, ctx)?.unwrap_or_default(),
    };
    let s = UsageSample { ts: ctx.now, window: window.to_string(), pct, resets_at, account };
    tx.insert_usage(&s)?;
    Ok(s)
}

/// The Claude account the calling session runs under, when its hooks saw it.
pub fn account_of(r: &dyn Reader, ctx: &Ctx) -> Result<Option<String>> {
    let Some(sid) = ctx.session_id.as_deref() else { return Ok(None) };
    Ok(r.session(sid)?.and_then(|s| s.account).filter(|a| !a.is_empty()))
}

/// The newest sample of `window` that speaks for the caller: its own account's when the account is known (another
/// account's usage never stops this one's builders), else the newest of any account, as before accounts were kept.
pub fn latest_for(r: &dyn Reader, ctx: &Ctx, window: &str) -> Result<Option<UsageSample>> {
    match account_of(r, ctx)? {
        Some(a) => r.latest_usage_of(window, &a),
        None => r.latest_usage(window),
    }
}
