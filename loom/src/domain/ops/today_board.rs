use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use time::macros::format_description;
use time::{Date, OffsetDateTime};

use super::{Ctx, home, msg, need_work, question};
use crate::clock::Ts;
use crate::contract::{AgentItemLink, AgentPart, SharedId};
use crate::domain::model::{ExecState, Horizon, Pr, RunKind, Stage, Work, WorkState};
use crate::domain::{project, stage};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, RunQuery, Tx, WorkQuery};

const DATE: &[time::format_description::FormatItem<'static>] = format_description!("[year]-[month]-[day]");
const SNOOZE: &str = "today.snooze.";
const SHARED: &str = "board.link.";

#[derive(Debug, Serialize)]
pub struct TodayBoard {
    pub date: String,
    pub decisions: Vec<OwnerDecision>,
    pub asks: Vec<msg::Message>,
    pub reviews: Vec<Pr>,
    pub blocked: Vec<Work>,
    pub today: Vec<Work>,
    pub in_progress: Vec<Work>,
    pub done_today: Vec<Work>,
    pub warnings: Vec<String>,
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

    fn add(&mut self, work: Work, person: &str, touched: bool, day_start: Ts, now: Ts) {
        if work.horizon != Horizon::Now || matches!(work.state, WorkState::Backlog | WorkState::Cancelled) {
            return;
        }
        match work.state {
            WorkState::Done => {
                if work.state_since.is_some_and(|at| (day_start..=now).contains(&at)) {
                    self.done_today.push(work);
                }
            }
            _ if work.blocked => self.blocked.push(work),
            WorkState::InProgress | WorkState::InReview => self.in_progress.push(work),
            _ if touched || work.accountable_id.as_deref() == Some(person) => self.today.push(work),
            _ => (),
        }
    }
}

fn day_start(at: Ts, offset_minutes: i16) -> (Date, Ts) {
    let offset = i64::from(offset_minutes) * 60_000;
    let midnight = (at.unix_ms() + offset).div_euclid(86_400_000) * 86_400_000;
    let day = OffsetDateTime::from_unix_timestamp(midnight / 1000).expect("date in range").date();
    (day, Ts::from_unix_ms(midnight - offset))
}

pub fn read(r: &dyn Reader, ctx: &Ctx) -> Result<TodayBoard> {
    let (day, start) = day_start(ctx.now, ctx.cfg.today.utc_offset_minutes);
    let mut board = TodayBoard::new(day);
    if ctx.is_human() && ctx.actor.id == ctx.cfg.me.id {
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
    for work in r.works(&WorkQuery { horizons: vec![Horizon::Now], done_since: Some(start), ..Default::default() })? {
        if !snoozed.contains(&work.id) {
            let touched = touched.contains(&work.id) || (start..=ctx.now).contains(&work.created_at);
            board.add(work, &ctx.actor.id, touched, start, ctx.now);
        }
    }
    let agents = r.runs(&RunQuery { states: vec![ExecState::Running], ..Default::default() })?
        .into_iter()
        .filter(|run| run.kind != RunKind::Session)
        .count();
    let reviews = board.reviews.len();
    let limits = &ctx.cfg.today;
    if agents > limits.running_agents {
        board.warnings.push(format!("{agents} agents running, limit {}", limits.running_agents));
    }
    if reviews > limits.waiting_reviews {
        board.warnings.push(format!("{reviews} PRs waiting for review, limit {}", limits.waiting_reviews));
    }
    Ok(board)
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
