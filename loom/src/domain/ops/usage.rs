use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::Tx;

use super::Ctx;

pub fn sample(tx: &mut dyn Tx, ctx: &Ctx, window: &str, pct: f64, resets_at: Option<Ts>) -> Result<UsageSample> {
    if !(0.0..=100.0).contains(&pct) {
        return Err(Error::usage(format!("--pct {pct} is not a percentage")));
    }
    let s = UsageSample { ts: ctx.now, window: window.to_string(), pct, resets_at };
    tx.insert_usage(&s)?;
    Ok(s)
}
