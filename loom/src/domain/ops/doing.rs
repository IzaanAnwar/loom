//! What is going on now: what each session is doing or waits for, and where each open item sits: with the owner, with
//! an agent, in review, ready to ship, or nowhere. Every surface that says so reads it here.

use std::collections::BTreeMap;

use serde::Serialize;

use super::{Ctx, ask_card, epic_rows, msg};
use crate::clock::{DAY_MS, MINUTE_MS, Ts};
use crate::domain::model::{Decision, DecisionKind, DecisionState, GateFor, Pr, Stage, Work, WorkState};
use crate::error::Result;
use crate::store::{DecisionQuery, Reader, RunQuery};

/// Its item counts as worked on until it has been silent this long: a build or a long answer takes a while.
const WORKED_ON_MINUTES: i64 = 60;
/// A session silent this long is gone, whatever its run says.
const GONE_MINUTES: i64 = 24 * 60;
/// An item in review whose PR nobody touched for this long is not moving.
const REVIEW_DAYS: i64 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waits on the owner's answer.
    Waits,
    Working,
    Quiet,
}

/// The session on an item, how it is doing and how long it has been silent.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Health {
    pub session: String,
    pub state: State,
    pub minutes: i64,
}

/// The oldest open ask on an item or from a session.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Ask {
    pub ask_id: String,
    /// merge_gate, gate, review, approval or decision.
    #[serde(rename = "ask")]
    pub kind: &'static str,
    pub ask_name: String,
}

/// Where an open item sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    NeedsYou,
    WorkedOn,
    InReview,
    ReadyToShip,
    NotMoving,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SessionWork {
    pub id: String,
    pub title: String,
    pub short: String,
    pub stage: Stage,
}

/// A session that runs now or waits on the owner.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Live {
    pub id: String,
    pub name: String,
    pub state: State,
    pub minutes: i64,
    /// What it waits for or is on, in one line.
    pub line: String,
    #[serde(flatten)]
    pub ask: Option<Ask>,
    /// The item its newest run is on.
    pub work: Option<SessionWork>,
    /// When the session ended, for one still listed because an ask of its waits: the answer has no reader until it
    /// is started again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<Ts>,
}

/// The open asks and the live runs, read once for every row that needs them.
pub struct Doing {
    asks: BTreeMap<String, Ask>,
    health: BTreeMap<String, Health>,
    sessions: Vec<Live>,
}

#[derive(Default)]
struct Seen {
    at: Option<Ts>,
    work: Option<String>,
    ask: Option<Ask>,
}

impl Doing {
    /// With `owner`, what waits on the owner is in; any other reader sees only what runs.
    pub fn read(r: &dyn Reader, ctx: &Ctx, owner: bool) -> Result<Self> {
        let mut asks = BTreeMap::new();
        let mut seen: BTreeMap<String, Seen> = BTreeMap::new();
        let mut open = if owner {
            r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?
        } else {
            vec![]
        };
        open.sort_by_key(|decision| decision.opened_at);
        for decision in open {
            let ask = Ask::of(&decision);
            if let Some(session) = decision.asked_by_session {
                seen.entry(session).or_default().ask.get_or_insert_with(|| ask.clone());
            }
            if let Some(work) = decision.work_id {
                asks.entry(work).or_insert(ask);
            }
        }
        let mut on: Vec<(String, String, Ts)> = Vec::new();
        for run in r.runs(&RunQuery { states: super::live_states(), newest_first: true, ..Default::default() })? {
            let Some(session) = run.session_id else { continue };
            let entry = seen.entry(session.clone()).or_default();
            entry.at = entry.at.max(Some(run.last_seen_at));
            if let Some(work) = run.work_id {
                entry.work.get_or_insert_with(|| work.clone());
                on.push((work, session, run.last_seen_at));
            }
        }
        let silent = |at: Ts| (ctx.now.unix_ms() - at.unix_ms()).max(0) / MINUTE_MS;
        // Quiet past `runs.lost_after`, as the room, the lanes and the inbox say: one threshold, and the apps show
        // this state rather than deciding one of their own.
        let quiet = ctx.cfg.lost_after()?.as_secs() as i64 / 60;
        let mut sessions = Vec::new();
        for (id, seen) in seen {
            let Some(session) = r.session(&id)? else { continue };
            let minutes = silent(seen.at.unwrap_or(session.last_seen_at));
            let Some(state) = state(seen.ask.is_some(), minutes, quiet) else { continue };
            let work = match seen.work {
                Some(work) => r.work(&work)?.map(|w| SessionWork {
                    short: epic_rows::short_name(&w.title),
                    id: w.id,
                    title: w.title,
                    stage: w.stage,
                }),
                None => None,
            };
            sessions.push(Live {
                name: msg::session_label(&session),
                line: line(state, seen.ask.as_ref(), work.as_ref()),
                id,
                state,
                minutes,
                ask: seen.ask,
                work,
                ended_at: session.ended_at,
            });
        }
        let mut health = BTreeMap::new();
        for (work, session, at) in on {
            let Some(live) = sessions.iter().find(|live| live.id == session) else { continue };
            let minutes = silent(at);
            let Some(state) = state(live.ask.is_some(), minutes, quiet) else { continue };
            let found = Health { session: live.name.clone(), state, minutes };
            let kept = health.entry(work).or_insert_with(|| found.clone());
            if found.minutes < kept.minutes {
                *kept = found;
            }
        }
        sessions.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self { asks, health, sessions })
    }

    pub fn sessions(&self) -> &[Live] {
        &self.sessions
    }

    pub fn ask(&self, work: &str) -> Option<&Ask> {
        self.asks.get(work)
    }

    pub fn health(&self, work: &str) -> Option<&Health> {
        self.health.get(work)
    }

    /// The items something waits on or runs on.
    pub fn works(&self) -> impl Iterator<Item = &String> {
        self.asks.keys().chain(self.health.keys())
    }

    /// Where an item sits; nothing for a planned or finished one no agent is on and nobody is asked about.
    pub fn place(&self, work: &Work, pr: Option<&Pr>, now: Ts) -> Option<Place> {
        let moved = [work.stage_since, pr.and_then(|pr| pr.detail.updated_at), pr.and_then(|pr| pr.opened_at)]
            .into_iter()
            .flatten()
            .max();
        let facts = PlaceFacts {
            state: work.state,
            stage: work.stage,
            asked: self.asks.contains_key(&work.id),
            silent_minutes: self.health.get(&work.id).map(|health| health.minutes),
            moved,
        };
        facts.place(now)
    }
}

/// What decides where an item sits.
struct PlaceFacts {
    state: WorkState,
    stage: Stage,
    /// An ask waits on the owner about it.
    asked: bool,
    /// How long the session on it has been silent, when one is.
    silent_minutes: Option<i64>,
    /// When its stage or its PR last moved.
    moved: Option<Ts>,
}

impl PlaceFacts {
    fn place(&self, now: Ts) -> Option<Place> {
        if matches!(self.state, WorkState::Done | WorkState::Cancelled) {
            return None;
        }
        if self.asked {
            return Some(Place::NeedsYou);
        }
        if self.silent_minutes.is_some_and(|minutes| minutes < WORKED_ON_MINUTES) {
            return Some(Place::WorkedOn);
        }
        match self.stage {
            Stage::Planned | Stage::Cancelled => None,
            Stage::Merged | Stage::OnQa | Stage::QaVerified => Some(Place::ReadyToShip),
            Stage::InPr => {
                let fresh = self.moved.is_some_and(|at| now.unix_ms() - at.unix_ms() < REVIEW_DAYS * DAY_MS);
                Some(if fresh { Place::InReview } else { Place::NotMoving })
            }
            Stage::Building | Stage::InProd => Some(Place::NotMoving),
        }
    }
}

impl Ask {
    fn of(decision: &Decision) -> Self {
        let kind = match (decision.gate_for, decision.kind) {
            (Some(GateFor::Merge), _) => "merge_gate",
            (Some(_), _) => "gate",
            (None, DecisionKind::Review) => "review",
            (None, DecisionKind::Approval) => "approval",
            _ => "decision",
        };
        Self { ask_id: decision.id.clone(), kind, ask_name: ask_card::short_name(&decision.what) }
    }
}

/// How a session is doing, or nothing once it has been silent for a day and waits for no answer.
fn state(waits: bool, minutes: i64, quiet: i64) -> Option<State> {
    match minutes {
        _ if waits => Some(State::Waits),
        _ if minutes < quiet => Some(State::Working),
        ..GONE_MINUTES => Some(State::Quiet),
        _ => None,
    }
}

fn line(state: State, ask: Option<&Ask>, work: Option<&SessionWork>) -> String {
    match (ask, work, state) {
        (Some(ask), ..) => ask.ask_name.clone(),
        (None, Some(work), _) => work.short.clone(),
        (None, None, State::Working) => "Working, no item linked".into(),
        (None, None, _) => "No item linked".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_silent_for_a_day_is_gone_unless_it_waits_on_an_answer() {
        assert_eq!(state(false, 14, 15), Some(State::Working));
        assert_eq!(state(false, 15, 15), Some(State::Quiet));
        assert_eq!(state(false, 23_978, 15), None);
        assert_eq!(state(true, 23_978, 15), Some(State::Waits));
    }

    fn item(state: WorkState, stage: Stage) -> PlaceFacts {
        PlaceFacts { state, stage, asked: false, silent_minutes: None, moved: None }
    }

    #[test]
    fn merged_on_qa_and_verified_items_are_ready_to_ship() {
        let now = Ts::from_unix_ms(1_800_000_000_000);
        for stage in [Stage::Merged, Stage::OnQa, Stage::QaVerified] {
            assert_eq!(item(WorkState::InProgress, stage).place(now), Some(Place::ReadyToShip), "{stage:?}");
        }
    }

    #[test]
    fn a_done_or_cancelled_item_sits_nowhere_even_when_asked_about() {
        let now = Ts::from_unix_ms(1_800_000_000_000);
        for state in [WorkState::Done, WorkState::Cancelled] {
            let asked = PlaceFacts { asked: true, silent_minutes: Some(1), ..item(state, Stage::Merged) };
            assert_eq!(asked.place(now), None, "{state:?}");
        }
    }

    #[test]
    fn a_pr_stays_in_review_for_three_days_after_it_last_moved() {
        let now = Ts::from_unix_ms(1_800_000_000_000);
        let moved = |minutes_ago: i64| PlaceFacts {
            moved: Some(Ts::from_unix_ms(now.unix_ms() - minutes_ago * MINUTE_MS)),
            ..item(WorkState::InProgress, Stage::InPr)
        };
        assert_eq!(moved(3 * 24 * 60 - 1).place(now), Some(Place::InReview));
        assert_eq!(moved(3 * 24 * 60 + 1).place(now), Some(Place::NotMoving));
        assert_eq!(
            item(WorkState::InProgress, Stage::InPr).place(now),
            Some(Place::NotMoving),
            "a PR with no date has not moved"
        );
    }

    #[test]
    fn a_session_says_what_it_waits_for_before_what_it_is_on() {
        let ask = Ask { ask_id: "D-1".into(), kind: "decision", ask_name: "Pick the plan page's look".into() };
        let work = SessionWork {
            id: "A-1".into(),
            title: "Plan page; new look".into(),
            short: "Plan page".into(),
            stage: Stage::Building,
        };
        assert_eq!(line(State::Waits, Some(&ask), Some(&work)), "Pick the plan page's look");
        assert_eq!(line(State::Quiet, None, Some(&work)), "Plan page");
        assert_eq!(line(State::Working, None, None), "Working, no item linked");
        assert_eq!(line(State::Quiet, None, None), "No item linked");
    }
}
