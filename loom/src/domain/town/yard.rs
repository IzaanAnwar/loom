//! The workshop yard as the town shows it: its plots and what it may still spend.

use std::collections::BTreeMap;

use super::view::{PlotView, YardBudget};
use crate::domain::ops::{Ctx, yard};
use crate::error::Result;

/// Open plots and those closed in the last day.
pub fn plots(r: &dyn crate::store::Reader, ctx: &Ctx) -> Result<BTreeMap<String, PlotView>> {
    let day = ctx.now.minus(std::time::Duration::from_secs(24 * 3600));
    Ok(yard::plots(r, ctx.now)?
        .into_values()
        .filter(|p| p.state == yard::PlotState::Open || p.expires_at >= day)
        .map(|p| {
            let view = PlotView {
                id: p.id.clone(),
                repo: p.repo,
                branch: p.branch,
                by: p.by,
                opened_at: p.opened_at,
                expires_at: p.expires_at,
                state: p.state.as_str().into(),
                work: p.work,
            };
            (p.id, view)
        })
        .collect())
}

pub fn budget(r: &dyn crate::store::Reader, ctx: &Ctx) -> Result<YardBudget> {
    let used = yard::plots(r, ctx.now)?.values().filter(|p| p.state == yard::PlotState::Open).count() as u32;
    let spend = yard::spent(r, ctx.now)?;
    Ok(YardBudget {
        slots: yard::SLOTS,
        used,
        spent: spend.minutes,
        budget: yard::BUDGET_MINUTES,
        next_drop_at: spend.next_drop_at,
        push: false,
    })
}
