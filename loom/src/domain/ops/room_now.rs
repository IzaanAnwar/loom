//! `room.now` (CER-901): every outcome in flight and the lanes working on it, worked out from facts alone (live
//! runs and their items, armed waits, open asks, blocks, CI on the item's PRs, file claims), never from what an
//! agent wrote about itself. It is what an agent's status message used to say (M2), read off the log instead.

use std::collections::{BTreeMap, BTreeSet};

use super::Ctx;
use super::room::{self, RoomMember};
use super::wait::{self, Wait};
use crate::clock::Ts;
use crate::contract::{CheckDot, CheckState, Lane, LaneState, Outcome, RoomNow, WaitLine};
use crate::domain::event::ty;
use crate::domain::model::{CiState, Event, PrState, Work};
use crate::error::Result;
use crate::store::{EventQuery, PrQuery, Reader};

/// The room as it stands: one outcome per item a live member works on, a lane per member on it.
pub fn now(r: &dyn Reader, ctx: &Ctx) -> Result<RoomNow> {
    let members = room::who(r, ctx, false)?.members;
    let waits = wait::unsettled(r, None)?;
    let mut outcomes: BTreeMap<String, Outcome> = BTreeMap::new();
    for m in &members {
        let files = claimed(r, m)?;
        let armed: Vec<&Wait> = waits.iter().filter(|w| holds(m, w)).collect();
        for id in &m.work {
            let Some(work) = r.work(id)? else { continue };
            let lane = lane(r, m, &work, &armed, &files)?;
            let o = outcomes.entry(work.id.clone()).or_insert_with(|| Outcome {
                work: work.id.clone(),
                title: work.title.clone(),
                brief: None,
                lanes: Vec::new(),
            });
            o.lanes.push(lane);
        }
    }
    let outcomes: Vec<Outcome> = outcomes.into_values().collect();
    Ok(RoomNow { summary: summary(&outcomes, waits.len()), outcomes })
}

/// A wait belongs to a member's lane: the session's own (its main agent), or the subagent's run's.
fn holds(m: &RoomMember, w: &Wait) -> bool {
    w.session.as_deref() == Some(m.session_id.as_str()) && (m.agent_id.is_none() || w.run == m.run_id)
}

fn lane(r: &dyn Reader, m: &RoomMember, work: &Work, armed: &[&Wait], files: &[String]) -> Result<Lane> {
    let since = m.since.unwrap_or(m.last_seen_at);
    let waits: Vec<WaitLine> = armed
        .iter()
        .map(|w| WaitLine { id: w.id.clone(), on: w.trigger.describe(), since: w.armed_at, model_calls: 0 })
        .collect();
    let (state, line) = if work.stage.is_terminal() {
        (LaneState::Done, "Done".to_string())
    } else if work.blocked {
        (LaneState::Blocked, format!("Blocked since {}", clock(work.stage_since.unwrap_or(since))))
    } else if let Some(first) = waits.first() {
        (LaneState::Waiting, format!("Waiting on {} since {}", first.on, clock(first.since)))
    } else if !m.waiting_on.is_empty() {
        (LaneState::Waiting, format!("Waiting on {}", m.waiting_on.join(", ")))
    } else if matches!(m.status.as_str(), "idle" | "quiet") {
        (LaneState::Idle, format!("Idle since {}", clock(since)))
    } else {
        (LaneState::Building, format!("Building since {}", clock(since)))
    };
    Ok(Lane {
        work: work.id.clone(),
        holder: m.handle.clone(),
        state,
        line,
        since,
        checks: checks(r, &work.id)?,
        waits,
        files: files.to_vec(),
    })
}

/// CI on each open PR of the item.
fn checks(r: &dyn Reader, work: &str) -> Result<Vec<CheckDot>> {
    let q = PrQuery { states: vec![PrState::Open, PrState::Draft], work_id: Some(work.into()), ..Default::default() };
    Ok(r.prs(&q)?
        .into_iter()
        .map(|p| CheckDot {
            text: format!("CI on #{}", p.number),
            state: match p.ci {
                CiState::None => CheckState::Unproven,
                CiState::Pending => CheckState::Running,
                CiState::Success => CheckState::Passing,
                CiState::Failure => CheckState::Failing,
            },
        })
        .collect())
}

/// The files a member's claims hold (`claim.take`): the session's, or the subagent's run's.
fn claimed(r: &dyn Reader, m: &RoomMember) -> Result<Vec<String>> {
    let q =
        EventQuery { kinds: vec![ty::CLAIM_TAKE.into()], session_id: Some(m.session_id.clone()), ..Default::default() };
    let mine = |e: &Event| m.agent_id.is_none() || e.run_id == m.run_id;
    let files: BTreeSet<String> = r
        .events(&q)?
        .iter()
        .filter(|e| mine(e))
        .filter_map(|e| e.data.get("path").and_then(|p| p.as_str()).map(str::to_string))
        .collect();
    Ok(files.into_iter().collect())
}

/// "No two agents hold the same files. 3 waits armed, 0 model calls spent on them."
fn summary(outcomes: &[Outcome], waits: usize) -> String {
    let mut holders: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for lane in outcomes.iter().flat_map(|o| &o.lanes) {
        for f in &lane.files {
            holders.entry(f).or_default().insert(&lane.holder);
        }
    }
    let twice: Vec<&str> = holders.into_iter().filter(|(_, h)| h.len() > 1).map(|(f, _)| f).collect();
    let files = match twice.len() {
        0 => "No two agents hold the same files.".to_string(),
        1 => format!("1 file is held by two agents: {}.", twice[0]),
        n => format!("{n} files are held by two agents: {}.", twice.join(", ")),
    };
    let s = if waits == 1 { "" } else { "s" };
    format!("{files} {waits} wait{s} armed, 0 model calls spent on them.")
}

/// A time as the room shows it: `HH:MM` UTC.
fn clock(t: Ts) -> String {
    t.to_string().get(11..16).unwrap_or_default().to_string()
}
