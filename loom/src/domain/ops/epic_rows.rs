//! One progress view per epic (CER-503), the same row on the Roadmap, the epic's page, Home, `loom today`, the
//! management report and the Jira card: its short title, how much of it is live (`standing::Parts`, as a percent
//! and as "8 of 21 parts live"), when the approved plan says it is likely done, and one status word: on track, at
//! risk with its reason, not started, done this week. It replaced the hill chart, which the owner couldn't read.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::Ctx;
use super::standing::Parts;
use super::truth::Truth;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::error::Result;
use crate::kpi::insights::week_of;
use crate::store::{Reader, WorkQuery};

const TITLE_CHARS: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    AtRisk,
    OnTrack,
    DoneThisWeek,
    Done,
    NotStarted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EpicRow {
    pub work: WorkRef,
    pub horizon: Horizon,
    /// The title cut to fit one line.
    pub title: String,
    pub parts: Parts,
    pub status: Status,
    /// Why it is at risk, in plain words; empty otherwise.
    pub reasons: Vec<String>,
    /// "likely Thu 3 Dec (latest Mon 7 Dec)", "no date yet: no plan", "live".
    pub when: String,
    /// Working days to the likely date, for the order; None without a forecast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likely_in: Option<f64>,
}

impl EpicRow {
    /// "on track", "at risk: blocked: …", "not started", "done this week".
    pub fn status_words(&self) -> String {
        match self.status {
            Status::AtRisk => format!("at risk: {}", self.reasons.join("; ")),
            Status::OnTrack => "on track".into(),
            Status::DoneThisWeek => "done this week".into(),
            Status::Done => "done".into(),
            Status::NotStarted => "not started".into(),
        }
    }

    /// The row as one line: "Customer app redesign · 38% · 8 of 21 parts live · likely Thu 3 Dec · on track".
    pub fn line(&self) -> String {
        format!("{} · {} · {} · {}", self.title, self.parts.words(), self.when, self.status_words())
    }
}

/// Every open epic (an item with children, not cancelled, not finished before this week), in the order a manager
/// reads them: at risk first, then by likely date, then the rest, not started last.
pub fn rows(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<EpicRow>> {
    let all = r.works(&WorkQuery::default())?;
    let parents: BTreeSet<&str> =
        all.iter().filter(|w| w.stage != Stage::Cancelled).filter_map(|w| w.parent_id.as_deref()).collect();
    let truth = Truth::read(r)?;
    let week = week_of(ctx.now);
    let mut out = Vec::new();
    for w in all.iter().filter(|w| parents.contains(w.id.as_str()) && w.stage != Stage::Cancelled) {
        let finished_before = w.stage == Stage::InProd && w.stage_since.is_none_or(|t| t < week);
        if finished_before {
            continue;
        }
        if let Some(row) = row_of(r, ctx, &truth, w)? {
            out.push(row);
        }
    }
    out.sort_by(order);
    Ok(out)
}

/// One epic's row, or None for an item without children.
pub fn row(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Option<EpicRow>> {
    let Some(w) = r.work(id)? else { return Ok(None) };
    row_of(r, ctx, &Truth::read(r)?, &w)
}

fn rank(s: Status) -> u8 {
    match s {
        Status::AtRisk => 0,
        Status::OnTrack => 1,
        Status::DoneThisWeek => 2,
        Status::Done => 3,
        Status::NotStarted => 4,
    }
}

fn order(a: &EpicRow, b: &EpicRow) -> Ordering {
    let when = |r: &EpicRow| r.likely_in.unwrap_or(f64::INFINITY);
    rank(a.status)
        .cmp(&rank(b.status))
        .then(when(a).total_cmp(&when(b)))
        .then(b.parts.live.cmp(&a.parts.live))
        .then(a.work.id.cmp(&b.work.id))
}

fn row_of(r: &dyn Reader, ctx: &Ctx, truth: &Truth, w: &Work) -> Result<Option<EpicRow>> {
    let Some(parts) = super::standing::parts(r, ctx.cfg, ctx.now, w)? else { return Ok(None) };
    let plan = super::proposal::live(r, ctx, &w.id)?;
    let eta = plan.as_ref().and_then(|p| super::report::eta(p, None, ctx.now));
    let all_live = parts.total > 0 && parts.live == parts.total;
    let reasons = if all_live { Vec::new() } else { risks(r, ctx, truth, w, eta.as_ref().and_then(|e| e.slip))? };
    let started = parts.live + parts.tested + parts.started > 0;
    let status = if all_live {
        if w.stage_since.is_some_and(|t| t >= week_of(ctx.now)) { Status::DoneThisWeek } else { Status::Done }
    } else if !reasons.is_empty() {
        Status::AtRisk
    } else if !started {
        Status::NotStarted
    } else {
        Status::OnTrack
    };
    let when = match &eta {
        _ if all_live => "live".to_string(),
        Some(e) if e.latest != e.likely => format!("likely {} (latest {})", e.likely, e.latest),
        Some(e) => format!("likely {}", e.likely),
        None => "no date yet: no plan".to_string(),
    };
    Ok(Some(EpicRow {
        work: WorkRef::from(w),
        horizon: w.horizon,
        title: clip(&for_export(&w.title), TITLE_CHARS),
        parts,
        status,
        reasons,
        when,
        likely_in: eta.as_ref().and(plan.as_ref()).map(|p| p.report.forecast.p50),
    }))
}

/// Why an item is at risk, in words a manager reads: the date moving against the approved plan, what blocks it or
/// one of its parts from outside (and who holds that), and no movement on it or its open parts for days. The Jira
/// card and the rows share it.
pub fn risks(r: &dyn Reader, ctx: &Ctx, truth: &Truth, w: &Work, slip: Option<f64>) -> Result<Vec<String>> {
    let mut out = Vec::new();
    if let Some(s) = slip.filter(|s| super::report::slipping(*s)) {
        out.push(format!("the date moved {s:.0} working days since the plan was approved"));
    }
    if let Some(why) = blocked_why(r, ctx, w)? {
        out.push(format!("blocked: {why}"));
    }
    let kids = r.works(&WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })?;
    let ours: Vec<&str> = kids.iter().map(|k| k.id.as_str()).collect();
    for k in &kids {
        let inside = k.blocked_reasons.iter().all(|b| {
            matches!(b, BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } if ours.contains(&work_id.as_str()))
        });
        if !inside && let Some(why) = blocked_why(r, ctx, k)? {
            out.push(format!("\"{}\" is blocked: {why}", clip(&for_export(&k.title), 60)));
        }
    }
    let quiet = std::iter::once(w)
        .chain(kids.iter().filter(|k| !k.stage.is_shipped() && k.stage != Stage::Cancelled))
        .filter_map(|x| truth.stale.get(&x.id))
        .max();
    if let Some(hours) = quiet {
        out.push(format!("no movement for {} days", hours / 24));
    }
    Ok(out)
}

/// What blocks an item that hasn't shipped, in words: what it waits on and who holds that.
fn blocked_why(r: &dyn Reader, ctx: &Ctx, w: &Work) -> Result<Option<String>> {
    if !w.blocked || w.stage.is_shipped() {
        return Ok(None);
    }
    Ok(Some(match w.blocked_reasons.first() {
        Some(BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. }) => {
            let title = r.work(work_id)?.map_or_else(|| work_id.clone(), |o| for_export(&o.title));
            let who = super::load::holder(r, ctx, work_id)?;
            format!("waits on \"{}\"{}", clip(&title, 60), who.map(|n| format!(" ({n})")).unwrap_or_default())
        }
        Some(BlockReason::Gate { .. }) => "waits on the owner's sign-off".into(),
        Some(BlockReason::Note { text }) => for_export(text),
        None => "something outside the plan".into(),
    }))
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        return s;
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}
