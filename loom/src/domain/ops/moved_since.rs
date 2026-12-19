//! What moved since the owner last looked, and what is stuck and why: Work's "since you looked". A move is read by
//! the same rule as Moved today. Only an item someone is on can be stuck, and only for a reason it states with how
//! long it has held.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Ctx;
use super::moved_today::{self, Moved};
use super::timeline::Tone;
use crate::clock::{self, DAY_MS, HOUR_MS, Ts};
use crate::domain::event::ty;
use crate::domain::model::{BlockReason, CiState, Pr, PrState, Stage, Work, WorkState};
use crate::error::Result;
use crate::store::{PrQuery, Reader, WorkQuery};

/// CI failing this long on an item's open PR makes it stuck.
const FAILING_MS: i64 = 2 * HOUR_MS;
/// An item being built with no commit or message this long is stuck.
const SILENT_MS: i64 = DAY_MS;
/// What says someone is working on an item: a commit, a push, a commit GitHub saw, or a message about it.
const SIGNS: &[&str] = &[ty::GIT_COMMIT, ty::GIT_PUSH, ty::COMMIT_SEEN, ty::MSG_SENT];
const OPEN: &[WorkState] = &[WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview];
/// The items someone is on: only these can be stuck. Planned work nobody holds is waiting its turn.
const ACTIVE: &[WorkState] = &[WorkState::InProgress, WorkState::InReview];

/// `work.since`: the open items that moved after `since`, newest first, and the items someone is on that are stuck.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct SinceLooked {
    pub since: Ts,
    pub moved: Vec<Change>,
    pub stuck: Vec<Stuck>,
}

/// An item's newest move, in one line: "PR opened · 2h".
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub at: Ts,
    pub tone: Tone,
    pub line: String,
}

/// An item that is stuck, why, and since when: "CI red on #728 for 3h".
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Stuck {
    pub id: String,
    pub reason: Reason,
    /// The stuck item it waits on, for `waiting_on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// When the reason began to hold: the first failed check, the last commit or message, or, for `waiting_on`, the
    /// later of when what it waits on became stuck (its reason held long enough to count) and when this item entered
    /// its step.
    pub since: Ts,
    /// `bad` once the reason has held longer than `RED_AFTER_MS`, else `plain`: loom decides, the apps colour by it.
    pub tone: Tone,
    pub line: String,
}

/// A stuck line turns bad once its reason has held this long.
pub const RED_AFTER_MS: i64 = 3 * DAY_MS;

impl Stuck {
    /// `what` is the reason in words; the line adds how long it has held: "CI red on #728 for 3h".
    fn new(work: &Work, reason: Reason, on: Option<&str>, since: Ts, now: Ts, what: &str) -> Self {
        let held = now.unix_ms() - since.unix_ms();
        Self {
            id: work.id.clone(),
            reason,
            on: on.map(str::to_owned),
            since,
            tone: if held > RED_AFTER_MS { Tone::Bad } else { Tone::Plain },
            line: format!("{what} for {}", clock::span(held)),
        }
    }

    /// When the item became stuck: its reason held long enough to count (CI red two hours, no sign for a day), or, when
    /// it waits on a stuck item, when its wait began. An item waiting on it is stuck from then, not from `since`.
    fn stuck_at(&self) -> Ts {
        let after = match self.reason {
            Reason::ChecksFailing => FAILING_MS,
            Reason::Silent => SILENT_MS,
            Reason::WaitingOn => 0,
        };
        Ts::from_unix_ms(self.since.unix_ms() + after)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Its open PR's CI has been red for over two hours.
    ChecksFailing,
    /// Being built, with no commit or message for over a day.
    Silent,
    /// It waits on an item that is stuck.
    WaitingOn,
}

pub fn read(r: &dyn Reader, ctx: &Ctx, since: Ts) -> Result<SinceLooked> {
    let open = r.works(&WorkQuery { states: OPEN.to_vec(), ..Default::default() })?;
    let ids: Vec<String> = open.iter().map(|work| work.id.clone()).collect();
    let is_open: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    let moved = moved_today::moved(&moved_today::newest_lines(r, ctx, since, Some(&ids))?, since)
        .into_iter()
        .filter(|change| is_open.contains(change.work.as_str()))
        .map(|change| Change::of(change, ctx.now))
        .collect();
    let active: Vec<&Work> = open.iter().filter(|work| ACTIVE.contains(&work.state)).collect();
    let red = red_since(&r.prs(&PrQuery { states: vec![PrState::Open], ..Default::default() })?);
    let quiet = quiet_since(r, &active, ctx.now)?;
    Ok(SinceLooked { since, moved, stuck: stuck(&active, &red, &quiet, ctx.now) })
}

impl Change {
    fn of(moved: Moved, now: Ts) -> Self {
        let line = format!("{} · {}", moved.what, clock::span(now.unix_ms() - moved.at.unix_ms()));
        Self { id: moved.work, at: moved.at, tone: moved.tone, line }
    }
}

/// A PR whose checks are red on its current head, and since when.
#[derive(Clone, Copy)]
struct Red {
    at: Ts,
    number: i64,
}

/// Each item's open PR that went red first on its current head.
fn red_since(prs: &[Pr]) -> BTreeMap<String, Red> {
    let mut red: BTreeMap<String, Red> = BTreeMap::new();
    for pr in prs.iter().filter(|pr| pr.ci == CiState::Failure) {
        let Some(at) = went_red(&pr.checks) else { continue };
        let this = Red { at, number: pr.number };
        for work in pr.work_id.iter().chain(&pr.also_work) {
            red.entry(work.clone())
                .and_modify(|kept| {
                    if at < kept.at {
                        *kept = this
                    }
                })
                .or_insert(this);
        }
    }
    red
}

/// When a head's checks went red: the first failed check to finish (a status, which has no finish, when it was
/// set). With no failed check dated, the newest check to finish or start; with no time at all, none.
fn went_red(checks: &Value) -> Option<Ts> {
    let checks = checks.as_array()?;
    let at = |check: &Value, key: &str| check.get(key)?.as_str()?.parse::<Ts>().ok();
    let finished = |check: &Value| at(check, "completed_at").or_else(|| at(check, "started_at"));
    let failed = checks.iter().filter(|check| failed(check)).filter_map(finished).min();
    failed.or_else(|| checks.iter().filter_map(finished).max())
}

/// A finished check that did not pass: any conclusion but success, neutral or skipped.
fn failed(check: &Value) -> bool {
    check.get("conclusion").and_then(Value::as_str).is_some_and(|c| !matches!(c, "success" | "neutral" | "skipped"))
}

/// The items built for over a day with no commit, push or message about them in the last day, and since when each
/// has been quiet: its newest sign, or when building began if that came later. Only those built a day are read, each
/// by its newest sign alone.
fn quiet_since(r: &dyn Reader, active: &[&Work], now: Ts) -> Result<BTreeMap<String, Ts>> {
    let day_ago = Ts::from_unix_ms(now.unix_ms() - SILENT_MS);
    let mut quiet = BTreeMap::new();
    for work in active.iter().filter(|work| work.stage == Stage::Building) {
        let Some(building) = work.stage_since.filter(|at| *at <= day_ago) else { continue };
        let sign = r.newest_at(&work.id, SIGNS)?;
        if sign.is_none_or(|at| at < day_ago) {
            quiet.insert(work.id.clone(), sign.map_or(building, |at| at.max(building)));
        }
    }
    Ok(quiet)
}

/// The items someone is on that are stuck: CI red over two hours, built over a day with no commit or message, or
/// waiting on an item stuck itself. The first reason that holds is the one given.
fn stuck(active: &[&Work], red: &BTreeMap<String, Red>, quiet: &BTreeMap<String, Ts>, now: Ts) -> Vec<Stuck> {
    let mut stuck: Vec<Stuck> = active.iter().filter_map(|work| direct(work, red, quiet, now)).collect();
    let mut found: BTreeMap<String, Ts> = stuck.iter().map(|item| (item.id.clone(), item.stuck_at())).collect();
    loop {
        let waiting: Vec<Stuck> = active
            .iter()
            .filter(|work| !found.contains_key(&work.id))
            .filter_map(|work| {
                let (on, since) = waits_on(work).find_map(|dep| Some((dep, *found.get(dep)?)))?;
                let since = work.stage_since.map_or(since, |entered| entered.max(since));
                Some(Stuck::new(work, Reason::WaitingOn, Some(on), since, now, &format!("Waiting on {on}, stuck")))
            })
            .collect();
        if waiting.is_empty() {
            return stuck;
        }
        found.extend(waiting.iter().map(|item| (item.id.clone(), item.stuck_at())));
        stuck.extend(waiting);
    }
}

/// A reason of the item's own to be stuck, worded with how long it has held.
fn direct(work: &Work, red: &BTreeMap<String, Red>, quiet: &BTreeMap<String, Ts>, now: Ts) -> Option<Stuck> {
    if let Some(red) = red.get(&work.id).filter(|red| now.unix_ms() - red.at.unix_ms() > FAILING_MS) {
        return Some(Stuck::new(work, Reason::ChecksFailing, None, red.at, now, &format!("CI red on #{}", red.number)));
    }
    let since = *quiet.get(&work.id)?;
    Some(Stuck::new(work, Reason::Silent, None, since, now, "No commit or message"))
}

/// The open items this one waits on.
fn waits_on(work: &Work) -> impl Iterator<Item = &str> {
    work.blocked_reasons.iter().filter_map(|reason| match reason {
        BlockReason::Dep { work_id, .. } => Some(work_id.as_str()),
        _ => None,
    })
}
