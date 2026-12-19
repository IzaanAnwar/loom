//! What moved since the owner last looked, and what is stuck and why: Work's "since you looked". A move is read by
//! the same rule as Moved today; an item is stuck only for a reason it states.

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

/// `work.since`: the open items that moved after `since`, newest first, and the open items that are stuck.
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

/// An item that is stuck, and why: "CI failing for 3h".
#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Stuck {
    pub id: String,
    pub reason: Reason,
    /// The stuck item it waits on, for `waiting_on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    pub line: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Its open PR's CI has failed for over two hours.
    ChecksFailing,
    /// Being built, with no commit or message for a day.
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
    let failing = failing_since(&r.prs(&PrQuery { states: vec![PrState::Open], ..Default::default() })?);
    let silent = silent(r, &open, ctx.now)?;
    Ok(SinceLooked { since, moved, stuck: stuck(&open, &failing, &silent, ctx.now) })
}

impl Change {
    fn of(moved: Moved, now: Ts) -> Self {
        let line = format!("{} · {}", moved.what, clock::span(now.unix_ms() - moved.at.unix_ms()));
        Self { id: moved.work, at: moved.at, tone: moved.tone, line }
    }
}

/// When each item's open PR went red on its current head. An item on several failing PRs keeps the earliest.
fn failing_since(prs: &[Pr]) -> BTreeMap<String, Ts> {
    let mut failing = BTreeMap::new();
    for pr in prs.iter().filter(|pr| pr.ci == CiState::Failure) {
        let Some(at) = went_red(&pr.checks) else { continue };
        for work in pr.work_id.iter().chain(&pr.also_work) {
            failing.entry(work.clone()).and_modify(|kept: &mut Ts| *kept = (*kept).min(at)).or_insert(at);
        }
    }
    failing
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

/// The items being built for a day or more with no commit, push or message about them in the last day. Only those
/// built a day are read, each by its newest sign alone.
fn silent(r: &dyn Reader, open: &[Work], now: Ts) -> Result<BTreeSet<String>> {
    let day_ago = Ts::from_unix_ms(now.unix_ms() - SILENT_MS);
    let mut silent = BTreeSet::new();
    let built_a_day =
        open.iter().filter(|work| work.stage == Stage::Building && work.stage_since.is_some_and(|at| at <= day_ago));
    for work in built_a_day {
        if r.newest_at(&work.id, SIGNS)?.is_none_or(|at| at < day_ago) {
            silent.insert(work.id.clone());
        }
    }
    Ok(silent)
}

/// The open items that are stuck: CI failing over two hours, built a day with no commit or message, or waiting on
/// an item stuck itself. The first reason that holds is the one given.
fn stuck(open: &[Work], failing: &BTreeMap<String, Ts>, silent: &BTreeSet<String>, now: Ts) -> Vec<Stuck> {
    let mut stuck: Vec<Stuck> = open.iter().filter_map(|work| direct(work, failing, silent, now)).collect();
    let mut found: BTreeSet<String> = stuck.iter().map(|item| item.id.clone()).collect();
    loop {
        let waiting: Vec<Stuck> = open
            .iter()
            .filter(|work| !found.contains(&work.id))
            .filter_map(|work| {
                let on = waits_on(work).find(|dep| found.contains(*dep))?;
                Some(Stuck {
                    id: work.id.clone(),
                    reason: Reason::WaitingOn,
                    line: format!("Waiting on {on}, which is stuck"),
                    on: Some(on.to_owned()),
                })
            })
            .collect();
        if waiting.is_empty() {
            return stuck;
        }
        found.extend(waiting.iter().map(|item| item.id.clone()));
        stuck.extend(waiting);
    }
}

/// A reason of the item's own to be stuck.
fn direct(work: &Work, failing: &BTreeMap<String, Ts>, silent: &BTreeSet<String>, now: Ts) -> Option<Stuck> {
    let stuck = |reason, line| Some(Stuck { id: work.id.clone(), reason, on: None, line });
    if let Some(at) = failing.get(&work.id).filter(|at| now.unix_ms() - at.unix_ms() > FAILING_MS) {
        return stuck(Reason::ChecksFailing, format!("CI failing for {}", clock::span(now.unix_ms() - at.unix_ms())));
    }
    if silent.contains(&work.id) {
        return stuck(Reason::Silent, "No commit or message in a day".to_owned());
    }
    None
}

/// The open items this one waits on.
fn waits_on(work: &Work) -> impl Iterator<Item = &str> {
    work.blocked_reasons.iter().filter_map(|reason| match reason {
        BlockReason::Dep { work_id, .. } => Some(work_id.as_str()),
        _ => None,
    })
}
