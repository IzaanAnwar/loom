//! Where a card's item stands, for a manager (CER-500): its plan phase, when it is likely done and whether it is at
//! risk. Read from the approved plan's forecast and the truth check, with the risks the progress rows use
//! (`ops::epic_rows`); nothing is estimated here.

use std::collections::BTreeMap;

use super::as_label;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::domain::ops::{Ctx, epic_rows};
use crate::domain::ops::proposal::{self, LivePlan};
use crate::domain::ops::report::{self, Eta};
use crate::domain::ops::truth::Truth;
use crate::error::Result;
use crate::store::Reader;

pub const PHASE_PREFIX: &str = "phase-";
pub const AT_RISK: &str = "at-risk";

/// The labels loom adds and removes as the item moves; any other label it only adds.
pub fn is_status_label(label: &str) -> bool {
    label.eq_ignore_ascii_case(AT_RISK) || label.to_ascii_lowercase().starts_with(PHASE_PREFIX)
}

/// Where a card's item stands, each line on its own so the card can order them for a manager.
#[derive(Debug, Default, PartialEq)]
pub struct Progress {
    /// "Phase: First reminder end to end".
    pub phase: Option<String>,
    /// "Ready to ship likely Wed 2 Dec, at the latest Thu 3 Dec"; None without an approved plan's forecast.
    pub eta: Option<String>,
    /// The latest date as the card's due date ("2026-12-03"), from the same forecast.
    pub due: Option<String>,
    /// Why it is at risk, in business words; empty when nothing is.
    pub risks: Vec<String>,
    pub labels: Vec<String>,
}

/// One sync's read of plans and the truth check, each plan worked out once however many cards it has.
pub struct Outlook {
    truth: Truth,
    plans: BTreeMap<String, Option<LivePlan>>,
}

impl Outlook {
    pub fn read(r: &dyn Reader) -> Result<Outlook> {
        Ok(Outlook { truth: Truth::read(r)?, plans: BTreeMap::new() })
    }

    fn plan(&mut self, r: &dyn Reader, ctx: &Ctx, parent: &str) -> Result<Option<&LivePlan>> {
        if !self.plans.contains_key(parent) {
            self.plans.insert(parent.to_string(), proposal::live(r, ctx, parent)?);
        }
        Ok(self.plans.get(parent).and_then(Option::as_ref))
    }

    pub fn of(&mut self, r: &dyn Reader, ctx: &Ctx, w: &Work) -> Result<Progress> {
        let mut out = Progress::default();
        let mut eta = self.plan(r, ctx, &w.id)?.and_then(|p| report::eta(p, None, ctx.now));
        if let Some(parent) = w.parent_id.as_deref()
            && let Some(plan) = self.plan(r, ctx, parent)?
            && let Some(item) = plan.items.iter().find(|i| i.child.as_deref() == Some(w.id.as_str()))
        {
            eta = eta.or_else(|| report::eta(plan, Some(&item.key), ctx.now));
            if let Some(phase) = plan.phases.iter().find(|p| item.phase.as_deref() == Some(p.key.as_str())) {
                let title = for_export(&phase.title);
                out.phase = Some(format!("Phase: {title}"));
                out.labels.extend(as_label(&title.to_lowercase()).map(|s| format!("{PHASE_PREFIX}{s}")));
            }
        }
        out.eta = eta.as_ref().map(eta_line);
        out.due = eta.as_ref().map(|e| report::working_day(ctx.now, e.days.1).to_string()[..10].to_string());
        let slip = eta.as_ref().and_then(|e| e.slip);
        let own = self.plan(r, ctx, &w.id)?.cloned();
        out.risks = epic_rows::risks(r, ctx, &self.truth, w, own.as_ref(), slip)?.0;
        if !out.risks.is_empty() {
            out.labels.push(AT_RISK.into());
        }
        Ok(out)
    }
}

fn eta_line(e: &Eta) -> String {
    let slip = match e.slip.map(f64::round) {
        Some(d) if d >= 1.0 => format!(", {d:.0} working day(s) later than approved"),
        Some(d) if d <= -1.0 => format!(", {:.0} working day(s) earlier than approved", -d),
        Some(_) => ", as approved".into(),
        None => String::new(),
    };
    format!("Ready to ship likely {}, at the latest {}{slip}", e.likely, e.latest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_date_line_says_the_slip_in_working_days() {
        let e = |slip| Eta { likely: "Wed 2 Dec".into(), latest: "Thu 3 Dec".into(), slip, days: (5.0, 6.0) };
        assert_eq!(eta_line(&e(None)), "Ready to ship likely Wed 2 Dec, at the latest Thu 3 Dec");
        assert_eq!(eta_line(&e(Some(0.3))), "Ready to ship likely Wed 2 Dec, at the latest Thu 3 Dec, as approved");
        assert!(eta_line(&e(Some(2.4))).ends_with(", 2 working day(s) later than approved"));
        assert!(eta_line(&e(Some(-1.6))).ends_with(", 2 working day(s) earlier than approved"));
    }

    #[test]
    fn only_phase_and_at_risk_labels_are_status_labels() {
        assert!(is_status_label("at-risk") && is_status_label("Phase-p1") && !is_status_label("P1"));
    }
}
