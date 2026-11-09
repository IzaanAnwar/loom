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
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

pub const APPROVE: &str = "Approve";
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

fn table(items: &[PlanItem]) -> String {
    let mut t = vec!["| Key | Title | Type | Repo | After |".to_string(), "|---|---|---|---|---|".to_string()];
    for i in items {
        let cell = |s: &str| s.replace('|', "\\|");
        t.push(format!(
            "| {} | {} | {} | {} | {} |",
            cell(&i.key),
            cell(&i.title),
            i.kind,
            i.repo.as_deref().unwrap_or("-"),
            if i.blocked_by.is_empty() { "-".to_string() } else { i.blocked_by.join(", ") }
        ));
    }
    t.join("\n")
}

/// Asks the owner to approve `plan` for `parent_id`; an earlier open proposal on it is dropped as replaced.
pub fn propose(tx: &mut dyn Tx, ctx: &Ctx, parent_id: &str, plan: &PlanFile) -> Result<Decision> {
    let dry = work::decompose(tx, ctx, parent_id, Some(plan), None)?;
    let earlier: Vec<String> = open_on(tx, parent_id)?.into_iter().map(|d| d.id).collect();
    let n = dry.items.len();
    let d = decide::ask_with(
        tx,
        ctx,
        &DecisionAsk {
            kind: DecisionKind::Approval,
            what: format!("Plan for {parent_id}: {n} {}", if n == 1 { "item" } else { "items" }),
            ask: table(&dry.items),
            unblocks: format!("creating the {n} children of {parent_id} (`loom work decompose --apply --approved-by`)"),
            options: vec![APPROVE.into(), CHANGE.into()],
            gate_for: None,
            work_id: Some(parent_id.to_string()),
        },
        json!({"plan": plan, "plan_sha256": sha256(plan)?}),
    )?;
    for id in earlier {
        decide::drop(tx, ctx, &id, Some(&format!("replaced by {}", d.id)))?;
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

/// Every open proposal by the item it plans, the newest when there are several.
pub fn open(r: &dyn Reader, ctx: &Ctx) -> Result<BTreeMap<String, Proposal>> {
    let q =
        DecisionQuery { states: vec![DecisionState::Open], kinds: vec![DecisionKind::Approval], ..Default::default() };
    let mut out = BTreeMap::new();
    for d in r.decisions(&q)? {
        let (Some(work_id), Some((plan, _))) = (d.work_id.clone(), stored(r, &d.id)?) else { continue };
        let parent = need_work(r, &work_id)?;
        let items = work::plan_items(r, ctx, &parent, &plan)?;
        let p = Proposal { decision_id: d.id, asked_by: d.asked_by, opened_at: d.opened_at, items };
        if out.get(&work_id).is_none_or(|q: &Proposal| q.opened_at <= p.opened_at) {
            out.insert(work_id, p);
        }
    }
    Ok(out)
}

/// The board's "Approve and create": answers the proposal Approve and creates its children, in one transaction.
pub fn approve(tx: &mut dyn Tx, ctx: &Ctx, parent_id: &str, decision_id: &str) -> Result<Decomposition> {
    let ctx = &ctx.as_owner("only the owner approves a plan; agents propose it with `work decompose --propose`")?;
    let d = super::need_decision(tx, decision_id)?;
    if d.work_id.as_deref() != Some(parent_id) || stored(tx, decision_id)?.is_none() {
        return Err(Error::refused(format!("{decision_id} is not a plan proposal on {parent_id}")));
    }
    decide::answer(tx, ctx, decision_id, APPROVE)?;
    work::decompose(tx, ctx, parent_id, None, Some(decision_id))
}
