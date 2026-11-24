use std::collections::{BTreeMap, BTreeSet};

use crate::domain::model::*;
use crate::error::Result;
use crate::store::{Reader, RunQuery, Tx, WorkQuery};

use super::{Ctx, capacity, claim, live_states};

/// `next`, then a work claim for the caller's session on the first item that can start now and that no other
/// live session owns: one transaction, so two sessions never take the same item.
pub fn claim_next(tx: &mut dyn Tx, ctx: &Ctx, n: usize) -> Result<NextClaimed> {
    let session = ctx
        .session_id
        .clone()
        .ok_or_else(|| crate::error::Error::usage("next --claim runs inside a Claude Code session"))?;
    let next = next(&*tx, ctx, n.max(1))?;
    let mut claimed = None;
    for it in next.items.iter().take(next.free_slots as usize) {
        let owner = claim::owner(&*tx, ctx.now, ClaimKind::Work, &it.work_id)?;
        if owner.is_some_and(|o| o.claim.session_id != session) {
            continue;
        }
        claimed = claim::claim(tx, ctx, ClaimKind::Work, &it.work_id, ClaimHow::Explicit, Some(&session))?;
        break;
    }
    Ok(NextClaimed { next, claimed })
}

/// Items with a child still open: a parent closes on its own evidence once its children are finished, so it isn't
/// started before then.
pub(super) fn open_parents(r: &dyn Reader) -> Result<BTreeSet<String>> {
    let open = vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview];
    Ok(r.works(&WorkQuery { states: open, ..Default::default() })?.into_iter().filter_map(|w| w.parent_id).collect())
}

/// Queued work first (queue order), then runnable work by priority, resume before ready, the owner's rank and
/// age. The first `free_slots` items can start now; `held_by` names the limit when none can.
pub fn next(r: &dyn Reader, ctx: &Ctx, n: usize) -> Result<Next> {
    let busy: BTreeSet<String> = r
        .runs(&RunQuery { states: live_states(), ..Default::default() })?
        .into_iter()
        .filter_map(|r| r.work_id)
        .collect();
    let queued =
        r.runs(&RunQuery { states: vec![ExecState::Queued], kind: Some(RunKind::Builder), ..Default::default() })?;
    let mut items = Vec::new();
    let mut seen = BTreeSet::new();
    for q in &queued {
        let Some(w) = q.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() else { continue };
        if seen.insert(w.id.clone()) {
            items.push(item(&w, "queued", Some(q.id.clone())));
        }
    }
    let window_start = ctx.now.minus(ctx.cfg.retry_window()?);
    let review_full = capacity::refusal(r, ctx, None, &[])?
        .is_some_and(|e| e.details.get("limit").and_then(|l| l.as_str()) == Some("review.owner"));
    let parents = open_parents(r)?;
    let mut rank = BTreeMap::new();
    let mut rest = Vec::new();
    let works = r.works(&WorkQuery {
        states: vec![WorkState::Todo, WorkState::InProgress],
        horizons: vec![Horizon::Now],
        ..Default::default()
    })?;
    for w in works {
        if w.blocked || busy.contains(&w.id) || seen.contains(&w.id) || parents.contains(&w.id) {
            continue;
        }
        let runs = r.runs(&RunQuery { work_id: Some(w.id.clone()), ..Default::default() })?;
        let failures = runs
            .iter()
            .filter(|r| matches!(r.exec_state, ExecState::Failed | ExecState::Lost) && r.started_at >= window_start)
            .count() as u32;
        if failures >= ctx.cfg.capacity.retry.max_failures {
            continue;
        }
        let resumable = runs.iter().rev().find(|r| {
            r.resumed_by.is_none()
                && r.kind == RunKind::Builder
                && matches!(
                    r.exec_state,
                    ExecState::Lost | ExecState::Interrupted | ExecState::Failed | ExecState::Killed
                )
        });
        let entry = match (w.state, resumable) {
            (WorkState::InProgress, Some(run)) if !review_full => item(&w, "resume", Some(run.id.clone())),
            (WorkState::Todo, _) if !review_full => item(&w, "ready", None),
            _ => continue,
        };
        rank.insert(w.id.clone(), w.plan_rank.unwrap_or(f64::INFINITY));
        rest.push(entry);
    }
    rest.sort_by(|a, b| {
        (a.priority, a.reason != "resume")
            .cmp(&(b.priority, b.reason != "resume"))
            .then(rank[&a.work_id].total_cmp(&rank[&b.work_id]))
            .then((a.created_at, &a.work_id).cmp(&(b.created_at, &b.work_id)))
    });
    let usage_hold = usage_forecast(r, ctx.now)?;
    if usage_hold.is_some() {
        rest.retain(|it| !matches!(it.priority, Priority::Low | Priority::None));
    }
    items.extend(rest);
    items.truncate(n);
    let live =
        r.runs(&RunQuery { kind: Some(RunKind::Builder), states: live_states(), ..Default::default() })?.len() as u32;
    let mut free = super::capacity::builders_limit(r, ctx.cfg)?.saturating_sub(live);
    let held = capacity::refusal(r, ctx, None, &[])?;
    let held_by = match &held {
        Some(e) if e.details.get("limit").and_then(|l| l.as_str()) != Some("review.owner") => {
            free = 0;
            Some(e.message.clone())
        }
        Some(e) => Some(e.message.clone()),
        None => None,
    };
    Ok(Next { items, free_slots: free, held_by, usage_hold })
}

/// How far back the burn rate of the weekly window is measured.
const BURN_WINDOW: std::time::Duration = std::time::Duration::from_secs(12 * 3600);

/// CER-488: why low-priority builder work waits, when the weekly usage window, burning at its rate over the last 12
/// hours, would pass 100% before it resets. Needs two samples of the same reset an hour or more apart.
pub fn usage_forecast(r: &dyn Reader, now: crate::clock::Ts) -> Result<Option<String>> {
    let samples = r.usage_since("seven_day", now.minus(BURN_WINDOW))?;
    let (Some(last), Some(reset)) = (samples.last(), samples.last().and_then(|s| s.resets_at)) else { return Ok(None) };
    let Some(first) = samples.iter().find(|s| s.resets_at == Some(reset)) else { return Ok(None) };
    let hours = last.ts.secs_since(first.ts) as f64 / 3600.0;
    let left = reset.secs_since(now) as f64 / 3600.0;
    if hours < 1.0 || left <= 0.0 {
        return Ok(None);
    }
    let rate = (last.pct - first.pct) / hours;
    let at_reset = last.pct + rate * left;
    if rate <= 0.0 || at_reset < 100.0 {
        return Ok(None);
    }
    let out_in = ((100.0 - last.pct) / rate).max(0.0);
    Ok(Some(format!(
        "weekly usage is {:.0}% and rising {:.1} points an hour: it runs out in about {:.0}h, {:.0}h before it resets, \
         so low-priority builder work waits",
        last.pct,
        rate,
        out_in,
        left - out_in
    )))
}

fn item(w: &Work, reason: &str, run_id: Option<String>) -> NextItem {
    NextItem {
        work_id: w.id.clone(),
        title: w.title.clone(),
        state: w.state,
        priority: w.priority,
        risk: w.risk,
        created_at: w.created_at,
        reason: reason.to_string(),
        run_id,
    }
}
