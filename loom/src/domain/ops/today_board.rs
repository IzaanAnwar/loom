use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use super::doing::{Ask, Doing, Health, Place};
use super::{Ctx, epic_rows, home, msg, need_work, question};
use crate::clock::{DAY_MS, Ts};
use crate::contract::{AgentItemLink, AgentPart, DecisionRow, SharedId};
use crate::domain::model::{CiState, Horizon, LimitStatus, Pr, PrState, Stage, Work, WorkState};
use crate::domain::{project, stage};
use crate::error::{Error, Result};
use crate::store::{EventQuery, PrQuery, Reader, Tx, WorkQuery};

const DATE: &[time::format_description::FormatItem<'static>] = format_description!("[year]-[month]-[day]");
const SNOOZE: &str = "today.snooze.";
const SHARED: &str = "board.link.";
/// The hub URL a link was made on, beside each link.
const SHARED_HUB: &str = "board.link_hub.";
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
    /// The owner's answers no session has read yet.
    pub not_picked_up: Vec<DecisionRow>,
}

/// One item as Today and the agent board list it: the item with its fact-derived stage, its PR and that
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
    /// The item as people call it.
    pub short: String,
    /// Where it sits; nothing for a planned or finished item.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// The open ask on it: the owner's reading only.
    #[serde(flatten)]
    pub ask: Option<Ask>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<Health>,
    /// When it finished (`finished_at`); null while it has not.
    pub finished_at: Option<Ts>,
    /// Started, with no session on it and nothing moved for `STALE_FOR`: Work's Stale list, for triage.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// Snoozed (`work snooze`): out of Today and the Stale list until this day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<String>,
}

/// How long a started item may sit with no session and no change before it counts as stale.
pub const STALE_FOR: std::time::Duration = super::digest::STALE_OWNED;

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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub url: String,
    pub state: PrState,
    pub ci: CiState,
}

/// One row: what is going on is read once for all of them, each item's PRs as it comes.
fn row(r: &dyn Reader, ctx: &Ctx, doing: &Doing, work: Work) -> Result<Row> {
    let prs = r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })?;
    let pr = prs
        .into_iter()
        .filter(|pr| pr.state != PrState::Closed)
        .max_by_key(|pr| (pr.state != PrState::Merged, pr.opened_at, pr.number));
    let health = doing.health(&work.id).cloned();
    Ok(Row {
        finished_at: finished_at(&work),
        short: epic_rows::short_name(&work.title),
        place: doing.place(&work, pr.as_ref(), ctx.now),
        ask: doing.ask(&work.id).cloned(),
        on: health.as_ref().map(|h| h.session.clone()).or_else(|| work.accountable_id.clone()),
        health,
        pr: pr.map(|pr| RowPr {
            repo: pr.repo,
            number: pr.number,
            title: pr.title,
            url: pr.url,
            state: pr.state,
            ci: pr.ci,
        }),
        work,
        stale: false,
        snoozed_until: None,
    })
}

/// The days items are snoozed until, for those still snoozed today.
fn snoozed(r: &dyn Reader, day: Date) -> Result<BTreeMap<String, Date>> {
    Ok(r.meta_prefix(SNOOZE)?
        .into_iter()
        .filter_map(|(key, date)| Some((key.strip_prefix(SNOOZE)?.to_owned(), Date::parse(&date, DATE).ok()?)))
        .filter(|(_, until)| day < *until)
        .collect())
}

/// Whether a row is stale at `now`: open and started, no session on it, and its stage and state unchanged for
/// `STALE_FOR`.
pub fn is_stale(row: &Row, now: Ts) -> bool {
    let open = !matches!(row.work.state, WorkState::Done | WorkState::Cancelled);
    let last = [row.work.stage_since, row.work.state_since].into_iter().flatten().max().unwrap_or(row.work.created_at);
    open && row.place.is_some() && row.health.is_none() && now.secs_since(last) >= STALE_FOR.as_secs() as i64
}

/// When an item finished: when it became done, else when its stage shipped (verified on QA or in prod, as Home's
/// shipped list counts it); nothing while it has done neither.
pub fn finished_at(work: &Work) -> Option<Ts> {
    if work.state == WorkState::Done {
        work.state_since
    } else if work.stage.is_shipped() {
        work.stage_since
    } else {
        None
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
            not_picked_up: vec![],
        }
    }

    fn slot(work: &Work, person: &str, touched: bool, day_start: Ts, now: Ts) -> Option<Slot> {
        if work.horizon != Horizon::Now || matches!(work.state, WorkState::Backlog | WorkState::Cancelled) {
            return None;
        }
        match work.state {
            WorkState::Done => {
                work.state_since.is_some_and(|at| (day_start..=now).contains(&at)).then_some(Slot::DoneToday)
            }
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

/// The local calendar day `at` falls in, and the instant it began. `offset_at` gives minutes east of UTC at an
/// instant; it is read again at the day's start, so a daylight-saving change since midnight moves the start with it.
pub(super) fn day_start(at: Ts, offset_at: impl Fn(Ts) -> i16) -> (Date, Ts) {
    let east = |t: Ts| i64::from(offset_at(t)) * 60_000;
    let midnight = (at.unix_ms() + east(at)).div_euclid(DAY_MS) * DAY_MS;
    let day = OffsetDateTime::from_unix_timestamp(midnight / 1000).expect("date in range").date();
    let guess = Ts::from_unix_ms(midnight - east(at));
    (day, Ts::from_unix_ms(midnight - east(guess)))
}

/// The moment today began, as Today counts days.
pub fn today_start(ctx: &Ctx) -> Ts {
    day_start(ctx.now, offset_at(ctx.cfg.today.utc_offset_minutes)).1
}

/// Today's day starts at `[today] utc_offset_minutes` when set, else at this computer's local midnight.
fn offset_at(configured: Option<i16>) -> impl Fn(Ts) -> i16 {
    move |t: Ts| configured.unwrap_or_else(|| crate::sys::local_offset_minutes(t.unix_ms().div_euclid(1000)))
}

/// Whether the reader is the owner, who alone sees what waits on the owner.
pub fn reads_as_owner(ctx: &Ctx) -> bool {
    ctx.is_human() && ctx.actor.id == ctx.cfg.me.id
}

pub fn read(r: &dyn Reader, ctx: &Ctx) -> Result<TodayBoard> {
    read_with(r, ctx, &Doing::read(r, ctx, reads_as_owner(ctx))?)
}

/// Today from what is going on now, read once by the caller and shared with what else it shows in the same answer.
pub fn read_with(r: &dyn Reader, ctx: &Ctx, doing: &Doing) -> Result<TodayBoard> {
    let (day, start) = day_start(ctx.now, offset_at(ctx.cfg.today.utc_offset_minutes));
    let mut board = TodayBoard::new(day);
    board.owner = reads_as_owner(ctx);
    if board.owner {
        let needs = home::needs_me(r, ctx)?;
        board.decisions = needs
            .decisions
            .into_iter()
            .map(|row| Ok(OwnerDecision { context: question::brief(r, &row.decision.id)?, row }))
            .collect::<Result<_>>()?;
        board.asks = needs.messages;
        board.reviews = needs.reviews;
        board.not_picked_up = super::carry::not_picked_up(r)?
            .into_iter()
            .map(|d| super::decide::answered_row(r, &ctx.cfg.me.id, d))
            .collect::<Result<_>>()?;
    }
    let touched: BTreeSet<String> = r
        .events(&EventQuery { since: Some(start), until: Some(ctx.now), ..Default::default() })?
        .into_iter()
        .filter_map(|event| event.work_id)
        .collect();
    let snoozed = snoozed(r, day)?;
    for work in r.works(&WorkQuery { horizons: vec![Horizon::Now], done_since: Some(start), ..Default::default() })? {
        if snoozed.contains_key(&work.id) {
            continue;
        }
        let touched = touched.contains(&work.id) || (start..=ctx.now).contains(&work.created_at);
        if let Some(slot) = TodayBoard::slot(&work, &ctx.actor.id, touched, start, ctx.now) {
            let row = row(r, ctx, doing, work)?;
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

/// Which of the agent board's items to list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentFilter {
    /// Still being worked on.
    Open,
    /// The newest finished.
    Done,
}

/// The agent board's items, newest first.
pub fn agent_board(r: &dyn Reader, ctx: &Ctx, doing: &Doing, filter: AgentFilter) -> Result<Vec<Row>> {
    let states = match filter {
        AgentFilter::Done => vec![WorkState::Done, WorkState::Cancelled],
        AgentFilter::Open => vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview],
    };
    let mut works = r.works(&WorkQuery { states, ..Default::default() })?;
    works.sort_by(|a, b| {
        (b.state_since.unwrap_or(b.created_at), &b.id).cmp(&(a.state_since.unwrap_or(a.created_at), &a.id))
    });
    if filter == AgentFilter::Done {
        works.truncate(DONE_SHOWN);
    }
    let snoozed = snoozed(r, day_start(ctx.now, offset_at(ctx.cfg.today.utc_offset_minutes)).0)?;
    let mut rows = Vec::with_capacity(works.len());
    for work in works {
        let mut row = row(r, ctx, doing, work)?;
        row.snoozed_until = snoozed.get(&row.work.id).map(Date::to_string);
        row.stale = row.snoozed_until.is_none() && is_stale(&row, ctx.now);
        rows.push(row);
    }
    Ok(rows)
}

pub fn snooze(tx: &mut dyn Tx, ctx: &Ctx, id: &str, until: &str) -> Result<Date> {
    ctx.as_owner("only the owner can snooze an item")?;
    let work = need_work(tx, id)?;
    let date = Date::parse(until, DATE).map_err(|_| Error::usage("use a date in YYYY-MM-DD form"))?;
    let today = day_start(ctx.now, offset_at(ctx.cfg.today.utc_offset_minutes)).0;
    if date <= today {
        return Err(Error::usage(format!("snooze until a day after today ({today}), not {date}")));
    }
    tx.set_meta(&format!("{SNOOZE}{}", work.id), &date.to_string())?;
    Ok(date)
}

pub fn link(tx: &mut dyn Tx, ctx: &Ctx, id: &str, shared: SharedId) -> Result<()> {
    ctx.as_owner("only the owner can link a local item to the shared board")?;
    let work = need_work(tx, id)?;
    let hub = crate::link::linked(&*tx)?.ok_or_else(|| {
        Error::usage("a shared item is a hub's: link this laptop with `loom link join <hub url>` first")
    })?;
    tx.set_meta(&format!("{SHARED}{}", work.id), &shared.to_string())?;
    tx.set_meta(&format!("{SHARED_HUB}{}", work.id), &hub.url)
}

/// Gives every link that names no hub the hub `url`, the one the laptop is linked to while it is still linked
/// there: called as the laptop relinks or leaves, so a link from before hubs were kept stays that hub's.
pub fn scope_links(tx: &mut dyn Tx, url: &str) -> Result<()> {
    for (key, _) in tx.meta_prefix(SHARED)? {
        let local = &key[SHARED.len()..];
        if tx.meta(&format!("{SHARED_HUB}{local}"))?.is_none() {
            tx.set_meta(&format!("{SHARED_HUB}{local}"), url)?;
        }
    }
    Ok(())
}

/// Whether `local`'s link is to the hub this laptop is linked to now: a shared id is one hub's, so a laptop linked
/// to another hub later never sends it there. A link whose hub can't be told goes nowhere.
fn on_this_hub(r: &dyn Reader, local: &str) -> Result<bool> {
    let Some(made) = r.meta(&format!("{SHARED_HUB}{local}"))? else { return Ok(false) };
    Ok(crate::link::linked(r)?.is_some_and(|hub| hub.url == made))
}

/// The shared item `id` carries out on the hub this laptop is linked to now.
pub fn linked_id(r: &dyn Reader, id: &str) -> Result<Option<SharedId>> {
    if !on_this_hub(r, id)? {
        return Ok(None);
    }
    r.meta(&format!("{SHARED}{id}"))?.map(|id| id.parse()).transpose()
}

/// The local items linked to shared items on the hub this laptop is linked to now.
pub fn linked_parts(r: &dyn Reader, ctx: &Ctx, laptop: &str) -> Result<Vec<AgentPart>> {
    let labels = crate::domain::item_key::Labels::load(r)?;
    let mut parts = Vec::new();
    for (key, shared) in r.meta_prefix(SHARED)? {
        let local_id = key[SHARED.len()..].to_owned();
        if !on_this_hub(r, &local_id)? {
            continue;
        }
        let stage = project::own_stage(r, ctx.cfg, &local_id, ctx.now)?;
        parts.push(AgentPart {
            link: AgentItemLink {
                laptop: laptop.to_owned(),
                label: Some(labels.show(&local_id).to_owned()).filter(|l| *l != local_id),
                local_id,
                shared_id: shared.parse()?,
            },
            stage,
        });
    }
    Ok(parts)
}

/// A local item that carries out a shared item (`shared.links`): its stage, its PRs with their CI and review, the
/// evidence recorded for it and its handoff note. Read on this laptop only.
#[derive(Debug, Serialize)]
pub struct LinkedWork {
    pub id: String,
    pub title: String,
    pub stage: Stage,
    pub prs: Vec<Pr>,
    pub evidence: Vec<crate::domain::model::Evidence>,
    pub handoff: Option<super::handoff::Handoff>,
}

/// The local items linked to `shared`, by id.
pub fn links(r: &dyn Reader, shared: SharedId) -> Result<Vec<LinkedWork>> {
    let wanted = shared.to_string();
    let mut out = Vec::new();
    for (key, linked) in r.meta_prefix(SHARED)? {
        if linked != wanted {
            continue;
        }
        let Some(work) = r.work(&key[SHARED.len()..])? else { continue };
        out.push(LinkedWork {
            prs: r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })?,
            evidence: r.evidence(&work.id)?,
            handoff: super::handoff::get(r, &work.id)?,
            id: work.id,
            title: work.title,
            stage: work.stage,
        });
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// `agent.order`: puts a local item in a plan lane, before `before` or at the lane's end, by giving it a rank
/// between its new neighbours'. Lanes whose items have no rank yet are numbered first. Never touches a stage.
pub fn order(tx: &mut dyn Tx, ctx: &Ctx, id: &str, before: Option<&str>, horizon: Horizon) -> Result<Work> {
    let work = need_work(tx, id)?;
    let before = before.map(|b| Ok::<_, Error>(tx.resolve_work_id(b)?.unwrap_or_else(|| b.to_string()))).transpose()?;
    if before.as_deref() == Some(work.id.as_str()) {
        return Ok(work);
    }
    let (id, before) = (work.id.as_str(), before.as_deref());
    let mut lane: Vec<Work> = tx
        .works(&WorkQuery { horizons: vec![horizon], ..Default::default() })?
        .into_iter()
        .filter(|work| work.id != id && !matches!(work.state, WorkState::Done | WorkState::Cancelled))
        .collect();
    lane.sort_by(|a, b| {
        let rank = |w: &Work| w.plan_rank.unwrap_or(f64::INFINITY);
        rank(a)
            .total_cmp(&rank(b))
            .then(a.priority.cmp(&b.priority))
            .then(a.created_at.cmp(&b.created_at))
            .then(a.id.cmp(&b.id))
    });
    let index = match before {
        Some(before) => lane
            .iter()
            .position(|work| work.id == before)
            .ok_or_else(|| Error::usage("drop next to an item in the same plan lane"))?,
        None => lane.len(),
    };
    // Every item up to the drop point needs a rank for a midpoint to mean anything; give the unranked ones theirs.
    let reach = (index + 1).min(lane.len());
    if lane[..reach].iter().any(|work| work.plan_rank.is_none()) {
        for (n, work) in lane.iter_mut().enumerate() {
            let rank = n as f64 + 1.0;
            if work.plan_rank != Some(rank) {
                *work = super::plan::plan(tx, ctx, &work.id, horizon, Some(rank))?;
            }
        }
    }
    let prev = index.checked_sub(1).and_then(|n| lane[n].plan_rank);
    let next = lane.get(index).and_then(|work| work.plan_rank);
    let rank = match (prev, next) {
        (Some(prev), Some(next)) => (prev + next) / 2.0,
        (None, Some(next)) => next - 1.0,
        (Some(prev), None) => prev + 1.0,
        (None, None) => 1.0,
    };
    super::plan::plan(tx, ctx, id, horizon, Some(rank))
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

    /// Done is finished when it became done; a shipped stage when it shipped, done or not; anything else not yet.
    #[test]
    fn an_item_finished_when_it_became_done_or_shipped() {
        let base: Work = serde_json::from_str(include_str!("../../../fixtures/cli/work.json")).unwrap();
        let (state_at, stage_at): (Ts, Ts) =
            ("2026-12-10T09:00:00Z".parse().unwrap(), "2026-12-09T09:00:00Z".parse().unwrap());
        let table = [
            (WorkState::Done, Stage::InProd, Some(state_at)),
            (WorkState::Done, Stage::Merged, Some(state_at)),
            (WorkState::InReview, Stage::InProd, Some(stage_at)),
            (WorkState::InReview, Stage::QaVerified, Some(stage_at)),
            (WorkState::InReview, Stage::OnQa, None),
            (WorkState::InProgress, Stage::Building, None),
            (WorkState::Cancelled, Stage::Cancelled, None),
        ];
        for (state, stage, want) in table {
            let work = Work { state, stage, state_since: Some(state_at), stage_since: Some(stage_at), ..base.clone() };
            assert_eq!(finished_at(&work), want, "{state:?} {stage:?}");
        }
    }

    /// With no `[today]` offset set, the day starts at this computer's midnight. At 01:30 on 8 Dec in UTC+5:30, an
    /// item done at 15:30 on 7 Dec is not done today (UTC midnight said it was).
    #[test]
    fn the_day_starts_at_local_midnight_unless_configured() {
        let now: Ts = "2026-12-07T20:00:00Z".parse().unwrap();
        let done: Ts = "2026-12-07T10:00:00Z".parse().unwrap();
        let (day, start) = day_start(now, |_| 330);
        assert_eq!((day.to_string().as_str(), start), ("2026-12-08", "2026-12-07T18:30:00Z".parse().unwrap()));
        assert!(!(start..=now).contains(&done));
        assert_eq!(offset_at(Some(0))(now), 0, "a configured offset wins");
        let sane = crate::sys::local_offset_minutes(now.unix_ms() / 1000);
        assert!((-12 * 60..=14 * 60).contains(&sane), "{sane}");
    }

    /// On the day clocks move, the day starts at the midnight before the change: New York went from UTC-5 to UTC-4
    /// at 07:00Z on 8 March 2026, so at noon its day began at 05:00Z, not 04:00Z.
    #[test]
    fn the_day_start_follows_daylight_saving() {
        let change: Ts = "2026-03-08T07:00:00Z".parse().unwrap();
        let new_york = |t: Ts| if t < change { -300 } else { -240 };
        let noon: Ts = "2026-03-08T16:00:00Z".parse().unwrap();
        let (day, start) = day_start(noon, new_york);
        assert_eq!((day.to_string().as_str(), start), ("2026-03-08", "2026-03-08T05:00:00Z".parse().unwrap()));
        let back: Ts = "2026-11-01T06:00:00Z".parse().unwrap();
        let fall = |t: Ts| if t < back { -240 } else { -300 };
        let (day, start) = day_start("2026-11-01T17:00:00Z".parse().unwrap(), fall);
        assert_eq!((day.to_string().as_str(), start), ("2026-11-01", "2026-11-01T04:00:00Z".parse().unwrap()));
    }
}
