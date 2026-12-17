//! Plan proposals: an agent's `work decompose --propose` asks the owner to approve a plan, and the decision's
//! `decision.asked` carries the parsed plan and its SHA-256, so what gets created is exactly what the owner saw.

use std::collections::BTreeMap;

use serde_json::json;
use sha2::{Digest, Sha256};

use super::roadmap::Proposal;
use super::{Ctx, decide, need_work, work};
use crate::domain::event::ty;
use crate::domain::input::{DecisionAsk, PlanFile};
use crate::domain::model::*;
use crate::domain::planning::{self, Report};
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

pub const APPROVE: &str = "Approve";

/// An answer that approves a plan: "Approve", in any case, with or without the "(Recommended)" a pop-up adds to the
/// option it recommends.
pub fn approves(answer: &str) -> bool {
    let a = answer.trim();
    let a = a.strip_suffix("(Recommended)").or_else(|| a.strip_suffix("(recommended)")).unwrap_or(a);
    a.trim().eq_ignore_ascii_case(APPROVE)
}
pub const CHANGE: &str = "Change it";

pub fn sha256(plan: &PlanFile) -> Result<String> {
    Ok(Sha256::digest(serde_json::to_vec(plan)?).iter().map(|b| format!("{b:02x}")).collect())
}

/// The plan a proposal decision carries, with its hash; None for any other decision.
pub fn stored(r: &dyn Reader, decision_id: &str) -> Result<Option<(PlanFile, String)>> {
    let q = EventQuery {
        decision_id: Some(decision_id.to_string()),
        kinds: vec![ty::DECISION_ASKED.to_string()],
        limit: Some(1),
        ..Default::default()
    };
    let Some(e) = r.events(&q)?.pop() else { return Ok(None) };
    let (Some(plan), Some(sha)) = (e.data.get("plan"), e.data.get("plan_sha256").and_then(|s| s.as_str())) else {
        return Ok(None);
    };
    Ok(Some((serde_json::from_value(plan.clone())?, sha.to_string())))
}

/// `items` are `plan`'s, in its order. "After" names them by key: they have no ids until the plan is applied.
fn table(plan: &PlanFile, items: &[PlanItem]) -> String {
    let mut t = vec!["| Key | Title | Type | Repo | After |".to_string(), "|---|---|---|---|---|".to_string()];
    for (i, planned) in items.iter().zip(&plan.items) {
        let cell = |s: &str| s.replace('|', "\\|");
        t.push(format!(
            "| {} | {} | {} | {} | {} |",
            cell(&i.key),
            cell(&i.title),
            i.kind,
            i.repo.as_deref().unwrap_or("-"),
            if planned.blocked_by.is_empty() { "-".to_string() } else { planned.blocked_by.join(", ") }
        ));
    }
    t.join("\n")
}

/// The plan as the owner will see it: owners proposed for unassigned items written in (the owner approves them with
/// the plan, each with its why), and the planning report of that plan. A plan's `accepted` findings count only when
/// the owner proposes it: an agent writing `accepted` into a plan accepts nothing (review S9).
pub fn planned(r: &dyn Reader, ctx: &Ctx, parent_id: &str, plan: &PlanFile) -> Result<(PlanFile, Report)> {
    let facts = super::plan_facts::facts(r, ctx.cfg, parent_id, plan, ctx.now)?;
    let proposed = planning::report_with(plan, &facts, ctx.is_human());
    let mut out = plan.clone();
    for a in &proposed.assignments {
        if let Some(i) = out.items.iter_mut().find(|i| i.key == a.item) {
            i.accountable = Some(a.person.clone());
        }
    }
    let report = planning::report_with(&out, &facts, ctx.is_human());
    Ok((out, Report { assignments: proposed.assignments, ..report }))
}

/// The report as text: forecast, critical path, assignments with why, then findings, blocks first.
pub fn report_text(r: &Report) -> String {
    let f = &r.forecast;
    let mut out = vec![format!(
        "Forecast: likely {} working days, at the latest {} ({}). Sets the finish date: {}",
        f.p50,
        f.p85,
        f.basis,
        f.critical_path.join(" → ")
    )];
    for (phase, (p50, p85)) in &f.phases {
        out.push(format!("  phase {phase}: likely {p50}, at the latest {p85}"));
    }
    for a in &r.assignments {
        out.push(format!("Owner proposed for {}: {} ({})", a.item, a.person, a.why));
    }
    let mut findings: Vec<&planning::Finding> = r.findings.iter().collect();
    findings.sort_by_key(|x| (x.severity != planning::Severity::Block, x.id.clone()));
    for x in findings {
        let sev = match x.severity {
            planning::Severity::Block => "BLOCK",
            planning::Severity::Warn => "warn ",
        };
        let acc = if x.accepted { " (accepted)" } else { "" };
        out.push(format!("{sev} {}{acc}: {}", x.id, x.text));
    }
    out.join("\n")
}

/// A proposed plan as its card shows it: what saying yes creates, and what to know first.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct PlanCard {
    pub parent: String,
    pub items: Vec<PlanCardItem>,
    pub forecast: String,
    pub notes: Vec<String>,
    /// Who passed on the owner's yes, while the owner's own still has to create the items.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relayed_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct PlanCardItem {
    pub key: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: WorkType,
    pub repo: Option<String>,
    pub owner: Option<String>,
    /// The keys (or ids of existing items) it comes after.
    pub after: Vec<String>,
}

/// The card of plan decision `d`, None when it carries no plan or no longer waits on the owner.
pub fn plan_card(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<Option<PlanCard>> {
    let Some((plan, _)) = stored(r, &d.id)? else { return Ok(None) };
    let Some(parent) = d.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() else { return Ok(None) };
    if !waits_on_owner(r, ctx, d, &parent)? {
        return Ok(None);
    }
    let (plan, report) = planned(r, ctx, &parent.id, &plan)?;
    let items = plan
        .items
        .iter()
        .map(|i| PlanCardItem {
            key: i.key.clone(),
            title: i.title.clone(),
            kind: i.kind.unwrap_or(parent.kind),
            repo: i.repo.clone().or(parent.repo.clone()),
            owner: i.accountable.clone().or(parent.accountable_id.clone()),
            after: i.blocked_by.clone(),
        })
        .collect();
    let (likely, latest) = (report.forecast.p50.round().max(1.0), report.forecast.p85.ceil().max(1.0));
    let days = if likely == 1.0 { "day" } else { "days" };
    let by = if latest > likely { format!(", {latest} at the latest") } else { String::new() };
    let relayed_by = (d.state != DecisionState::Open).then(|| {
        let from = d.answer_from.as_ref();
        from.and_then(|f| f.handle.clone()).unwrap_or_else(|| "An agent".into())
    });
    Ok(Some(PlanCard {
        parent: parent.id,
        items,
        forecast: format!("Likely {likely} working {days}{by}"),
        notes: report.findings.iter().filter(|f| !f.accepted).map(|f| f.text.clone()).collect(),
        relayed_by,
    }))
}

/// Asks the owner to approve `plan` for `parent_id`; an earlier open proposal on it is dropped as replaced. A plan
/// with blocking findings is refused: the planner fixes them (or the owner accepts one in `[plan] accepted`) first.
pub fn propose(tx: &mut dyn Tx, ctx: &Ctx, parent_id: &str, plan: &PlanFile) -> Result<Decision> {
    let (plan, report) = planned(&*tx, ctx, parent_id, plan)?;
    if report.blocking > 0 {
        return Err(Error::refused(format!(
            "the plan has {} blocking finding(s); fix them before the owner sees it (`work decompose {parent_id} --plan \
             <file> --check`):\n{}",
            report.blocking,
            report_text(&report)
        )));
    }
    let plan = &plan;
    let dry = work::decompose(tx, ctx, parent_id, Some(plan), None)?;
    let earlier: Vec<String> = open_on(tx, parent_id)?.into_iter().map(|d| d.id).collect();
    let n = dry.items.len();
    let d = decide::ask_with(
        tx,
        ctx,
        &DecisionAsk {
            kind: DecisionKind::Approval,
            what: format!("Plan for {parent_id}: {n} {}", if n == 1 { "item" } else { "items" }),
            ask: format!("{}\n\n{}", table(plan, &dry.items), report_text(&report)),
            unblocks: format!("creating the {n} children of {parent_id} (`loom work decompose --apply --approved-by`)"),
            options: vec![APPROVE.into(), CHANGE.into()],
            gate_for: None,
            work_id: Some(parent_id.to_string()),
        },
        json!({"plan": plan, "plan_sha256": sha256(plan)?, "forecast": report.forecast}),
    )?;
    for id in earlier {
        decide::drop_replaced(tx, ctx, &id, &d.id)?;
    }
    Ok(d)
}

fn open_on(r: &dyn Reader, work_id: &str) -> Result<Vec<Decision>> {
    let q = DecisionQuery {
        work_id: Some(work_id.to_string()),
        states: vec![DecisionState::Open],
        kinds: vec![DecisionKind::Approval],
        ..Default::default()
    };
    let mut out = Vec::new();
    for d in r.decisions(&q)? {
        if stored(r, &d.id)?.is_some() {
            out.push(d);
        }
    }
    Ok(out)
}

/// Every proposal still waiting on the owner (`waits_on_owner`) by the item it plans, the newest of several.
pub fn open(r: &dyn Reader, ctx: &Ctx) -> Result<BTreeMap<String, Proposal>> {
    let q = DecisionQuery {
        states: vec![DecisionState::Open, DecisionState::Answered, DecisionState::Done],
        kinds: vec![DecisionKind::Approval],
        ..Default::default()
    };
    let mut out = BTreeMap::new();
    for d in r.decisions(&q)? {
        let (Some(work_id), Some((plan, _))) = (d.work_id.clone(), stored(r, &d.id)?) else { continue };
        let parent = need_work(r, &work_id)?;
        if !waits_on_owner(r, ctx, &d, &parent)? {
            continue;
        }
        let items = work::plan_items(r, ctx, &parent, &plan)?;
        let p = Proposal { decision_id: d.id, asked_by: d.asked_by, opened_at: d.opened_at, items };
        if out.get(&work_id).is_none_or(|q: &Proposal| q.opened_at <= p.opened_at) {
            out.insert(work_id, p);
        }
    }
    Ok(out)
}

/// A plan proposal the owner still has to act on: open, or answered Approve by no act of the owner's (an agent
/// relaying their words) and not applied yet. Its board page offers Approve and create, as `decompose` would refuse.
pub fn waits_on_owner(r: &dyn Reader, ctx: &Ctx, d: &Decision, parent: &Work) -> Result<bool> {
    if d.kind != DecisionKind::Approval
        || d.work_id.as_deref() != Some(parent.id.as_str())
        || stored(r, &d.id)?.is_none()
    {
        return Ok(false);
    }
    Ok(match d.state {
        DecisionState::Open => true,
        DecisionState::Answered | DecisionState::Done => {
            d.answer.as_deref().is_some_and(approves)
                && matches!(work::plan_approval(r, ctx, d, parent)?, work::PlanApproval::Missing)
                && !work::plan_applied(r, &parent.id, &d.id)?
        }
        DecisionState::Dropped => false,
    })
}

/// CER-637: plan approvals an agent answered relaying the owner that still wait on the owner's own Approve and
/// create (`waits_on_owner`, not open): Needs you keeps them, so the relayed answer never hides the owner's button.
pub fn relayed(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Decision>> {
    let q = DecisionQuery {
        states: vec![DecisionState::Answered, DecisionState::Done],
        kinds: vec![DecisionKind::Approval],
        ..Default::default()
    };
    let mut out = Vec::new();
    for d in r.decisions(&q)? {
        // Cheap checks first (Needs you reads this on every load, CER-572): an Approve not given by the owner
        // themselves, on a stored plan.
        if !d.answer.as_deref().is_some_and(approves) || super::gate::answered_by_owner(&d) {
            continue;
        }
        let Some(work_id) = d.work_id.clone() else { continue };
        if stored(r, &d.id)?.is_none() {
            continue;
        }
        let Some(parent) = r.work(&work_id)? else { continue };
        if waits_on_owner(r, ctx, &d, &parent)? {
            out.push(d);
        }
    }
    Ok(out)
}

/// Whether `d` is one of `relayed`: answered for the owner and still waiting on the owner's Approve and create.
pub fn is_relayed(r: &dyn Reader, ctx: &Ctx, d: &Decision) -> Result<bool> {
    if d.state == DecisionState::Open || d.kind != DecisionKind::Approval {
        return Ok(false);
    }
    let Some(parent) = d.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() else { return Ok(false) };
    waits_on_owner(r, ctx, d, &parent)
}

/// The board's "Approve and create": answers the proposal Approve and creates its children, in one transaction. A
/// proposal an agent answered relaying the owner gets the owner's own answer in its place (CER-611).
pub fn approve(tx: &mut dyn Tx, ctx: &Ctx, parent_id: &str, decision_id: &str) -> Result<Decomposition> {
    approve_with(tx, ctx, parent_id, decision_id, &decide::How::default())
}

/// `approve`, saying where the owner approved it (CER-728: the owner's own prompt).
pub fn approve_with(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    parent_id: &str,
    decision_id: &str,
    how: &decide::How,
) -> Result<Decomposition> {
    let ctx = &ctx.as_owner("only the owner approves a plan; agents propose it with `work decompose --propose`")?;
    let d = super::need_decision(tx, decision_id)?;
    if d.work_id.as_deref() != Some(parent_id) || stored(tx, decision_id)?.is_none() {
        return Err(Error::refused(format!("{decision_id} is not a plan proposal on {parent_id}")));
    }
    let parent = need_work(tx, parent_id)?;
    if d.state != DecisionState::Open && waits_on_owner(tx, ctx, &d, &parent)? {
        let why = "the owner confirmed the relayed approval with Approve and create";
        decide::supersede(tx, ctx, decision_id, APPROVE, why, how)?;
    } else {
        decide::answer_with(tx, ctx, decision_id, APPROVE, how)??;
    }
    work::decompose(tx, ctx, parent_id, None, Some(decision_id))
}

/// CER-489: an approved plan as it stands now: its items matched to the children it created, phases with their
/// checkpoints and where each stands, the forecast re-run on what is left against the baseline the owner approved,
/// and the findings that hold today (a new overlap, a person now overloaded).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LivePlan {
    pub decision_id: String,
    /// The plan's outcome and the owner's words that started it.
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub ask: String,
    #[serde(default)]
    pub deadline: Option<String>,
    pub items: Vec<LiveItem>,
    pub phases: Vec<LivePhase>,
    pub baseline: Option<planning::Forecast>,
    pub report: Report,
    /// Working days the P50 moved since approval (positive is later).
    pub slip: Option<f64>,
    /// The same for each item the approved forecast had, by key.
    #[serde(default)]
    pub item_slips: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LiveItem {
    pub key: String,
    pub title: String,
    pub kind: String,
    pub phase: Option<String>,
    pub accountable: Option<String>,
    pub child: Option<String>,
    pub stage: Option<Stage>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LivePhase {
    pub key: String,
    pub title: String,
    pub exit: String,
    /// Its checkpoint items' keys and whether their proof is in (the child QA verified or shipped).
    pub checkpoints: Vec<(String, bool)>,
}

pub fn live(r: &dyn Reader, ctx: &Ctx, parent_id: &str) -> Result<Option<LivePlan>> {
    let q = DecisionQuery {
        work_id: Some(parent_id.to_string()),
        states: vec![DecisionState::Answered, DecisionState::Done],
        kinds: vec![DecisionKind::Approval],
        ..Default::default()
    };
    let mut approved = None;
    for d in r.decisions(&q)? {
        if d.answer.as_deref().is_some_and(approves)
            && let Some((plan, _)) = stored(r, &d.id)?
            && approved.as_ref().is_none_or(|(x, _): &(Decision, PlanFile)| x.opened_at <= d.opened_at)
        {
            approved = Some((d, plan));
        }
    }
    let Some((d, plan)) = approved else { return Ok(None) };
    let children =
        r.works(&crate::store::WorkQuery { parent_id: Some(parent_id.to_string()), ..Default::default() })?;
    let mut left = plan.clone();
    let mut items = Vec::new();
    let mut done_keys = Vec::new();
    for i in &mut left.items {
        let child = children.iter().find(|c| Some(c.id.as_str()) == i.existing.as_deref() || c.title == i.title);
        // A child matched by title is the item's existing child, so the children check counts it (review B3/S9).
        if let Some(c) = child {
            i.existing = Some(c.id.clone());
        }
        let done = child.is_some_and(|c| c.stage.is_terminal() || c.stage.is_shipped());
        items.push(LiveItem {
            key: i.key.clone(),
            title: i.title.clone(),
            kind: i.plan_kind.clone().unwrap_or_else(|| "task".into()),
            phase: i.phase.clone(),
            accountable: i.accountable.clone(),
            child: child.map(|c| c.id.clone()),
            stage: child.map(|c| c.stage),
        });
        // Review B4: a done item keeps its kind (a finished checkpoint is still the plan's checkpoint); it takes no
        // time and no part in the checks.
        if done {
            done_keys.push(i.key.clone());
        }
    }
    let mut facts = super::plan_facts::facts(r, ctx.cfg, parent_id, &left, ctx.now)?;
    facts.done = done_keys;
    let report = planning::report(&left, &facts);
    let asked = r.events(&EventQuery {
        decision_id: Some(d.id.clone()),
        kinds: vec![ty::DECISION_ASKED.to_string()],
        limit: Some(1),
        ..Default::default()
    })?;
    let baseline: Option<planning::Forecast> =
        asked.first().and_then(|e| e.data.get("forecast")).and_then(|f| serde_json::from_value(f.clone()).ok());
    let phases = plan
        .phases
        .iter()
        .map(|p| LivePhase {
            key: p.key.clone(),
            title: p.title.clone(),
            exit: p.exit.clone(),
            checkpoints: items
                .iter()
                .filter(|i| i.kind == "checkpoint" && i.phase.as_deref() == Some(p.key.as_str()))
                .map(|i| (i.key.clone(), i.stage.is_some_and(|s| s.is_shipped())))
                .collect(),
        })
        .collect();
    let elapsed = (ctx.now.secs_since(d.answered_at.unwrap_or(d.opened_at)) as f64 / 86_400.0) * 5.0 / 7.0;
    let moved = |now: f64, then: f64| ((now + elapsed - then) * 10.0).round() / 10.0;
    let slip = baseline.as_ref().map(|b| moved(report.forecast.p50, b.p50));
    let item_slips = baseline
        .iter()
        .flat_map(|b| &b.items)
        .filter_map(|then| {
            let now = report.forecast.items.iter().find(|i| i.key == then.key)?;
            Some((then.key.clone(), moved(now.p50, then.p50)))
        })
        .collect();
    Ok(Some(LivePlan {
        decision_id: d.id,
        outcome: plan.plan.outcome.clone(),
        ask: plan.plan.ask.clone(),
        deadline: plan.plan.deadline.clone(),
        items,
        phases,
        baseline,
        report,
        slip,
        item_slips,
    }))
}
