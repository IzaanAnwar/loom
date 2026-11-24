//! The management report of a plan (CER-491): one page a manager can read, generated from live data, never typed.
//! Status, phases with owners and their forecast against the approved baseline, what moved since the last report,
//! blockers with owners, risks (risk items, work done without QA proof, stale items), decisions waiting on the
//! owner, and research findings. Plain words: titles, not ids alone; no agent talk; everything through the export
//! mask. Each run keeps a snapshot (meta `report.<item>`) so the next one says what changed.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::Ctx;
use super::proposal::{self, LivePlan};
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, Tx};

const SNAPSHOT: &str = "report.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanReport {
    pub work_id: String,
    pub status: String,
    pub markdown: String,
}

/// Green when the P85 forecast meets the deadline and nothing blocks; amber when it slipped, the P50 meets it but
/// the P85 doesn't, or an item is stale; red when the P50 misses the deadline or a block stands.
fn status(live: &LivePlan, days_left: Option<f64>, stale: usize) -> (&'static str, String) {
    let f = &live.report.forecast;
    if live.report.blocking > 0 {
        return ("Red", format!("{} planning finding(s) block the plan", live.report.blocking));
    }
    if let Some(d) = days_left {
        if f.p50 > d {
            return ("Red", format!("the likely finish ({} working days) is after the deadline ({d})", f.p50));
        }
        if f.p85 > d {
            return ("Amber", format!("the safe finish ({} working days) is after the deadline ({d})", f.p85));
        }
    }
    if live.slip.is_some_and(|s| s > 1.0) || stale > 0 {
        return (
            "Amber",
            format!("{} working days later than approved; {stale} item(s) without news", live.slip.unwrap_or(0.0)),
        );
    }
    ("Green", "on plan".into())
}

pub fn plan_report(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str) -> Result<PlanReport> {
    let live = proposal::live(&*tx, ctx, work_id)?.ok_or_else(|| Error::not_found("approved plan", work_id))?;
    let parent = super::need_work(&*tx, work_id)?;
    let truth = super::truth::Truth::read(&*tx)?;
    let children: Vec<&str> = live.items.iter().filter_map(|i| i.child.as_deref()).collect();
    let stale: Vec<&str> = children.iter().copied().filter(|c| truth.stale.contains_key(*c)).collect();
    let days_left = live.deadline.as_deref().and_then(|d| {
        let end: crate::clock::Ts = format!("{d}T00:00:00Z").parse().ok()?;
        Some((end.secs_since(ctx.now) as f64 / 86_400.0 * 5.0 / 7.0).max(0.0).round())
    });
    let (rag, why) = status(&live, days_left, stale.len());
    let t = |s: &str| for_export(s);
    let mut md = Vec::new();
    md.push(format!("# {}", t(if live.outcome.is_empty() { &parent.title } else { &live.outcome })));
    md.push(format!("Status: **{rag}**: {why}. Report of {}.", &ctx.now.to_string()[..10]));
    let f = &live.report.forecast;
    let base = live.baseline.as_ref().map(|b| format!(" (approved: {} to {})", b.p50, b.p85)).unwrap_or_default();
    md.push(format!("Forecast: {} to {} working days left{base}; {}.", f.p50, f.p85, f.basis));
    let hill = super::hill::all(&*tx, ctx)?.into_iter().find(|h| h.work_id == work_id);
    if let Some(h) = hill {
        let side = if h.x < 50.0 {
            "uphill: still figuring it out"
        } else if h.x < 100.0 {
            "downhill: building what is known"
        } else {
            "done"
        };
        let stuck = if h.stuck { ", and it hasn't moved for days" } else { "" };
        md.push(format!("Hill: {}% ({side}){stuck}.", h.x));
    }
    md.push("## Phases".into());
    md.push("| Phase | Owners | Done | In progress | Not started | Finish (likely to safe) |".into());
    md.push("|---|---|---|---|---|---|".into());
    for p in &live.phases {
        let items: Vec<_> = live.items.iter().filter(|i| i.phase.as_deref() == Some(p.key.as_str())).collect();
        let mut owners: Vec<&str> = items.iter().filter_map(|i| i.accountable.as_deref()).collect();
        owners.sort_unstable();
        owners.dedup();
        let count = |pred: &dyn Fn(Option<Stage>) -> bool| items.iter().filter(|i| pred(i.stage)).count();
        let done = count(&|s| s.is_some_and(Stage::is_shipped));
        let going = count(&|s| s.is_some_and(|s| !s.is_terminal() && s != Stage::Planned));
        let fin = f.phases.get(&p.key).map(|(a, b)| format!("{a} to {b} days")).unwrap_or_else(|| "-".into());
        md.push(format!(
            "| {} | {} | {done} | {going} | {} | {fin} |",
            t(&p.title),
            owners.join(", "),
            items.len() - done - going
        ));
    }
    let snap_key = format!("{SNAPSHOT}{work_id}");
    let before: BTreeMap<String, String> =
        tx.meta(&snap_key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let now: BTreeMap<String, String> = live
        .items
        .iter()
        .map(|i| (i.title.clone(), i.stage.map(|s| s.words()).unwrap_or_else(|| "not started".into())))
        .collect();
    let moved: Vec<String> = now
        .iter()
        .filter(|(k, v)| before.get(*k).is_some_and(|b| b != *v))
        .map(|(k, v)| format!("- {}: {} → {v}", t(k), before[k]))
        .collect();
    md.push("## Since the last report".into());
    md.push(if before.is_empty() {
        "First report.".into()
    } else if moved.is_empty() {
        "No item moved.".into()
    } else {
        moved.join("\n")
    });
    md.push("## Blockers".into());
    let mut blockers = Vec::new();
    for i in &live.items {
        let Some(c) = &i.child else { continue };
        let w = super::need_work(&*tx, c)?;
        if w.blocked {
            blockers.push(format!(
                "- {} ({}): waits on {}",
                t(&i.title),
                i.accountable.as_deref().unwrap_or("no owner"),
                w.blocked_reasons.len()
            ));
        } else if let Some(h) = truth.stale.get(c) {
            blockers.push(format!(
                "- {} ({}): no news for {h} hours",
                t(&i.title),
                i.accountable.as_deref().unwrap_or("no owner")
            ));
        }
    }
    md.push(if blockers.is_empty() { "None.".into() } else { blockers.join("\n") });
    md.push("## Risks".into());
    let mut risks: Vec<String> = live
        .items
        .iter()
        .filter(|i| i.kind == "risk")
        .map(|i| format!("- {} ({})", t(&i.title), i.accountable.as_deref().unwrap_or("no owner")))
        .collect();
    for i in &live.items {
        if let Some(c) = &i.child
            && super::standing::unverified(&*tx, &super::need_work(&*tx, c)?)?
        {
            risks.push(format!("- {}: shipped without QA proof", t(&i.title)));
        }
    }
    for x in live.report.findings.iter().filter(|x| x.severity == crate::domain::planning::Severity::Warn).take(5) {
        risks.push(format!("- {}", t(&x.text)));
    }
    md.push(if risks.is_empty() { "None recorded.".into() } else { risks.join("\n") });
    md.push("## Decisions waiting on the owner".into());
    let mut asks = Vec::new();
    for c in children.iter().copied().chain([work_id]) {
        let q = DecisionQuery { states: vec![DecisionState::Open], work_id: Some(c.to_string()), ..Default::default() };
        asks.extend(
            tx.decisions(&q)?.into_iter().filter(|d| !d.waits_on_review()).map(|d| format!("- {}", t(&d.what))),
        );
    }
    md.push(if asks.is_empty() { "None.".into() } else { asks.join("\n") });
    md.push("## Research and competitor findings".into());
    let mut found = Vec::new();
    for i in live.items.iter().filter(|i| matches!(i.kind.as_str(), "research" | "competitor")) {
        let note = match &i.child {
            Some(c) => super::handoff::get(&*tx, c)?.map(|h| h.body_md.lines().next().unwrap_or_default().to_string()),
            None => None,
        };
        found.push(format!("- {}: {}", t(&i.title), t(note.as_deref().unwrap_or("no finding recorded yet"))));
    }
    md.push(if found.is_empty() { "None in this plan.".into() } else { found.join("\n") });
    tx.set_meta(&snap_key, &serde_json::to_string(&now)?)?;
    Ok(PlanReport { work_id: work_id.to_string(), status: rag.into(), markdown: md.join("\n\n") })
}
