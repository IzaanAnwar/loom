//! The team's weekly flow (`/api/progress`, `loom progress`): what was merged, QA verified and shipped each week,
//! how long items spend in each stage and where they wait now, throughput per epic, and who and which sessions
//! the flow came from. It measures the system: people appear as attribution in the team's totals, in config
//! order, never ranked. Team reads its counts from the same functions.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::msg::session_label;
use super::{Ctx, people};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::kpi::insights::{is_promotion, stat, week_of};
use crate::kpi::metrics::{self, Changes};
use crate::store::{EventQuery, FeedQuery, PrQuery, Reader, WorkQuery};

pub const WEEKS: u32 = 8;
pub const WEEKS_MAX: u32 = 26;
const WEEK: Duration = Duration::from_secs(7 * 86_400);
const EPICS_MAX: usize = 20;
const SESSIONS_MAX: usize = 20;
/// The stages an item waits in on its way to prod.
pub const FLOW: [Stage; 6] =
    [Stage::Planned, Stage::Building, Stage::InPr, Stage::Merged, Stage::OnQa, Stage::QaVerified];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub at: Ts,
    /// Monday 00:00 UTC of each week, oldest first; the last is this week so far.
    pub weeks: Vec<Week>,
    pub stages: Vec<StageFlow>,
    pub epics: Vec<EpicFlow>,
    pub people: Vec<PersonFlow>,
    pub sessions: Vec<SessionFlow>,
    /// The oldest stage change on record: time in stage before it is unknown.
    pub stages_from: Option<Ts>,
    /// When loom's own record starts (its first event that is not an import): weeks before it are unknown, not 0.
    pub record_from: Option<Ts>,
    /// Review quality and owner time, from loom's own review evidence, findings, defects and decisions.
    pub review: super::reviewer::ReviewFlow,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Week {
    pub start: Ts,
    /// PRs merged, promotions (one shared branch into another) left out: the Overview's and Insights' count.
    pub merged: u32,
    /// Items that first reached QA verified.
    pub verified: u32,
    /// Items that first reached prod (a release after their last merge, or an install).
    pub shipped: u32,
    /// Items that first started building.
    pub started: u32,
    pub releases: u32,
    /// Commits pushed, from the feed.
    pub commits: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StageFlow {
    pub stage: Stage,
    /// Time spent in the stage by items that left it in the window, in hours.
    pub median_h: Option<f64>,
    pub p90_h: Option<f64>,
    pub n: u32,
    /// The median per week (by when items left the stage), as `weeks`.
    pub by_week: Vec<Option<f64>>,
    /// Items in the stage now, and how long the oldest has waited (from `stage_since`).
    pub waiting: u32,
    pub oldest_h: Option<f64>,
    pub oldest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EpicFlow {
    pub id: String,
    pub title: String,
    pub stage: Stage,
    /// How much is live (`standing::Parts`), the one progress number every surface shows.
    #[serde(default)]
    pub parts: super::standing::Parts,
    /// Per week: children that first reached prod, and PRs merged on its children.
    pub shipped: Vec<u32>,
    pub merged: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonFlow {
    pub id: String,
    pub name: String,
    /// The owner, whose sessions and agents write as them.
    #[serde(rename = "self")]
    pub is_self: bool,
    /// Per week: PRs merged and opened, commits pushed.
    pub merged: Vec<u32>,
    pub opened: Vec<u32>,
    pub commits: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionFlow {
    pub id: String,
    pub name: String,
    pub commits: u32,
    pub prs: u32,
    /// Distinct items its lines touched.
    pub items: u32,
    pub last_at: Ts,
}

/// Week starts from `weeks - 1` weeks before this one up to this one.
pub fn week_starts(now: Ts, weeks: u32) -> Vec<Ts> {
    let this = week_of(now);
    (0..weeks).rev().map(|i| this.minus(WEEK * i)).collect()
}

fn slot(starts: &[Ts], t: Ts) -> Option<usize> {
    let first = *starts.first()?;
    if t < first {
        return None;
    }
    let i = (t.secs_since(first) / WEEK.as_secs() as i64) as usize;
    (i < starts.len()).then_some(i)
}

/// Of `all` PRs, the merged ones, promotions left out, with who wrote each (`people::pr_author`), merged in
/// `[since, until)`. The caller reads every PR once: filtering by state in SQL was slower than reading them all.
pub fn merged_prs(all: &[Pr], ctx: &Ctx, since: Ts, until: Ts) -> Vec<(Option<String>, Pr)> {
    metrics::merged(all)
        .filter(|(_, m)| *m >= since && *m < until)
        .map(|(p, _)| (people::pr_author(ctx.cfg, p), p.clone()))
        .collect()
}

fn stage_changes(r: &dyn Reader) -> Result<Changes> {
    metrics::read_changes(r)
}

pub fn progress(r: &dyn Reader, ctx: &Ctx, weeks: Option<u32>) -> Result<Progress> {
    let n = weeks.unwrap_or(WEEKS);
    if !(1..=WEEKS_MAX).contains(&n) {
        return Err(Error::usage(format!("weeks must be 1 to {WEEKS_MAX}")));
    }
    let starts = week_starts(ctx.now, n);
    let since = starts[0];
    let blank = || vec![0u32; starts.len()];
    let mut out: Vec<Week> = starts
        .iter()
        .map(|s| Week { start: *s, merged: 0, verified: 0, shipped: 0, started: 0, releases: 0, commits: 0 })
        .collect();

    let prs = r.prs(&PrQuery::default())?;
    let merged = merged_prs(&prs, ctx, since, ctx.now.plus(Duration::from_secs(1)));
    for (_, p) in &merged {
        if let Some(i) = p.merged_at.and_then(|m| slot(&starts, m)) {
            out[i].merged += 1;
        }
    }
    let changes = stage_changes(r)?;
    let stages_from = changes.values().filter_map(|v| v.first().map(|(t, _, _)| *t)).min();
    let shipped = metrics::shipped(&changes);
    let verified = metrics::verified(&changes);
    let started = metrics::started(&changes);
    for (map, set) in [(&shipped, 0), (&verified, 1), (&started, 2)] {
        for t in map.values() {
            if let Some(i) = slot(&starts, *t) {
                match set {
                    0 => out[i].shipped += 1,
                    1 => out[i].verified += 1,
                    _ => out[i].started += 1,
                }
            }
        }
    }
    for rel in r.releases()? {
        if let Some(i) = slot(&starts, rel.recorded_at) {
            out[i].releases += 1;
        }
    }
    // Only the lines the page counts: every push (commits per week and person), and the pr, stage and evidence
    // lines a session wrote (per session). Lines with no session were most of the window and counted nowhere.
    let mut lines = r.feed(&FeedQuery { kinds: vec!["push".into()], since: Some(since), ..Default::default() })?;
    lines.extend(r.feed(&FeedQuery {
        kinds: ["pr", "stage", "evidence"].map(String::from).to_vec(),
        since: Some(since),
        sessioned: true,
        ..Default::default()
    })?);
    let count = |row: &FeedRow| row.data.get("count").and_then(Value::as_u64).unwrap_or(0) as u32;
    for row in lines.iter().filter(|l| l.kind == "push") {
        if let Some(i) = slot(&starts, row.at) {
            out[i].commits += count(row);
        }
    }

    let works = r.works(&WorkQuery::default())?;
    let stages = stage_flow(ctx, &starts, &changes, &works);
    let mut epics = epic_flow(&starts, &works, &shipped, &merged);
    for e in &mut epics {
        if let Some(w) = works.iter().find(|w| w.id == e.id) {
            e.parts = super::standing::parts(r, ctx.cfg, ctx.now, w)?.unwrap_or_default();
        }
    }

    let mut people_out: Vec<PersonFlow> = people::people(ctx.cfg)
        .into_iter()
        .map(|p| PersonFlow {
            id: p.id,
            name: p.name,
            is_self: p.is_self,
            merged: blank(),
            opened: blank(),
            commits: blank(),
        })
        .collect();
    for (who, p) in &merged {
        if let (Some(who), Some(i)) =
            (who.as_deref().filter(|w| !w.starts_with("service:")), p.merged_at.and_then(|m| slot(&starts, m)))
        {
            let at = person_at(&mut people_out, who, starts.len());
            people_out[at].merged[i] += 1;
        }
    }
    for p in &prs {
        let (Some(who), Some(i)) = (people::pr_author(ctx.cfg, p), p.opened_at.and_then(|t| slot(&starts, t))) else {
            continue;
        };
        if !who.starts_with("service:") && !is_promotion(p) {
            let at = person_at(&mut people_out, &who, starts.len());
            people_out[at].opened[i] += 1;
        }
    }
    for row in lines.iter().filter(|l| l.kind == "push") {
        if let (Some(who), Some(i)) = (row.person.as_deref(), slot(&starts, row.at)) {
            let at = person_at(&mut people_out, who, starts.len());
            people_out[at].commits[i] += count(row);
        }
    }

    let mut sessions: BTreeMap<String, (u32, u32, BTreeSet<String>, Ts)> = BTreeMap::new();
    for row in &lines {
        let Some(s) = &row.session_id else { continue };
        let e = sessions.entry(s.clone()).or_insert((0, 0, BTreeSet::new(), row.at));
        if row.kind == "push" {
            e.0 += count(row);
        }
        if row.kind == "pr" && row.verb == "opened" {
            e.1 += 1;
        }
        e.2.extend(row.works.iter().cloned());
        e.3 = e.3.max(row.at);
    }
    let mut sessions_out = Vec::new();
    for (id, (commits, prs, items, last_at)) in sessions {
        let name = r.session(&id)?.map(|s| session_label(&s)).unwrap_or_else(|| id.chars().take(8).collect());
        sessions_out.push(SessionFlow { id, name, commits, prs, items: items.len() as u32, last_at });
    }
    sessions_out.sort_by(|a, b| b.last_at.cmp(&a.last_at).then(a.id.cmp(&b.id)));
    sessions_out.truncate(SESSIONS_MAX);

    Ok(Progress {
        at: ctx.now,
        weeks: out,
        stages,
        epics,
        people: people_out,
        sessions: sessions_out,
        stages_from,
        record_from: record_from(r)?,
        review: super::reviewer::flow(
            r,
            ctx.cfg,
            ctx.now,
            &starts,
            &merged.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(),
        )?,
    })
}

/// The first event loom wrote itself; imports carry their source's older times.
fn record_from(r: &dyn Reader) -> Result<Option<Ts>> {
    let mut after = 0;
    loop {
        let page = r.events(&EventQuery { after_seq: Some(after), limit: Some(500), ..Default::default() })?;
        let Some(last) = page.last() else { return Ok(None) };
        if let Some(e) = page.iter().find(|e| e.source != Source::Import) {
            return Ok(Some(e.ts));
        }
        after = last.seq;
    }
}

/// The row of a person, or a new one for an author `[team]` doesn't list (after the configured people).
fn person_at(rows: &mut Vec<PersonFlow>, id: &str, weeks: usize) -> usize {
    if let Some(i) = rows.iter().position(|p| p.id == id) {
        return i;
    }
    rows.push(PersonFlow {
        id: id.to_string(),
        name: id.to_string(),
        is_self: false,
        merged: vec![0; weeks],
        opened: vec![0; weeks],
        commits: vec![0; weeks],
    });
    rows.len() - 1
}

/// The release forecast: the median wait of the items that went from QA verified straight to prod inside
/// the two weeks `today` reads, in working days; None when none did, so a date stays "ready to ship". A ready date
/// plus this is when customers likely have it.
pub fn release_wait(r: &dyn Reader, ctx: &Ctx) -> Result<Option<f64>> {
    let since = week_starts(ctx.now, 2)[0];
    // Only items that reached prod in the window can count (`stage_fact`), so only their histories are read.
    let reached: Vec<String> = r
        .stage_facts(Some(since))?
        .into_iter()
        .filter(|f| f.stage == Stage::InProd.as_str() && f.last_at >= since)
        .map(|f| f.work_id)
        .collect();
    let hours = release_hours(&metrics::read_changes_for(r, &reached)?, since, ctx.now);
    Ok(stat(hours).median_s.map(|h| h / 24.0 * 5.0 / 7.0))
}

/// Hours from reaching QA verified to prod, for each such step made in `[since, now]`.
fn release_hours(changes: &Changes, since: Ts, now: Ts) -> Vec<f64> {
    let mut hours = Vec::new();
    for v in changes.values() {
        let mut verified_at: Option<Ts> = None;
        for (t, from, to) in v {
            if (*from, *to) == (Stage::QaVerified, Stage::InProd)
                && *t >= since
                && *t <= now
                && let Some(at) = verified_at
            {
                hours.push(t.secs_since(at).max(0) as f64 / 3600.0);
            }
            verified_at = (*to == Stage::QaVerified).then_some(*t);
        }
    }
    hours
}

/// Time in each stage: from entering it (a change to it, or an item's creation for planned) to the next change,
/// for changes in the window; and what waits in each now.
fn stage_flow(ctx: &Ctx, starts: &[Ts], changes: &Changes, works: &[Work]) -> Vec<StageFlow> {
    let created: BTreeMap<&str, Ts> = works.iter().map(|w| (w.id.as_str(), w.created_at)).collect();
    let mut dwell: BTreeMap<Stage, Vec<(usize, f64)>> = BTreeMap::new();
    for (w, v) in changes {
        let mut entered: Option<(Stage, Ts)> = None;
        for (i, (t, from, to)) in v.iter().enumerate() {
            let start = match entered {
                Some((s, at)) if s == *from => Some(at),
                _ if i == 0 && *from == Stage::Planned => created.get(w.as_str()).copied(),
                _ => None,
            };
            if let (Some(at), Some(slot)) = (start, slot(starts, *t)) {
                dwell.entry(*from).or_default().push((slot, t.secs_since(at).max(0) as f64 / 3600.0));
            }
            entered = Some((*to, *t));
        }
    }
    FLOW.iter()
        .map(|s| {
            let all: Vec<(usize, f64)> = dwell.remove(s).unwrap_or_default();
            let st = stat(all.iter().map(|(_, h)| *h).collect());
            let by_week = (0..starts.len())
                .map(|i| stat(all.iter().filter(|(w, _)| *w == i).map(|(_, h)| *h).collect()).median_s)
                .collect();
            let here: Vec<&Work> = works.iter().filter(|w| w.stage == *s && w.state != WorkState::Cancelled).collect();
            let oldest = here.iter().filter_map(|w| w.stage_since.map(|t| (t, w.id.clone()))).min();
            StageFlow {
                stage: *s,
                median_h: st.median_s,
                p90_h: st.p90_s,
                n: st.n,
                by_week,
                waiting: here.len() as u32,
                oldest_h: oldest.as_ref().map(|(t, _)| ctx.now.secs_since(*t).max(0) as f64 / 3600.0),
                oldest: oldest.map(|(_, id)| id),
            }
        })
        .collect()
}

fn epic_flow(
    starts: &[Ts],
    works: &[Work],
    shipped: &BTreeMap<String, Ts>,
    merged: &[(Option<String>, Pr)],
) -> Vec<EpicFlow> {
    let mut kids: BTreeMap<&str, Vec<&Work>> = BTreeMap::new();
    for w in works.iter().filter(|w| w.state != WorkState::Cancelled) {
        if let Some(p) = w.parent_id.as_deref() {
            kids.entry(p).or_default().push(w);
        }
    }
    let mut out = Vec::new();
    for e in works.iter().filter(|w| w.parent_id.is_none() && w.state != WorkState::Cancelled) {
        let Some(children) = kids.get(e.id.as_str()) else { continue };
        let ids: BTreeSet<&str> = children.iter().map(|c| c.id.as_str()).collect();
        let mut flow = EpicFlow {
            id: e.id.clone(),
            title: e.title.clone(),
            stage: e.stage,
            parts: Default::default(),
            shipped: vec![0; starts.len()],
            merged: vec![0; starts.len()],
        };
        for id in &ids {
            if let Some(i) = shipped.get(*id).and_then(|t| slot(starts, *t)) {
                flow.shipped[i] += 1;
            }
        }
        for (_, p) in merged {
            let on = p.work_id.iter().chain(&p.also_work).any(|w| ids.contains(w.as_str()));
            if on && let Some(i) = p.merged_at.and_then(|m| slot(starts, m)) {
                flow.merged[i] += 1;
            }
        }
        let active = flow.shipped.iter().chain(&flow.merged).any(|n| *n > 0);
        if active || !e.stage.is_terminal() {
            out.push(flow);
        }
    }
    out.sort_by(|a, b| {
        let total = |f: &EpicFlow| f.shipped.iter().chain(&f.merged).sum::<u32>();
        total(b).cmp(&total(a)).then(a.id.cmp(&b.id))
    });
    out.truncate(EPICS_MAX);
    out
}

/// Team's people: who each is, what they merged in the last `days` and what they have open. A PR a session claimed
/// counts under the session, not here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeamPerson {
    pub id: String,
    pub name: String,
    pub logins: Vec<String>,
    #[serde(rename = "self")]
    pub is_self: bool,
    pub merged_count: u32,
    /// The newest merged PRs, at most 5.
    pub merged: Vec<Pr>,
    pub open_count: u32,
}

/// A session's share of the merges: the PRs it claimed (it opened or pushed them), credited to it, not to the
/// person its agents write as.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TeamSession {
    pub id: String,
    pub name: String,
    pub merged_count: u32,
    /// The newest merged PRs, at most 5.
    pub merged: Vec<Pr>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Team {
    pub at: Ts,
    pub days: u32,
    /// Every PR merged in the last `days`, promotions left out: the total `insights.get` counts over the same
    /// window, whoever wrote it. People's, sessions' and `others_count` add up to it.
    #[serde(default)]
    pub merged_count: u32,
    /// The merges no session claimed whose author is not in loom's people list: bots, service accounts, outsiders.
    #[serde(default)]
    pub others_count: u32,
    pub people: Vec<TeamPerson>,
    #[serde(default)]
    pub sessions: Vec<TeamSession>,
}

/// The session that first claimed each PR claimed since `since`.
fn pr_sessions(r: &dyn Reader, since: Ts) -> Result<BTreeMap<String, String>> {
    let q = EventQuery { kinds: vec![ty::CLAIM_SET.into()], since: Some(since), ..Default::default() };
    let mut out = BTreeMap::new();
    for e in r.events(&q)? {
        if e.data.get("kind").and_then(Value::as_str) == Some("pr")
            && let (Some(url), Some(s)) = (e.subject, e.session_id)
        {
            out.entry(url).or_insert(s);
        }
    }
    Ok(out)
}

/// The days Team counts when asked for none.
pub const TEAM_DAYS: u32 = 14;
/// The most days Team counts.
pub const TEAM_DAYS_MAX: u32 = 365;

/// Who merged what in the last `days` (default [`TEAM_DAYS`]).
pub fn team(r: &dyn Reader, ctx: &Ctx, days: Option<u32>) -> Result<Team> {
    let days = days.unwrap_or(TEAM_DAYS);
    if !(1..=TEAM_DAYS_MAX).contains(&days) {
        return Err(Error::usage(format!("days must be 1 to {TEAM_DAYS_MAX}")));
    }
    let span = Duration::from_secs(u64::from(days) * 86_400);
    let since = ctx.now.minus(span);
    let prs = r.prs(&PrQuery::default())?;
    let mut merged = merged_prs(&prs, ctx, since, ctx.now.plus(Duration::from_secs(1)));
    merged.sort_by_key(|(_, p)| std::cmp::Reverse(p.merged_at));
    let open: Vec<Pr> = prs.iter().filter(|p| matches!(p.state, PrState::Open | PrState::Draft)).cloned().collect();
    // A PR merged in the window may have been claimed up to a window before it.
    let by_session = pr_sessions(r, since.minus(span))?;
    let mut sessions: BTreeMap<String, Vec<&Pr>> = BTreeMap::new();
    for (_, p) in &merged {
        if let Some(s) = by_session.get(&p.url) {
            sessions.entry(s.clone()).or_default().push(p);
        }
    }
    let people: Vec<TeamPerson> = people::people(ctx.cfg)
        .into_iter()
        .map(|p| {
            let mine: Vec<&Pr> = merged
                .iter()
                .filter(|(w, pr)| w.as_deref() == Some(p.id.as_str()) && !by_session.contains_key(&pr.url))
                .map(|(_, pr)| pr)
                .collect();
            TeamPerson {
                merged_count: mine.len() as u32,
                merged: mine.into_iter().take(5).cloned().map(Pr::listed).collect(),
                open_count: open
                    .iter()
                    .filter(|o| people::pr_author(ctx.cfg, o).as_deref() == Some(p.id.as_str()))
                    .count() as u32,
                id: p.id,
                name: p.name,
                logins: p.logins,
                is_self: p.is_self,
            }
        })
        .collect();
    let mut sessions_out = Vec::new();
    for (id, prs) in sessions {
        let name = r.session(&id)?.map(|s| session_label(&s)).unwrap_or_else(|| id.chars().take(8).collect());
        sessions_out.push(TeamSession {
            merged_count: prs.len() as u32,
            merged: prs.into_iter().take(5).cloned().map(Pr::listed).collect(),
            id,
            name,
        });
    }
    sessions_out.sort_by(|a, b| b.merged_count.cmp(&a.merged_count).then(a.name.cmp(&b.name)));
    let attributed: u32 =
        people.iter().map(|p| p.merged_count).sum::<u32>() + sessions_out.iter().map(|s| s.merged_count).sum::<u32>();
    let merged_count = merged.len() as u32;
    Ok(Team { at: ctx.now, days, merged_count, others_count: merged_count - attributed, people, sessions: sessions_out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weeks_end_with_this_one_and_slot_by_monday() {
        let now: Ts = "2026-11-07T12:00:00Z".parse().unwrap();
        let s = week_starts(now, 3);
        assert_eq!(
            s.iter().map(|t| t.to_string()).collect::<Vec<_>>(),
            ["2026-10-19T00:00:00.000Z", "2026-10-26T00:00:00.000Z", "2026-11-02T00:00:00.000Z"]
        );
        assert_eq!(slot(&s, "2026-11-02T00:00:00Z".parse().unwrap()), Some(2));
        assert_eq!(slot(&s, "2026-11-01T23:59:59Z".parse().unwrap()), Some(1));
        assert_eq!(slot(&s, "2026-10-18T23:00:00Z".parse().unwrap()), None);
        assert_eq!(slot(&s, "2026-11-09T00:00:00Z".parse().unwrap()), None);
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;

    /// Only QA verified → prod steps inside the window count; none leaves the date "ready".
    #[test]
    fn the_release_wait_counts_only_verified_to_prod_steps_in_the_window() {
        let t = |s: &str| -> Ts { s.parse().unwrap() };
        let mut changes = Changes::new();
        changes.insert(
            "ENG-1".into(),
            vec![
                (t("2026-11-20T08:00:00Z"), Stage::OnQa, Stage::QaVerified),
                (t("2026-11-20T16:00:00Z"), Stage::QaVerified, Stage::InProd),
            ],
        );
        changes.insert(
            "ENG-2".into(),
            vec![
                (t("2026-11-01T08:00:00Z"), Stage::OnQa, Stage::QaVerified),
                (t("2026-11-02T08:00:00Z"), Stage::QaVerified, Stage::InProd),
                (t("2026-11-21T08:00:00Z"), Stage::QaVerified, Stage::Building),
            ],
        );
        let (since, now) = (t("2026-11-16T00:00:00Z"), t("2026-11-25T00:00:00Z"));
        assert_eq!(release_hours(&changes, since, now), vec![8.0], "ENG-2's step was before the window");
        assert!(release_hours(&changes, t("2026-11-21T00:00:00Z"), now).is_empty());
    }
}
