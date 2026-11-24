//! One progress view per epic (CER-503), the same row on the Roadmap, the epic's page, Home, `loom today`, the
//! management report and the Jira card: its short title, how much of it is live (`standing::Parts`, as a percent
//! and as "8 of 21 parts live"), when the approved plan says it is ready to ship, and one status: on track, waits on
//! someone, at risk with its reasons, not started, done this week. It replaced the hill chart, which the owner
//! couldn't read. The report's Red, Amber and Green come from the same row, so the two never disagree.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::Ctx;
use super::proposal::LivePlan;
use super::standing::Parts;
use super::truth::Truth;
use crate::clock::Ts;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::error::Result;
use crate::kpi::insights::week_of;
use crate::store::{DecisionQuery, Reader, WorkQuery};

const TITLE_CHARS: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    AtRisk,
    /// A decision only the owner can make holds it; not a risk, but never "on track".
    Waiting,
    OnTrack,
    DoneThisWeek,
    Done,
    NotStarted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EpicRow {
    pub work: WorkRef,
    pub horizon: Horizon,
    /// The title up to its first clause, cut to fit one line.
    pub title: String,
    pub parts: Parts,
    pub status: Status,
    /// Why it is at risk, in plain words; empty otherwise.
    pub reasons: Vec<String>,
    /// The likely date misses the plan's deadline: the report's Red.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub late: bool,
    /// Who an open decision on it or a part waits on, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_on: Option<String>,
    /// "ready to ship likely Thu 3 Dec (latest Mon 7 Dec)", "no date yet: no plan", "live".
    pub when: String,
    /// Working days to the likely date, for the order; None without a forecast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likely_in: Option<f64>,
}

impl EpicRow {
    /// "on track", "waits on Ana", "at risk: …", "not started", "done this week".
    pub fn status_words(&self) -> String {
        match self.status {
            Status::AtRisk => format!("at risk: {}", self.reasons.join("; ")),
            Status::Waiting => format!("waits on {}", self.waiting_on.as_deref().unwrap_or("the owner")),
            Status::OnTrack => "on track".into(),
            Status::DoneThisWeek => "done this week".into(),
            Status::Done => "done".into(),
            Status::NotStarted => "not started".into(),
        }
    }

    /// The row as one line: "Customer app redesign · 38% · 8 of 21 parts live · ready to ship likely Thu 3 Dec · on
    /// track".
    pub fn line(&self) -> String {
        format!("{} · {} · {} · {}", self.title, self.parts.words(), self.when, self.status_words())
    }

    /// The management report's colour, by the row's one rule: Red when the likely date misses the deadline, Amber
    /// for any other risk, Green otherwise.
    pub fn rag(&self) -> &'static str {
        match self.status {
            _ if self.late => "Red",
            Status::AtRisk => "Amber",
            _ => "Green",
        }
    }
}

/// A title as a short name: up to its first clause ("; " or " — "), then cut to `max` characters.
pub fn short_title(title: &str, max: usize) -> String {
    let flat = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = flat.find("; ").or_else(|| flat.find(" — ")).map(|i| format!("{}…", &flat[..i])).unwrap_or(flat);
    clip(&first, max)
}

/// Every open epic (an item with children, not cancelled, not finished before this week), in the order a manager
/// reads them: at risk first, then waiting, then by ready date, not started last. Finished means every part is
/// live, never the rolled-up stage: an epic whose own work shipped with follow-ups planned is still open.
pub fn rows(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<EpicRow>> {
    let all = r.works(&WorkQuery::default())?;
    let parents: BTreeSet<&str> =
        all.iter().filter(|w| w.stage != Stage::Cancelled).filter_map(|w| w.parent_id.as_deref()).collect();
    let truth = Truth::read(r)?;
    let mut out = Vec::new();
    for w in all.iter().filter(|w| parents.contains(w.id.as_str()) && w.stage != Stage::Cancelled) {
        if let Some(row) = row_of(r, ctx, &truth, w)?
            && row.status != Status::Done
        {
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

/// Every part live: the epic is finished, whatever its rolled-up stage says.
pub fn finished(parts: &Parts) -> bool {
    parts.total > 0 && parts.live == parts.total
}

fn rank(s: Status) -> u8 {
    match s {
        Status::AtRisk => 0,
        Status::Waiting => 1,
        Status::OnTrack => 2,
        Status::DoneThisWeek => 3,
        Status::Done => 4,
        Status::NotStarted => 5,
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
    let all_live = finished(&parts);
    // A finished epic needs no plan read: most epics on a long-lived board are finished.
    let plan = if all_live { None } else { super::proposal::live(r, ctx, &w.id)? };
    let eta = plan.as_ref().and_then(|p| super::report::eta(p, None, ctx.now));
    let (reasons, late) = if all_live {
        (Vec::new(), false)
    } else {
        risks(r, ctx, truth, w, plan.as_ref(), eta.as_ref().and_then(|e| e.slip))?
    };
    let started = parts.live + parts.tested + parts.started > 0 || !matches!(w.stage, Stage::Planned | Stage::Cancelled);
    let waiting_on = if all_live { None } else { waits_on(r, ctx, w)? };
    let status = if all_live {
        let since = last_part_live(r, w)?.or(w.stage_since);
        if since.is_some_and(|t| t >= week_of(ctx.now)) { Status::DoneThisWeek } else { Status::Done }
    } else if !reasons.is_empty() {
        Status::AtRisk
    } else if waiting_on.is_some() {
        Status::Waiting
    } else if !started {
        Status::NotStarted
    } else {
        Status::OnTrack
    };
    let when = match &eta {
        _ if all_live => "live".to_string(),
        Some(e) => ready_words(e),
        None => "no date yet: no plan".to_string(),
    };
    Ok(Some(EpicRow {
        work: WorkRef::from(w),
        horizon: w.horizon,
        title: short_title(&for_export(&w.title), TITLE_CHARS),
        parts,
        status,
        reasons,
        late,
        waiting_on,
        when,
        likely_in: eta.as_ref().and(plan.as_ref()).map(|p| p.report.forecast.p50),
    }))
}

/// The forecast runs to QA verified, not to prod, so it is a ready-to-ship date (CER-503, S2).
pub fn ready_words(e: &super::report::Eta) -> String {
    if e.latest != e.likely {
        format!("ready to ship likely {} (latest {})", e.likely, e.latest)
    } else {
        format!("ready to ship likely {}", e.likely)
    }
}

/// When its last part reached prod: the newest stage change to in prod among its children and itself.
fn last_part_live(r: &dyn Reader, w: &Work) -> Result<Option<Ts>> {
    let kids = r.works(&WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })?;
    Ok(kids.iter().chain(std::iter::once(w)).filter(|k| k.stage == Stage::InProd).filter_map(|k| k.stage_since).max())
}

/// The owner's name when a decision only the owner makes is open on the item or one of its parts.
fn waits_on(r: &dyn Reader, ctx: &Ctx, w: &Work) -> Result<Option<String>> {
    let kids = r.works(&WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })?;
    for id in std::iter::once(&w.id).chain(kids.iter().filter(|k| !k.stage.is_terminal()).map(|k| &k.id)) {
        let q = DecisionQuery { work_id: Some(id.clone()), states: vec![DecisionState::Open], ..Default::default() };
        if r.decisions(&q)?.iter().any(|d| !d.waits_on_review()) {
            let me = &ctx.cfg.me;
            return Ok(Some(me.name.clone().unwrap_or_else(|| me.id.clone())));
        }
    }
    Ok(None)
}

/// Working days from now to a plan's deadline, rounded; None without one.
pub fn days_left(plan: &LivePlan, now: Ts) -> Option<f64> {
    plan.deadline.as_deref().and_then(|d| {
        let end: Ts = format!("{d}T00:00:00Z").parse().ok()?;
        Some((end.secs_since(now) as f64 / 86_400.0 * 5.0 / 7.0).max(0.0).round())
    })
}

/// Why an item is at risk, in words a manager reads, and whether its likely date misses the deadline: the likely or
/// latest date past the approved plan's deadline, the date moving against the plan, what blocks it or one of its
/// parts from outside (and who holds that), and no movement on it or its open parts for days. The rows, the
/// report's colour and the Jira card share it.
pub fn risks(
    r: &dyn Reader,
    ctx: &Ctx,
    truth: &Truth,
    w: &Work,
    plan: Option<&LivePlan>,
    slip: Option<f64>,
) -> Result<(Vec<String>, bool)> {
    let mut out = Vec::new();
    let mut late = false;
    if let Some(p) = plan
        && let (Some(left), Some(end)) = (days_left(p, ctx.now), p.deadline.as_deref())
    {
        let f = &p.report.forecast;
        if f.p50 > left {
            late = true;
            out.push(format!(
                "likely ready {}, after the deadline {end}",
                super::report::working_date(ctx.now, f.p50)
            ));
        } else if f.p85 > left {
            out.push(format!("may miss the deadline {end} (at the latest {})", super::report::working_date(ctx.now, f.p85)));
        }
    }
    if let Some(s) = slip.filter(|s| super::report::slipping(*s)) {
        out.push(format!("the date moved {s:.0} working days since the plan was approved"));
    }
    if let Some(why) = blocked_why(r, ctx, w)? {
        out.push(why);
    }
    let kids = r.works(&WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })?;
    let ours: Vec<&str> = kids.iter().map(|k| k.id.as_str()).collect();
    for k in &kids {
        let inside = k.blocked_reasons.iter().all(|b| {
            matches!(b, BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } if ours.contains(&work_id.as_str()))
        });
        if !inside && let Some(why) = blocked_why(r, ctx, k)? {
            out.push(format!("\"{}\" {why}", short_title(&for_export(&k.title), 60)));
        }
    }
    let quiet = std::iter::once(w)
        .chain(kids.iter().filter(|k| !k.stage.is_shipped() && k.stage != Stage::Cancelled))
        .filter_map(|x| truth.stale.get(&x.id))
        .max();
    if let Some(hours) = quiet {
        out.push(format!("no movement for {} days", hours / 24));
    }
    Ok((out, late))
}

/// What blocks an item that hasn't shipped, in words: "waits on "<title>" (<who>)", "blocked by <note>".
fn blocked_why(r: &dyn Reader, ctx: &Ctx, w: &Work) -> Result<Option<String>> {
    if !w.blocked || w.stage.is_shipped() {
        return Ok(None);
    }
    Ok(Some(match w.blocked_reasons.first() {
        Some(BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. }) => {
            let title = r.work(work_id)?.map_or_else(|| work_id.clone(), |o| for_export(&o.title));
            let who = super::load::holder(r, ctx, work_id)?;
            format!("waits on \"{}\"{}", short_title(&title, 60), who.map(|n| format!(" ({n})")).unwrap_or_default())
        }
        Some(BlockReason::Gate { .. }) => "waits on the owner's sign-off".into(),
        Some(BlockReason::Note { text }) => format!("blocked by {}", for_export(text)),
        None => "blocked by something outside the plan".into(),
    }))
}

fn clip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_string();
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_title_ends_at_its_first_clause() {
        let t = "Customer app shows what needs you first, the same everywhere; the council scores it 8/10+";
        assert_eq!(short_title(t, 80), "Customer app shows what needs you first, the same everywhere…");
        assert_eq!(short_title("Hosted email — v1 mailboxes", 80), "Hosted email…");
        assert_eq!(short_title("MFA for password users", 10), "MFA for p…");
    }
}
