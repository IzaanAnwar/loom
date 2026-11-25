//! The management report of a plan (CER-491): one page a manager can read, generated from live data, never typed.
//! Status by rule, when it is likely done and at the latest as dates, the work by phase, what moved since the last
//! recorded report, what blocks the plan and on what, risks, decisions waiting on the owner, and research findings.
//! Plain words: titles, not ids; "likely" and "at the latest", never percentiles; everything through the export
//! mask. Reading it changes nothing; `record` (sending it) keeps a `report.recorded` event with each item's stage and
//! the forecast, which the next report compares against.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::proposal::{self, LivePlan};
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::mask::for_export;
use crate::domain::model::*;
use crate::domain::planning::Severity;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanReport {
    pub work_id: String,
    pub status: String,
    /// Why the status is what it is, in one line.
    pub why: String,
    pub likely: Option<String>,
    pub latest: Option<String>,
    pub markdown: String,
}

/// What a recorded report kept: each plan item's stage by its key, and the forecast then.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub items: BTreeMap<String, String>,
    pub p50: f64,
    pub p85: f64,
    pub likely: Option<String>,
    pub latest: Option<String>,
}

/// The day `days` working days after `from`.
pub fn working_day(from: Ts, days: f64) -> Ts {
    let mut t = from;
    let mut left = days.ceil().max(0.0) as i64;
    let day = std::time::Duration::from_secs(86_400);
    let weekday = |t: Ts| (t.unix_ms().div_euclid(86_400_000) + 3).rem_euclid(7);
    while left > 0 {
        t = t.plus(day);
        if weekday(t) < 5 {
            left -= 1;
        }
    }
    t
}

/// The calendar day `days` working days after `from`, as "Fri 5 Dec".
pub fn working_date(from: Ts, days: f64) -> String {
    let t = working_day(from, days);
    let weekday = |t: Ts| (t.unix_ms().div_euclid(86_400_000) + 3).rem_euclid(7);
    let names = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let s = t.to_string();
    let (m, d) = (s[5..7].parse::<usize>().unwrap_or(1), s[8..10].parse::<u32>().unwrap_or(1));
    format!("{} {d} {}", names[weekday(t) as usize], months[m.saturating_sub(1).min(11)])
}

/// Each plan item that is blocked, with what it waits on in the words `today` and the item page print
/// (`standing::blocked_why`): an item waiting on an earlier one of the same plan is blocked too.
fn blockers(r: &dyn Reader, ctx: &Ctx, live: &LivePlan) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for i in &live.items {
        let Some(c) = &i.child else { continue };
        if let Some(why) = super::standing::blocked_why(r, ctx.cfg, ctx.now, &super::need_work(r, c)?)? {
            out.push(format!("- {} ({}) {why}", for_export(&i.title), i.accountable.as_deref().unwrap_or("no owner")));
        }
    }
    Ok(out)
}

/// Plan keys in a finding's text become the items' titles.
fn titled(text: &str, live: &LivePlan) -> String {
    let mut out = text.to_string();
    for i in live.items.iter().filter(|i| i.key.len() > 2) {
        out = out
            .split_inclusive(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_'))
            .map(|w| {
                let (word, tail) =
                    w.split_at(w.trim_end_matches(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_')).len());
                if word == i.key { format!("\"{}\"{tail}", i.title) } else { w.to_string() }
            })
            .collect();
    }
    out
}

fn last_recorded(r: &dyn Reader, work_id: &str) -> Result<Option<(Ts, Snapshot)>> {
    let q = EventQuery {
        kinds: vec![ty::REPORT_RECORDED.into()],
        work_id: Some(work_id.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.into_iter().next().and_then(|e| Some((e.ts, serde_json::from_value(e.data).ok()?))))
}

fn snapshot(live: &LivePlan, now: Ts) -> Snapshot {
    let f = &live.report.forecast;
    let items = live
        .items
        .iter()
        .map(|i| (i.key.clone(), i.stage.map(|s| s.words()).unwrap_or_else(|| "not started".into())))
        .collect();
    let eta = eta(live, None, now);
    Snapshot {
        items,
        p50: f.p50,
        p85: f.p85,
        likely: eta.as_ref().map(|e| e.likely.clone()),
        latest: eta.map(|e| e.latest),
    }
}

/// When the plan, or one item of it by key, is likely done and at the latest, and its slip against the approved
/// forecast. None once it is done or has no forecast, so a guess is never shown as a date.
#[derive(Clone, Debug, PartialEq)]
pub struct Eta {
    pub likely: String,
    pub latest: String,
    /// Working days later than approved (negative is earlier); None without an approved forecast to compare.
    pub slip: Option<f64>,
    /// Working days from now to the likely and the latest date.
    pub days: (f64, f64),
}

impl Eta {
    /// When customers likely have it: the ready dates plus the release forecast (`progress::release_wait`).
    pub fn live(&self, now: Ts, wait: f64) -> (String, String) {
        (working_date(now, self.days.0 + wait), working_date(now, self.days.1 + wait))
    }
}

pub fn eta(live: &LivePlan, key: Option<&str>, now: Ts) -> Option<Eta> {
    let f = &live.report.forecast;
    let (p50, p85, slip) = match key {
        None => (f.p50, f.p85, live.slip),
        Some(k) => {
            let item = live.items.iter().find(|i| i.key == k)?;
            if item.stage.is_some_and(Stage::is_shipped) {
                return None;
            }
            let x = f.items.iter().find(|x| x.key == k)?;
            (x.p50, x.p85, live.item_slips.get(k).copied())
        }
    };
    (p50 > 0.0).then(|| Eta { likely: working_date(now, p50), latest: working_date(now, p85), slip, days: (p50, p85) })
}

/// More than a working day later than approved: the report's Amber and a card's at-risk.
pub fn slipping(slip: f64) -> bool {
    slip > 1.0
}

/// The report as it stands; reading it changes nothing.
pub fn plan_report(r: &dyn Reader, ctx: &Ctx, work_id: &str) -> Result<PlanReport> {
    let live = proposal::live(r, ctx, work_id)?.ok_or_else(|| Error::not_found("approved plan", work_id))?;
    let parent = super::need_work(r, work_id)?;
    let truth = super::truth::Truth::read(r)?;
    let children: Vec<&str> = live.items.iter().filter_map(|i| i.child.as_deref()).collect();
    let stale: Vec<&str> = children.iter().copied().filter(|c| truth.stale.contains_key(*c)).collect();
    // One rule (CER-503): the report's colour and why come from the epic's progress row, which the Roadmap, Home,
    // `today` and the Jira card show too, so Red never sits beside "on track".
    let progress = super::epic_rows::row(r, ctx, work_id)?;
    let (rag, why) = match &progress {
        Some(row) if !row.reasons.is_empty() => (row.rag(), row.reasons.join("; ")),
        Some(row) => (row.rag(), row.status_words()),
        None => ("Green", "on track".into()),
    };
    let snap = snapshot(&live, ctx.now);
    let t = |s: &str| for_export(s);
    let mut md = Vec::new();
    md.push(format!("# {}", t(if live.outcome.is_empty() { &parent.title } else { &live.outcome })));
    md.push(format!("**Status: {rag}.** {why}. Report of {}.", working_date(ctx.now, 0.0)));
    let deadline = live.deadline.as_deref().map(|d| format!(" The deadline is {d}.")).unwrap_or_default();
    let wait = super::progress::release_wait(r, ctx)?;
    match (eta(&live, None, ctx.now), wait) {
        (Some(e), Some(w)) => {
            let (l, x) = e.live(ctx.now, w);
            md.push(format!(
                "Live for customers likely **{l}**, at the latest **{x}** (ready to ship likely {}).{deadline}",
                e.likely
            ));
        }
        (Some(e), None) => {
            md.push(format!("Ready to ship likely **{}**, at the latest **{}**.{deadline}", e.likely, e.latest))
        }
        _ => md.push("Every planned item is done.".into()),
    }
    if let Some(row) = &progress {
        md.push(format!("Progress: {} · {}.", row.parts.words(), row.status_words()));
    }
    if live.report.blocking > 0 {
        md.push(format!(
            "Plan records incomplete: {} problem(s) in the plan itself to fix (they say nothing about the date; see \
             For engineers).",
            live.report.blocking
        ));
    }
    let row = |i: &proposal::LiveItem| {
        let since = i.child.as_deref().and_then(|c| r.work(c).ok().flatten()).and_then(|w| w.stage_since);
        let stage = super::standing::plain_words(i.stage.unwrap_or(Stage::Planned), since);
        let p50 = live.report.forecast.items.iter().find(|x| x.key == i.key).map(|x| x.p50);
        let when = match (i.stage, p50) {
            (Some(s), _) if s.is_shipped() => "-".to_string(),
            (_, Some(d)) => working_date(ctx.now, d),
            _ => "-".into(),
        };
        format!("| {} | {} | {stage} | {when} |", t(&i.title), i.accountable.as_deref().unwrap_or("no owner"))
    };
    let groups: Vec<(String, Vec<&proposal::LiveItem>)> = if live.phases.is_empty() {
        vec![("The work".into(), live.items.iter().collect())]
    } else {
        live.phases
            .iter()
            .map(|p| {
                (p.title.clone(), live.items.iter().filter(|i| i.phase.as_deref() == Some(p.key.as_str())).collect())
            })
            .filter(|(_, items): &(String, Vec<_>)| !items.is_empty())
            .collect()
    };
    for (title, items) in groups {
        md.push(format!("## {}", t(&title)));
        md.push("| Item | Owner | Where it is | Ready to ship by |\n|---|---|---|---|".into());
        let last = md.len() - 1;
        md[last].push_str(&items.iter().map(|i| format!("\n{}", row(i))).collect::<String>());
    }
    md.push("## Since the last report".into());
    match last_recorded(r, work_id)? {
        None => md.push("This is the first report.".into()),
        Some((at, before)) => {
            let moved: Vec<String> = live
                .items
                .iter()
                .filter_map(|i| {
                    let now = snap.items.get(&i.key)?;
                    let then = before.items.get(&i.key)?;
                    (now != then).then(|| format!("- {}: {then} → {now}", t(&i.title)))
                })
                .collect();
            let mut lines = vec![format!("Last report: {}.", working_date(at, 0.0))];
            if let (Some(was), Some(is)) = (&before.likely, &snap.likely)
                && was != is
            {
                lines.push(format!("Likely date moved from {was} to {is}."));
            }
            lines.push(if moved.is_empty() { "No item moved.".into() } else { moved.join("\n") });
            md.push(lines.join("\n\n"));
        }
    }
    md.push("## Blocked".into());
    let mut b = blockers(r, ctx, &live)?;
    for i in live.items.iter().filter(|i| i.child.as_deref().is_some_and(|c| stale.contains(&c))) {
        let hours = i.child.as_deref().and_then(|c| truth.stale.get(c)).copied().unwrap_or(0);
        b.push(format!(
            "- {} ({}): no news for {} days",
            t(&i.title),
            i.accountable.as_deref().unwrap_or("no owner"),
            hours / 24
        ));
    }
    md.push(if b.is_empty() { "Nothing.".into() } else { b.join("\n") });
    md.push("## Risks".into());
    let mut risks: Vec<String> =
        super::epic_rows::overloaded(ctx.cfg, &live).into_iter().map(|x| format!("- {}", capitalised(&x))).collect();
    risks.extend(
        live.items
            .iter()
            .filter(|i| i.kind == "risk")
            .map(|i| format!("- {} ({})", t(&i.title), i.accountable.as_deref().unwrap_or("no owner"))),
    );
    for i in &live.items {
        if let Some(c) = &i.child
            && super::standing::unverified(r, &super::need_work(r, c)?)?
        {
            risks.push(format!("- {}: shipped without a QA proof", t(&i.title)));
        }
    }
    let notes: Vec<String> = live
        .report
        .findings
        .iter()
        .filter(|x| matches!(x.severity, Severity::Warn | Severity::Block))
        .map(|x| format!("- {}", t(&titled(&x.text, &live))))
        .collect();
    if !notes.is_empty() {
        risks.push(format!(
            "- The plan has {} open note(s) (work not yet scheduled or details missing): the date may move until \
             they are settled",
            notes.len()
        ));
    }
    md.push(if risks.is_empty() { "None recorded.".into() } else { risks.join("\n") });
    md.push("## Decisions waiting on the owner".into());
    let mut asks = Vec::new();
    for c in children.iter().copied().chain([work_id]) {
        let q = DecisionQuery { states: vec![DecisionState::Open], work_id: Some(c.to_string()), ..Default::default() };
        asks.extend(r.decisions(&q)?.into_iter().filter(|d| !d.waits_on_review()).map(|d| {
            let first = d.what.lines().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('|')).unwrap_or("");
            format!("- {}", t(first.trim()))
        }));
    }
    md.push(if asks.is_empty() { "None.".into() } else { asks.join("\n") });
    let research: Vec<_> = live.items.iter().filter(|i| matches!(i.kind.as_str(), "research" | "competitor")).collect();
    if !research.is_empty() {
        md.push("## What the research found".into());
        let mut found = Vec::new();
        for i in research {
            let note = match &i.child {
                Some(c) => super::handoff::get(r, c)?.map(|h| h.body_md.lines().next().unwrap_or_default().to_string()),
                None => None,
            };
            found.push(format!("- {}: {}", t(&i.title), t(note.as_deref().unwrap_or("nothing recorded yet"))));
        }
        md.push(found.join("\n"));
    }
    if !notes.is_empty() {
        md.push("## For engineers".into());
        md.push(notes.join("\n"));
    }
    Ok(PlanReport {
        work_id: work_id.to_string(),
        status: rag.into(),
        why,
        likely: snap.likely,
        latest: snap.latest,
        markdown: md.join("\n\n"),
    })
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// Sends the report: the same page, and a `report.recorded` event keeping each item's stage and the forecast, so
/// the next report says what moved and how the dates changed. Only this writes.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str) -> Result<PlanReport> {
    let report = plan_report(&*tx, ctx, work_id)?;
    let live = proposal::live(&*tx, ctx, work_id)?.ok_or_else(|| Error::not_found("approved plan", work_id))?;
    let snap = snapshot(&live, ctx.now);
    let data = json!({"status": report.status, "items": snap.items, "p50": snap.p50, "p85": snap.p85,
        "likely": snap.likely, "latest": snap.latest});
    emit(tx, ctx, ctx.event(ty::REPORT_RECORDED).work(Some(work_id)).data(data))?;
    Ok(report)
}
