//! One progress view per epic, the same row on the Roadmap, the epic's page, Home, `loom today`, the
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
    /// "live for customers likely Mon 7 Dec (latest Wed 9 Dec)", "no date yet: Ana owes the plan", "live".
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

/// A name longer than this is cut again, at its first ": " or ", ".
const NAME_CHARS: usize = 56;
/// What has to stand before that ": " and that ", " for the cut to leave a name that says something.
const BEFORE_COLON: usize = 18;
const BEFORE_COMMA: usize = 28;

/// An item or an ask as people call it: its title up to the first "; ", " — " or " (", and when that is still long,
/// up to its first ": " or ", " far enough in. A cut that leaves a single word is not a name, so it is not made.
pub fn short_name(title: &str) -> String {
    let flat = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut = |text: &str, marks: &[&str], before: usize| {
        let mut at: Vec<usize> = marks.iter().flat_map(|mark| text.match_indices(mark)).map(|(i, _)| i).collect();
        at.sort_unstable();
        at.into_iter()
            .map(|i| text[..i].trim_end())
            .find(|name| name.contains(' ') && name.chars().count() >= before)
            .map(str::to_owned)
    };
    let name = cut(&flat, &["; ", " — ", " ("], 0).unwrap_or(flat);
    if name.chars().count() <= NAME_CHARS {
        return name;
    }
    cut(&name, &[": "], BEFORE_COLON).or_else(|| cut(&name, &[", "], BEFORE_COMMA)).unwrap_or(name)
}

/// Every open epic (an item with children, not cancelled, not finished before this week), in the order a manager
/// reads them: at risk first, then waiting, then by ready date, not started last. Finished means every part is
/// live, never the rolled-up stage: an epic whose own work shipped with follow-ups planned is still open.
pub fn rows(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<EpicRow>> {
    let all = r.works(&WorkQuery::default())?;
    let parents: BTreeSet<&str> =
        all.iter().filter(|w| w.stage != Stage::Cancelled).filter_map(|w| w.parent_id.as_deref()).collect();
    let truth = Truth::read(r)?;
    let wait = super::progress::release_wait(r, ctx)?;
    let mut out = Vec::new();
    for w in all.iter().filter(|w| parents.contains(w.id.as_str()) && w.stage != Stage::Cancelled) {
        if let Some(row) = row_of(r, ctx, &truth, wait, w)?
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
    let wait = super::progress::release_wait(r, ctx)?;
    row_of(r, ctx, &Truth::read(r)?, wait, &w)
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

fn row_of(r: &dyn Reader, ctx: &Ctx, truth: &Truth, wait: Option<f64>, w: &Work) -> Result<Option<EpicRow>> {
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
    let when = match (&eta, &plan) {
        _ if all_live => "live".to_string(),
        (Some(e), _) => when_words(e, ctx.now, wait),
        (None, Some(_)) => "no date yet: the plan has no forecast".to_string(),
        (None, None) => no_plan(ctx.cfg, w),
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

/// The forecast runs to QA verified, not to prod, so on its own it is a ready-to-ship date; with the
/// release forecast it is when customers likely have it.
pub fn when_words(e: &super::report::Eta, now: crate::clock::Ts, wait: Option<f64>) -> String {
    let (what, likely, latest) = match wait {
        Some(w) => {
            let (l, x) = e.live(now, w);
            ("live for customers", l, x)
        }
        None => ("ready to ship", e.likely.clone(), e.latest.clone()),
    };
    if latest != likely {
        format!("{what} likely {likely} (latest {latest})")
    } else {
        format!("{what} likely {likely}")
    }
}

/// An epic without an approved plan has no date; it says who owes the plan, its accountable person.
pub fn no_plan(cfg: &crate::config::Config, w: &Work) -> String {
    match &w.accountable_id {
        Some(a) => format!("no date yet: {} owes the plan", super::load::person_name(cfg, a)),
        None => "no date yet: no plan and nobody accountable".into(),
    }
}

/// Parts at which an epic without an approved plan is big enough that the plan nudge names it.
const BIG_EPIC_PARTS: u32 = 3;

/// The plan nudge for a big epic without an approved plan (12 of 13 epics had no date because nobody
/// proposed a plan): what it is, who owes the plan, and how to propose one. None for a small, finished or planned one.
/// `proposed`: the open plan proposals by item (`proposal::open`), read once by the caller.
pub fn plan_nudge<T>(
    r: &dyn Reader,
    ctx: &Ctx,
    id: &str,
    proposed: &std::collections::BTreeMap<String, T>,
) -> Result<Option<String>> {
    let Some(w) = r.work(id)? else { return Ok(None) };
    let Some(parts) = super::standing::parts(r, ctx.cfg, ctx.now, &w)? else { return Ok(None) };
    if parts.total < BIG_EPIC_PARTS || finished(&parts) || proposed.contains_key(id) {
        return Ok(None);
    }
    if super::proposal::live(r, ctx, id)?.is_some() {
        return Ok(None);
    }
    Ok(Some(format!(
        "loom: {id} has {} parts and no approved plan, so it has no date ({}). Plan it with the plan-work skill: a \
         plan file, `loom work decompose {id} --plan <file> --check` until no BLOCK remains, then --propose.",
        parts.total,
        no_plan(ctx.cfg, &w)
    )))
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
    if let Some(p) = plan {
        out.extend(overloaded(ctx.cfg, p));
    }
    if let Some(why) = super::standing::blocked_why(r, ctx.cfg, ctx.now, w)? {
        out.push(why);
    }
    let kids = r.works(&WorkQuery { parent_id: Some(w.id.clone()), ..Default::default() })?;
    let ours: Vec<&str> = kids.iter().map(|k| k.id.as_str()).collect();
    for k in &kids {
        let inside = k.blocked_reasons.iter().all(|b| {
            matches!(b, BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } if ours.contains(&work_id.as_str()))
        });
        if !inside && let Some(why) = super::standing::blocked_why(r, ctx.cfg, ctx.now, k)? {
            out.push(super::standing::part_waits(k, &why));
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

/// One person alone on the path that sets the finish date with more than about two weeks of work queued (the
/// planner's `overload` finding, from loom's load and capacity numbers), in plain words: "Ana alone carries "W6
/// Portfolio…" and "W7 Words…", with about 3 weeks of work queued: the date holds only if someone else takes one of
/// them". The row is at risk while it stands, so the report is never Green beside it.
pub fn overloaded(cfg: &crate::config::Config, plan: &LivePlan) -> Vec<String> {
    let mut by: std::collections::BTreeMap<&str, (f64, Vec<String>)> = std::collections::BTreeMap::new();
    for f in plan.report.findings.iter().filter(|f| !f.accepted) {
        let (Some(q), Some(key)) = (&f.queued, &f.item) else { continue };
        let title = plan.items.iter().find(|i| &i.key == key).map_or_else(|| key.clone(), |i| for_export(&i.title));
        let e = by.entry(q.who.as_str()).or_default();
        e.0 = e.0.max(q.weeks);
        e.1.push(format!("\"{}\"", short_title(&title, 40)));
    }
    by.into_iter()
        .map(|(who, (weeks, items))| {
            let them = if items.len() == 1 { "it" } else { "one of them" };
            format!(
                "{} alone carries {}, with about {weeks:.0} weeks of work queued: the date holds only if someone else \
                 takes {them}",
                super::load::person_name(cfg, who),
                and_list(&items)
            )
        })
        .collect()
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [head @ .., last] => format!("{} and {last}", head.join(", ")),
    }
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

    /// The owner alone on the last two steps with weeks queued is a risk in plain words, said once.
    #[test]
    fn one_person_alone_on_the_finish_path_with_weeks_queued_is_a_risk() {
        use crate::domain::planning::{Finding, Queued, Report, Severity};
        let cfg = crate::config::Config::parse(crate::config::TEST_CONFIG, "test").unwrap();
        let item = |key: &str, title: &str| super::super::proposal::LiveItem {
            key: key.into(),
            title: title.into(),
            kind: "task".into(),
            phase: None,
            accountable: Some(cfg.me.id.clone()),
            child: None,
            stage: None,
        };
        let finding = |key: &str, weeks: f64| Finding {
            id: format!("overload:{key}"),
            check: "overload".into(),
            severity: Severity::Warn,
            item: Some(key.into()),
            items: vec![key.into()],
            text: String::new(),
            accepted: false,
            queued: Some(Queued { who: cfg.me.id.clone(), weeks }),
        };
        let report = Report {
            assignments: Vec::new(),
            forecast: crate::domain::planning::Forecast {
                p50: 0.0,
                p85: 0.0,
                items: Vec::new(),
                phases: Default::default(),
                critical_path: Vec::new(),
                basis: String::new(),
            },
            findings: vec![finding("w6", 2.6), finding("w7", 3.2)],
            blocking: 0,
        };
        let plan = LivePlan {
            decision_id: "D-1".into(),
            outcome: String::new(),
            ask: String::new(),
            deadline: None,
            items: vec![item("w6", "W6 Portfolio and search"), item("w7", "W7 Words and phone pass")],
            phases: Vec::new(),
            baseline: None,
            report,
            slip: None,
            item_slips: Default::default(),
        };
        let name = super::super::load::person_name(&cfg, &cfg.me.id);
        assert_eq!(
            overloaded(&cfg, &plan),
            vec![format!(
                "{name} alone carries \"W6 Portfolio and search\" and \"W7 Words and phone pass\", with about 3 weeks of \
                 work queued: the date holds only if someone else takes one of them"
            )]
        );
    }

    /// With the release forecast the date is when customers likely have it, else when it is ready.
    #[test]
    fn the_date_is_live_for_customers_once_a_release_forecast_exists() {
        use super::super::report::{Eta, working_date};
        let now: crate::clock::Ts = "2026-11-25T09:00:00Z".parse().unwrap();
        let e = Eta { likely: working_date(now, 3.0), latest: working_date(now, 5.0), slip: None, days: (3.0, 5.0) };
        assert_eq!(when_words(&e, now, None), format!("ready to ship likely {} (latest {})", e.likely, e.latest));
        let live = format!("live for customers likely {} (latest {})", working_date(now, 4.5), working_date(now, 6.5));
        assert_eq!(when_words(&e, now, Some(1.5)), live);
    }

    #[test]
    fn a_short_title_ends_at_its_first_clause() {
        let t = "Customer app shows what needs you first, the same everywhere; the council scores it 8/10+";
        assert_eq!(short_title(t, 80), "Customer app shows what needs you first, the same everywhere…");
        assert_eq!(short_title("Hosted email — v1 mailboxes", 80), "Hosted email…");
        assert_eq!(short_title("MFA for password users", 10), "MFA for p…");
    }

    #[test]
    fn a_short_name_is_what_people_call_the_item() {
        for (title, name) in [
            ("Cart page is ready the moment it opens; the total no longer jumps", "Cart page is ready the moment it opens"),
            ("Hosted email via OpenSRS (v1) — mailboxes; billing", "Hosted email via OpenSRS"),
            ("Infra and ops: restore drill, secret expiry warnings", "Infra and ops: restore drill, secret expiry warnings"),
            ("Evidence checks: the one-SHA rule ignores incidental hex, and says which line it read", "Evidence checks: the one-SHA rule ignores incidental hex"),
            ("Release records match prod: the board reads the real prod tag and orders by version", "Release records match prod"),
            ("App redesign: every page calm and focused so people read it at a glance", "App redesign: every page calm and focused so people read it at a glance"),
            ("acme-labs/acme: publish the source with each image release (GPLv3)", "acme-labs/acme: publish the source with each image release"),
            ("Reports (beta)", "Reports (beta)"),
        ] {
            assert_eq!(short_name(title), name, "{title}");
        }
    }
}
