use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, Reader, RunQuery};

use super::{Ctx, capacity};

pub fn status(r: &dyn Reader, ctx: &Ctx) -> Result<Status> {
    let cap = capacity::compute(r, ctx)?;
    let load = |name: &str| cap.limits.iter().find(|l| l.name == name);
    let open = r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
    let since = ctx.now.minus(ctx.cfg.retry_window()?);
    let unresumed = |state| -> Result<u32> {
        Ok(r.runs(&RunQuery { states: vec![state], started_after: Some(since), ..Default::default() })?
            .iter()
            .filter(|r| r.resumed_by.is_none())
            .count() as u32)
    };
    let weekly = load("model.weekly").filter(|l| l.status != LimitStatus::Unknown);
    let s = Status {
        at: ctx.now,
        builders_live: load("builders").map_or(0, |l| l.load),
        builders_limit: super::capacity::Pool::Shared.limit(r, ctx)?,
        queued: cap.queued.len() as u32,
        decisions_open: open.len() as u32,
        gates_open: open.iter().filter(|d| d.gate_for.is_some()).count() as u32,
        gates_waiting: 0,
        runs_lost: unresumed(ExecState::Lost)?,
        runs_interrupted: unresumed(ExecState::Interrupted)?,
        review_owner: load("review.owner").map_or(0, |l| l.load),
        model_weekly_pct: weekly.and(super::usage::latest_for(r, ctx, "seven_day")?.map(|s| s.pct)),
        full_access: super::grant::active(r, ctx.now)?,
        sync_stalled: crate::domain::ops::status::sync_stalled(r, ctx.cfg, ctx.now)?,
        throttle: super::throttle::active(r, ctx.now)?,
        line: String::new(),
    };
    Ok(Status { line: line(&s), ..s })
}

fn line(s: &Status) -> String {
    let mut parts = vec![match s.builders_limit {
        Some(limit) => format!("builders {}/{limit}", s.builders_live),
        None => format!("builders {}", s.builders_live),
    }];
    for (n, label) in [
        (s.queued, "queued"),
        (s.decisions_open, "needs you"),
        (s.gates_open, "gates"),
        (s.runs_lost, "lost"),
        (s.runs_interrupted, "interrupted"),
    ] {
        if n > 0 {
            parts.push(format!("{label} {n}"));
        }
    }
    if let Some(p) = s.model_weekly_pct {
        parts.push(format!("7d {}%", p.floor()));
    }
    if s.full_access.is_some() {
        parts.push("agents: full access".into());
    }
    if s.throttle.is_some() {
        parts.push("full throttle".into());
    }
    if s.sync_stalled.is_some() {
        parts.push("GitHub sync stalled".into());
    }
    parts.join(" · ")
}

/// Every synced source's stall warning (GitHub, then Jira), one per line, or none while all are fresh.
pub fn sync_stalled(r: &dyn Reader, cfg: &crate::config::Config, now: crate::clock::Ts) -> Result<Option<String>> {
    let all: Vec<String> = [crate::gh::pipeline::stale_warning(r, cfg, now)?, crate::jira::stale_warning(r, cfg, now)?]
        .into_iter()
        .flatten()
        .collect();
    Ok((!all.is_empty()).then(|| all.join("\n")))
}
