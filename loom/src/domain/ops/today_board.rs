use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use super::{Ctx, home, msg, need_work, question};
use crate::clock::Ts;
use crate::contract::{AgentItemLink, AgentPart, SharedId};
use crate::domain::model::{CiState, Horizon, LimitStatus, Pr, PrState, Stage, Work, WorkState};
use crate::domain::{project, stage};
use crate::error::{Error, Result};
use crate::store::{EventQuery, PrQuery, Reader, RunQuery, Tx, WorkQuery};

const DATE: &[time::format_description::FormatItem<'static>] = format_description!("[year]-[month]-[day]");
const SNOOZE: &str = "today.snooze.";
const SHARED: &str = "board.link.";
/// The agent board's done list: the newest finished items.
const DONE_SHOWN: usize = 200;

#[derive(Debug, Serialize)]
pub struct TodayBoard {
    pub date: String,
    /// The reader is the owner, so the owner's decisions, asks and reviews are in. An agent's process (an app opened
    /// from an agent session, say) never sees them, and says so.
    pub owner: bool,
    pub decisions: Vec<OwnerDecision>,
    pub asks: Vec<msg::Message>,
    pub reviews: Vec<Pr>,
    pub blocked: Vec<Row>,
    pub today: Vec<Row>,
    pub in_progress: Vec<Row>,
    pub done_today: Vec<Row>,
    pub warnings: Vec<String>,
}

/// One item as Today and the agent board list it (CER-769): the item with its fact-derived stage, its PR and that
/// PR's CI, and who is on it.
#[derive(Debug, Serialize)]
pub struct Row {
    #[serde(flatten)]
    pub work: Work,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<RowPr>,
    /// The session running it now, else the person accountable for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
}

impl std::ops::Deref for Row {
    type Target = Work;

    fn deref(&self) -> &Work {
        &self.work
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct RowPr {
    pub repo: String,
    pub number: i64,
    pub url: String,
    pub state: PrState,
    pub ci: CiState,
}

/// Builds rows: the live sessions are read once, each item's PRs as it comes.
struct Rows {
    live: BTreeMap<String, String>,
}

impl Rows {
    fn new(r: &dyn Reader) -> Result<Self> {
        let mut live = BTreeMap::new();
        for run in r.runs(&RunQuery { states: super::live_states(), newest_first: true, ..Default::default() })? {
            if let (Some(work), Some(session)) = (run.work_id, run.session_id)
                && !live.contains_key(&work)
                && let Some(session) = r.session(&session)?
            {
                live.insert(work, msg::session_label(&session));
            }
        }
        Ok(Self { live })
    }

    fn row(&self, r: &dyn Reader, work: Work) -> Result<Row> {
        let prs = r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })?;
        let pr = prs
            .into_iter()
            .filter(|pr| pr.state != PrState::Closed)
            .max_by_key(|pr| (pr.state != PrState::Merged, pr.opened_at, pr.number))
            .map(|pr| RowPr { repo: pr.repo, number: pr.number, url: pr.url, state: pr.state, ci: pr.ci });
        let on = self.live.get(&work.id).cloned().or_else(|| work.accountable_id.clone());
        Ok(Row { work, pr, on })
    }
}

/// Which Today list an item belongs in, if any.
#[derive(Clone, Copy)]
enum Slot {
    Blocked,
    Today,
    InProgress,
    DoneToday,
}

#[derive(Debug, Serialize)]
pub struct OwnerDecision {
    #[serde(flatten)]
    pub row: home::DecisionRow,
    pub context: question::Brief,
}

impl TodayBoard {
    fn new(day: Date) -> Self {
        Self {
            date: day.to_string(),
            owner: false,
            decisions: vec![],
            asks: vec![],
            reviews: vec![],
            blocked: vec![],
            today: vec![],
            in_progress: vec![],
            done_today: vec![],
            warnings: vec![],
        }
    }

    fn slot(work: &Work, person: &str, touched: bool, day_start: Ts, now: Ts) -> Option<Slot> {
        if work.horizon != Horizon::Now || matches!(work.state, WorkState::Backlog | WorkState::Cancelled) {
            return None;
        }
        match work.state {
            WorkState::Done => work.state_since.is_some_and(|at| (day_start..=now).contains(&at)).then_some(Slot::DoneToday),
            _ if work.blocked => Some(Slot::Blocked),
            WorkState::InProgress | WorkState::InReview => Some(Slot::InProgress),
            _ if touched || work.accountable_id.as_deref() == Some(person) => Some(Slot::Today),
            _ => None,
        }
    }

    fn list(&mut self, slot: Slot) -> &mut Vec<Row> {
        match slot {
            Slot::Blocked => &mut self.blocked,
            Slot::Today => &mut self.today,
            Slot::InProgress => &mut self.in_progress,
            Slot::DoneToday => &mut self.done_today,
        }
    }
}

/// Today's day starts at `[today] utc_offset_minutes` when set, else at this computer's local midnight.
fn offset_minutes(configured: Option<i16>, at: Ts, local: impl Fn(i64) -> i16) -> i16 {
    configured.unwrap_or_else(|| local(at.unix_ms().div_euclid(1000)))
}

fn day_start(at: Ts, offset_minutes: i16) -> (Date, Ts) {
    let offset = i64::from(offset_minutes) * 60_000;
    let midnight = (at.unix_ms() + offset).div_euclid(86_400_000) * 86_400_000;
    let day = OffsetDateTime::from_unix_timestamp(midnight / 1000).expect("date in range").date();
    (day, Ts::from_unix_ms(midnight - offset))
}

pub fn read(r: &dyn Reader, ctx: &Ctx) -> Result<TodayBoard> {
    let offset = offset_minutes(ctx.cfg.today.utc_offset_minutes, ctx.now, crate::sys::local_offset_minutes);
    let (day, start) = day_start(ctx.now, offset);
    let mut board = TodayBoard::new(day);
    board.owner = ctx.is_human() && ctx.actor.id == ctx.cfg.me.id;
    if board.owner {
        let needs = home::needs_me(r, ctx)?;
        board.decisions = needs
            .decisions
            .into_iter()
            .map(|row| Ok(OwnerDecision { context: question::brief(r, &row.decision.id)?, row }))
            .collect::<Result<_>>()?;
        board.asks = needs.messages;
        board.reviews = needs.reviews;
    }
    let touched: BTreeSet<String> = r
        .events(&EventQuery { since: Some(start), until: Some(ctx.now), ..Default::default() })?
        .into_iter()
        .filter_map(|event| event.work_id)
        .collect();
    let snoozed: BTreeSet<String> = r
        .meta_prefix(SNOOZE)?
        .into_iter()
        .filter(|(_, date)| Date::parse(date, DATE).is_ok_and(|until| day < until))
        .filter_map(|(key, _)| key.strip_prefix(SNOOZE).map(str::to_owned))
        .collect();
    let rows = Rows::new(r)?;
    for work in r.works(&WorkQuery { horizons: vec![Horizon::Now], done_since: Some(start), ..Default::default() })? {
        if snoozed.contains(&work.id) {
            continue;
        }
        let touched = touched.contains(&work.id) || (start..=ctx.now).contains(&work.created_at);
        if let Some(slot) = TodayBoard::slot(&work, &ctx.actor.id, touched, start, ctx.now) {
            let row = rows.row(r, work)?;
            board.list(slot).push(row);
        }
    }
    // Too much in flight: the same limits `loom capacity` keeps (builders, the owner's review queue).
    for limit in super::capacity::compute(r, ctx)?.limits {
        let what = match limit.name.as_str() {
            "builders" => "builders running",
            "review.owner" => "reviews and approvals waiting on you",
            _ => continue,
        };
        if limit.status == LimitStatus::Full
            && let Some(max) = limit.limit
        {
            board.warnings.push(format!("{} {what}, limit {max}", limit.load));
        }
    }
    Ok(board)
}

/// The agent board (CER-769): items still being worked on, or with `done` the newest finished ones; newest first.
pub fn agent_board(r: &dyn Reader, done: bool) -> Result<Vec<Row>> {
    let states = if done {
        vec![WorkState::Done, WorkState::Cancelled]
    } else {
        vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview]
    };
    let mut works = r.works(&WorkQuery { states, ..Default::default() })?;
    works.sort_by(|a, b| (b.state_since.unwrap_or(b.created_at), &b.id).cmp(&(a.state_since.unwrap_or(a.created_at), &a.id)));
    if done {
        works.truncate(DONE_SHOWN);
    }
    let rows = Rows::new(r)?;
    works.into_iter().map(|work| rows.row(r, work)).collect()
}

pub fn snooze(tx: &mut dyn Tx, ctx: &Ctx, id: &str, until: &str) -> Result<Date> {
    ctx.as_owner("only the owner can snooze an item")?;
    let work = need_work(tx, id)?;
    let date = Date::parse(until, DATE).map_err(|_| Error::usage("use a date in YYYY-MM-DD form"))?;
    tx.set_meta(&format!("{SNOOZE}{}", work.id), &date.to_string())?;
    Ok(date)
}

pub fn link(tx: &mut dyn Tx, ctx: &Ctx, id: &str, shared: SharedId) -> Result<()> {
    ctx.as_owner("only the owner can link a local item to the shared board")?;
    let work = need_work(tx, id)?;
    tx.set_meta(&format!("{SHARED}{}", work.id), &shared.to_string())
}

pub fn linked_id(r: &dyn Reader, id: &str) -> Result<Option<SharedId>> {
    r.meta(&format!("{SHARED}{id}"))?.map(|id| id.parse()).transpose()
}

pub fn linked_parts(r: &dyn Reader, ctx: &Ctx, laptop: &str) -> Result<Vec<AgentPart>> {
    r.meta_prefix(SHARED)?
        .into_iter()
        .map(|(key, shared)| {
            let local_id = key[SHARED.len()..].to_owned();
            let stage = project::own_stage(r, ctx.cfg, &local_id, ctx.now)?;
            Ok(AgentPart {
                link: AgentItemLink { laptop: laptop.to_owned(), local_id, shared_id: shared.parse()? },
                stage,
            })
        })
        .collect()
}

pub fn rollup(parts: &[AgentPart]) -> (Stage, BTreeMap<Stage, usize>) {
    let stages: Vec<_> = parts.iter().map(|part| part.stage).collect();
    let mut counts = BTreeMap::new();
    for stage in &stages {
        *counts.entry(*stage).or_default() += 1;
    }
    (stage::rollup(Stage::Planned, &stages), counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CER-769 (UI round 1, finding 4): with no `[today]` offset set, the day starts at this computer's midnight.
    /// At 01:30 on 8 Dec in UTC+5:30, an item done at 15:30 on 7 Dec is not done today (UTC midnight said it was).
    #[test]
    fn the_day_starts_at_local_midnight_unless_configured() {
        let now: Ts = "2026-12-07T20:00:00Z".parse().unwrap();
        let done: Ts = "2026-12-07T10:00:00Z".parse().unwrap();
        let india = |_: i64| 330;
        assert_eq!(offset_minutes(Some(0), now, india), 0);
        let (day, start) = day_start(now, offset_minutes(None, now, india));
        assert_eq!((day.to_string().as_str(), start), ("2026-12-08", "2026-12-07T18:30:00Z".parse().unwrap()));
        assert!(!(start..=now).contains(&done));
        let sane = crate::sys::local_offset_minutes(now.unix_ms() / 1000);
        assert!((-12 * 60..=14 * 60).contains(&sane), "{sane}");
    }
}
