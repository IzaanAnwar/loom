//! Where a card's item stands, for a manager (CER-500): its plan phase, when it is likely done, its place on the
//! hill and whether it is at risk. Read from the approved plan's forecast, the hill and the truth check, the same
//! state the board and the plan report show; nothing is estimated here.

use std::collections::BTreeMap;

use super::as_label;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::domain::ops::Ctx;
use crate::domain::ops::hill::{self, Hill};
use crate::domain::ops::proposal::{self, LivePlan};
use crate::domain::ops::report::{self, Eta};
use crate::domain::ops::truth::Truth;
use crate::error::Result;
use crate::store::Reader;

pub const PHASE_PREFIX: &str = "phase-";
pub const AT_RISK: &str = "at-risk";
/// Hill position 50 is the top: below it the work is still being figured out, above it it is being done.
const HILL_TOP: f64 = 50.0;

/// The labels loom adds and removes as the item moves; any other label it only adds.
pub fn is_status_label(label: &str) -> bool {
    label.eq_ignore_ascii_case(AT_RISK) || label.to_ascii_lowercase().starts_with(PHASE_PREFIX)
}

#[derive(Debug, Default, PartialEq)]
pub struct Progress {
    pub lines: Vec<String>,
    pub labels: Vec<String>,
}

/// One sync's read of plans, hills and the truth check, each plan worked out once however many cards it has.
pub struct Outlook {
    hills: BTreeMap<String, Hill>,
    truth: Truth,
    plans: BTreeMap<String, Option<LivePlan>>,
}

impl Outlook {
    pub fn read(r: &dyn Reader, ctx: &Ctx) -> Result<Outlook> {
        let hills = hill::all(r, ctx)?.into_iter().map(|h| (h.work_id.clone(), h)).collect();
        Ok(Outlook { hills, truth: Truth::read(r)?, plans: BTreeMap::new() })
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
                out.lines.push(format!("Phase: {title}"));
                out.labels.extend(as_label(&title.to_lowercase()).map(|s| format!("{PHASE_PREFIX}{s}")));
            }
        }
        if let Some(e) = &eta {
            out.lines.push(eta_line(e));
        }
        if let Some(h) = self.hills.get(&w.id) {
            out.lines.push(hill_line(h));
        }
        let risks = self.risks(w, eta.as_ref());
        if !risks.is_empty() {
            out.lines.push(format!("At risk: {}", risks.join("; ")));
            out.labels.push(AT_RISK.into());
        }
        Ok(out)
    }

    /// Slipping, blocked or without news: the report's reasons for Amber, for this one item.
    fn risks(&self, w: &Work, eta: Option<&Eta>) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(s) = eta.and_then(|e| e.slip).filter(|s| report::slipping(*s)) {
            out.push(format!("{s:.0} working days later than approved"));
        }
        if w.blocked && !w.stage.is_shipped() {
            out.push("blocked".into());
        }
        if let Some(hours) = self.truth.stale.get(&w.id) {
            out.push(format!("no news for {} days", hours / 24));
        }
        out
    }
}

fn eta_line(e: &Eta) -> String {
    let slip = match e.slip.map(f64::round) {
        Some(d) if d >= 1.0 => format!(", {d:.0} working day(s) later than approved"),
        Some(d) if d <= -1.0 => format!(", {:.0} working day(s) earlier than approved", -d),
        Some(_) => ", as approved".into(),
        None => String::new(),
    };
    format!("Likely done {}, at the latest {}{slip}", e.likely, e.latest)
}

fn hill_line(h: &Hill) -> String {
    let figuring = (h.x.min(HILL_TOP) / HILL_TOP * 100.0).round();
    let doing = ((h.x - HILL_TOP).max(0.0) / HILL_TOP * 100.0).round();
    let stuck = match h.since.filter(|_| h.stuck) {
        Some(since) => format!(", stuck since {}", report::working_date(since, 0.0)),
        None => String::new(),
    };
    if h.x < HILL_TOP {
        format!("Hill: figuring it out, {figuring:.0}% of the way up{stuck}")
    } else {
        format!("Hill: doing it, {doing:.0}% of the way down{stuck}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hill(x: f64, stuck: bool) -> Hill {
        Hill {
            work_id: "ENG-1".into(),
            title: String::new(),
            x,
            unknowns: 0,
            resolved: 0,
            children: 0,
            merged: 0,
            shipped: 0,
            since: Some("2026-11-20T10:00:00Z".parse().unwrap()),
            stuck,
        }
    }

    #[test]
    fn the_hill_reads_as_figuring_out_then_doing() {
        assert_eq!(hill_line(&hill(25.0, false)), "Hill: figuring it out, 50% of the way up");
        assert_eq!(hill_line(&hill(75.0, true)), "Hill: doing it, 50% of the way down, stuck since Fri 20 Nov");
    }

    #[test]
    fn the_date_line_says_the_slip_in_working_days() {
        let e = |slip| Eta { likely: "Wed 2 Dec".into(), latest: "Thu 3 Dec".into(), slip };
        assert_eq!(eta_line(&e(None)), "Likely done Wed 2 Dec, at the latest Thu 3 Dec");
        assert_eq!(eta_line(&e(Some(0.3))), "Likely done Wed 2 Dec, at the latest Thu 3 Dec, as approved");
        assert!(eta_line(&e(Some(2.4))).ends_with(", 2 working day(s) later than approved"));
        assert!(eta_line(&e(Some(-1.6))).ends_with(", 2 working day(s) earlier than approved"));
    }

    #[test]
    fn only_phase_and_at_risk_labels_are_status_labels() {
        assert!(is_status_label("at-risk") && is_status_label("Phase-p1") && !is_status_label("P1"));
    }
}
