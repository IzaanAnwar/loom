//! Home's "Today": the five questions a manager asks, each answered in one sentence from the record. What needs
//! me, what shipped this week, what is blocked and why, where work waits, and faster or slower than last week.
//! Counts come from `kpi::metrics`, so they match the Overview, Progress and Insights.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::Result;
use crate::kpi::insights::week_of;
use crate::kpi::metrics::{self, Counts};
use crate::store::{Reader, WorkQuery};

const WEEK: Duration = Duration::from_secs(7 * 86_400);
const NAMED: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Question {
    NeedsMe,
    Shipped,
    Blocked,
    Waits,
    Trend,
    Plans,
    Load,
    Output,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub question: Question,
    pub text: String,
    /// The board page with the detail.
    pub href: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Today {
    pub at: Ts,
    pub answers: Vec<Answer>,
    pub this_week: Counts,
    /// Last week up to the same point in it, so the two compare like for like.
    pub last_week: Counts,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// An item as a reader names it: its short title, then its id ("\"Alert settings page\" (CER-12)").
fn named(r: &dyn Reader, id: &str) -> Result<String> {
    Ok(match r.work(id)? {
        Some(w) => format!("\"{}\" ({id})", super::epic_rows::short_title(&crate::domain::mask::for_export(&w.title), 40)),
        None => id.to_string(),
    })
}

fn names(r: &dyn Reader, ids: &[String]) -> Result<String> {
    let shown: Vec<String> = ids.iter().take(NAMED).map(|id| named(r, id)).collect::<Result<_>>()?;
    let mut s = shown.join(", ");
    if ids.len() > NAMED {
        s.push_str(&format!(" and {} more", ids.len() - NAMED));
    }
    Ok(s)
}

fn hours(h: f64) -> String {
    if h >= 48.0 { format!("{:.0}d", h / 24.0) } else { format!("{h:.0}h") }
}

pub fn today(r: &dyn Reader, ctx: &Ctx) -> Result<Today> {
    let mut answers = Vec::new();
    let needs = super::home::needs_me(r, ctx)?;
    let mut owed = Vec::new();
    if !needs.decisions.is_empty() {
        owed.push(plural(needs.decisions.len(), "decision", "decisions"));
    }
    if !needs.reviews.is_empty() {
        owed.push(plural(needs.reviews.len(), "review", "reviews"));
    }
    if !needs.messages.is_empty() {
        owed.push(plural(needs.messages.len(), "message", "messages"));
    }
    let text = match needs.decisions.first() {
        _ if owed.is_empty() => "Nothing needs you.".to_string(),
        Some(d) => format!(
            "{} wait on you; the oldest is {} ({}).",
            owed.join(", "),
            d.decision.id,
            clip(&d.decision.what, 60)
        ),
        None => format!("{} wait on you.", owed.join(", ")),
    };
    answers.push(Answer { question: Question::NeedsMe, text, href: "/needs".into() });

    let changes = metrics::read_changes(r)?;
    let week = week_of(ctx.now);
    let until = ctx.now.plus(Duration::from_secs(1));
    let this_week = metrics::counts(r, &changes, week, until)?;
    let last_week = metrics::counts(r, &changes, week.minus(WEEK), until.minus(WEEK))?;
    let mut shipped: Vec<(Ts, String)> =
        metrics::shipped(&changes).into_iter().filter(|(_, t)| *t >= week && *t < until).map(|(w, t)| (t, w)).collect();
    shipped.sort();
    let ids: Vec<String> = shipped.into_iter().rev().map(|(_, w)| w).collect();
    let text = if ids.is_empty() {
        format!("Nothing reached prod this week yet; {} merged.", plural(this_week.merged as usize, "PR", "PRs"))
    } else {
        format!(
            "{} reached prod this week ({}); {} merged, {}.",
            plural(ids.len(), "item", "items"),
            names(r, &ids)?,
            plural(this_week.merged as usize, "PR", "PRs"),
            plural(this_week.released as usize, "release", "releases")
        )
    };
    answers.push(Answer { question: Question::Shipped, text, href: "/progress".into() });

    let open = r.works(&WorkQuery {
        states: vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview],
        horizons: vec![Horizon::Now],
        ..Default::default()
    })?;
    let mut blocked: Vec<String> = Vec::new();
    for w in open.iter().filter(|w| w.blocked) {
        let Some(reason) = w.blocked_reasons.first() else { continue };
        let why = match reason {
            BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } => {
                let who = super::load::holder(r, ctx, work_id)?.map(|n| format!(", held by {n}")).unwrap_or_default();
                format!("waits on {}{who}", named(r, work_id)?)
            }
            other => other.text(),
        };
        blocked.push(format!("{} {why}", named(r, &w.id)?));
    }
    let text = if blocked.is_empty() {
        "Nothing on now is blocked.".to_string()
    } else {
        let shown: Vec<String> = blocked.iter().take(NAMED).cloned().collect();
        let more = blocked.len().saturating_sub(NAMED);
        let tail = if more > 0 { format!("; {more} more") } else { String::new() };
        format!("{} blocked: {}{tail}.", plural(blocked.len(), "item is", "items are"), shown.join("; "))
    };
    answers.push(Answer { question: Question::Blocked, text, href: "/board".into() });

    let flow = super::progress::progress(r, ctx, Some(2))?;
    let slowest = flow
        .stages
        .iter()
        .filter(|s| s.median_h.is_some())
        .max_by(|a, b| a.median_h.partial_cmp(&b.median_h).unwrap_or(std::cmp::Ordering::Equal));
    let text = match slowest {
        Some(s) => {
            let next = super::progress::FLOW
                .iter()
                .position(|x| *x == s.stage)
                .and_then(|i| super::progress::FLOW.get(i + 1))
                .map(|n| n.words())
                .unwrap_or_else(|| "prod".into());
            let now = match (&s.oldest, s.oldest_h) {
                (Some(id), Some(h)) if s.waiting > 0 => {
                    format!("; {} there now, the oldest {} for {}", s.waiting, named(r, id)?, hours(h))
                }
                _ => String::new(),
            };
            format!(
                "Work waits longest in {} → {next}: median {} over the last two weeks{now}.",
                s.stage.words(),
                hours(s.median_h.unwrap_or(0.0))
            )
        }
        None => "No item left a stage in the last two weeks.".to_string(),
    };
    answers.push(Answer { question: Question::Waits, text, href: "/progress".into() });

    answers.push(Answer { question: Question::Trend, text: trend(r, ctx, &changes, &this_week, &last_week)?, href: "/insights".into() });
    answers.push(Answer { question: Question::Plans, text: plans(r, ctx)?, href: "/roadmap".into() });
    let team = super::load::team(r, ctx)?;
    answers.push(Answer { question: Question::Load, text: team.sentence(), href: "/".into() });
    answers.push(Answer { question: Question::Output, text: team.output_sentence(), href: "/progress".into() });

    Ok(Today { at: ctx.now, answers, this_week, last_week })
}

/// Faster or slower than last week up to the same point. Days loom recorded nothing in (before its record began, or
/// while it was off) are no record, never zero: the sentence says so and gives last week's full count instead
/// (CER-503: "41 shipped (up from 0)" beside a table saying 40).
fn trend(r: &dyn Reader, ctx: &Ctx, changes: &metrics::Changes, this: &Counts, last: &Counts) -> Result<String> {
    let week = week_of(ctx.now);
    let (from, to) = (week.minus(WEEK), ctx.now.minus(WEEK));
    let recorded = !r
        .events(&crate::store::EventQuery { since: Some(from), until: Some(to), limit: Some(1), ..Default::default() })?
        .is_empty();
    if !recorded {
        let full = metrics::counts(r, changes, from, week)?;
        return Ok(format!(
            "This week: {} shipped, {} merged. loom has no record from {} to {} to compare with; last week in full: \
             {} shipped, {} merged.",
            this.shipped,
            this.merged,
            super::report::working_date(from, 0.0),
            super::report::working_date(to, 0.0),
            full.shipped,
            full.merged
        ));
    }
    let trend = |now: u32, then: u32| match now.cmp(&then) {
        std::cmp::Ordering::Greater => format!("up from {then}"),
        std::cmp::Ordering::Less => format!("down from {then}"),
        std::cmp::Ordering::Equal => "level".to_string(),
    };
    let verdict = match (this.shipped + this.merged).cmp(&(last.shipped + last.merged)) {
        std::cmp::Ordering::Greater => "Faster",
        std::cmp::Ordering::Less => "Slower",
        std::cmp::Ordering::Equal => "Level",
    };
    Ok(format!(
        "{verdict} than last week by this point: {} shipped ({}), {} merged ({}).",
        this.shipped,
        trend(this.shipped, last.shipped),
        this.merged,
        trend(this.merged, last.merged),
    ))
}

/// Each epic on now as its progress row (`ops::epic_rows`), the same the Roadmap, Home and the report show.
fn plans(r: &dyn Reader, ctx: &Ctx) -> Result<String> {
    let rows: Vec<super::epic_rows::EpicRow> =
        super::epic_rows::rows(r, ctx)?.into_iter().filter(|e| e.horizon == Horizon::Now).collect();
    if rows.is_empty() {
        return Ok("No epic is on now.".into());
    }
    let shown: Vec<String> = rows.iter().take(NAMED).map(|e| format!("{} {}", e.work.id, e.line())).collect();
    let more = rows.len().saturating_sub(NAMED);
    let tail = if more > 0 { format!("; {more} more on the Roadmap") } else { String::new() };
    Ok(format!("{} on now: {}{tail}.", plural(rows.len(), "epic", "epics"), shown.join("; ")))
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
