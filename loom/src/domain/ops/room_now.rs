//! `room.now` (CER-901): every outcome in flight and the lanes working on it, worked out from facts alone (live
//! runs and their items, armed waits, open asks, blocks, CI on the item's PRs, file reservations), never from what an
//! agent wrote about itself. It is what an agent's status message used to say (M2), read off the log instead. A wait
//! shows by kind and id, never an ask's words, and a message only when the viewer may read it; each lane shows only
//! its own run's waits and its own item's files, and what names no item shows once, for its member.

use std::collections::{BTreeMap, BTreeSet};

use super::Ctx;
use super::file_claim;
use super::room::{self, RoomMember, Waiting};
use super::wait::{self, Wait};
use crate::clock::Ts;
use crate::contract::{CheckDot, CheckState, Lane, LaneState, MemberFacts, Outcome, RoomNow, WaitLine};
use crate::domain::event::ty;
use crate::domain::model::{CiState, Event, PrState, Work};
use crate::error::Result;
use crate::store::{EventQuery, PrQuery, Reader};

/// A file a lane holds: the repo it is in and its path.
type Held = (String, String);

/// The room as it stands: one outcome per item a live member works on, a lane per member on it. A fact that names
/// no item belongs to the member's one item; a member on several items (or none) shows it once, as its own.
pub fn now(r: &dyn Reader, ctx: &Ctx) -> Result<RoomNow> {
    let members = room::who(r, ctx, false)?.members;
    let waits = wait::unsettled(r, None)?;
    let mut outcomes: BTreeMap<String, Outcome> = BTreeMap::new();
    let mut held: BTreeMap<String, Vec<(String, Held)>> = BTreeMap::new();
    let mut unscoped: Vec<MemberFacts> = Vec::new();
    for m in &members {
        let files = reserved(r, ctx, m)?;
        let armed: Vec<&Wait> = waits.iter().filter(|w| holds(m, w)).collect();
        let one = m.work.len() == 1;
        let binds = |of: Option<&str>, id: &str| of.map_or(one, |w| w == id);
        for id in &m.work {
            let Some(work) = r.work(id)? else { continue };
            let mine: Vec<Held> =
                files.iter().filter(|(w, _)| binds(w.as_deref(), id)).map(|(_, f)| f.clone()).collect();
            held.entry(m.handle.clone()).or_default().extend(mine.iter().map(|f| (id.clone(), f.clone())));
            let armed: Vec<&Wait> = armed.iter().copied().filter(|w| binds(w.work.as_deref(), id)).collect();
            let lane = lane(r, ctx, m, &work, &armed, &mine)?;
            let o = outcomes.entry(work.id.clone()).or_insert_with(|| Outcome {
                work: work.id.clone(),
                title: work.title.clone(),
                brief: None,
                lanes: Vec::new(),
            });
            o.lanes.push(lane);
        }
        if one {
            continue;
        }
        let loose_files: Vec<Held> = files.iter().filter(|(w, _)| w.is_none()).map(|(_, f)| f.clone()).collect();
        let loose_waits: Vec<&&Wait> = armed.iter().filter(|w| w.work.is_none()).collect();
        if loose_files.is_empty() && loose_waits.is_empty() {
            continue;
        }
        held.entry(m.handle.clone()).or_default().extend(loose_files.iter().map(|f| (String::new(), f.clone())));
        let mut lines = Vec::new();
        for w in loose_waits {
            lines.push(wait_line(r, ctx, w)?);
        }
        let files = loose_files.into_iter().map(|(_, path)| path).collect();
        unscoped.push(MemberFacts { holder: m.handle.clone(), waits: lines, files });
    }
    let outcomes: Vec<Outcome> = outcomes.into_values().collect();
    let late = file_claim::made::late_repos(r, ctx)?;
    Ok(RoomNow { summary: summary(&held, waits.len(), &late), outcomes, late, members: unscoped })
}

fn wait_line(r: &dyn Reader, ctx: &Ctx, w: &Wait) -> Result<WaitLine> {
    Ok(WaitLine { id: w.id.clone(), on: on(r, ctx, &w.trigger)?, since: w.armed_at, model_calls: 0 })
}

/// A wait or a reservation is a lane's own: the main agent's (no run, or the session's own run), or the subagent's
/// run's; a session's lane never takes its subagents'.
fn own(m: &RoomMember, run: Option<&str>) -> bool {
    match run {
        Some(run) => m.run_id.as_deref() == Some(run),
        None => m.agent_id.is_none(),
    }
}

fn holds(m: &RoomMember, w: &Wait) -> bool {
    w.session.as_deref() == Some(m.session_id.as_str()) && own(m, w.run.as_deref())
}

fn lane(r: &dyn Reader, ctx: &Ctx, m: &RoomMember, work: &Work, armed: &[&Wait], files: &[Held]) -> Result<Lane> {
    let since = m.since.unwrap_or(m.last_seen_at);
    let mut waits = Vec::new();
    for w in armed {
        waits.push(wait_line(r, ctx, w)?);
    }
    let (state, line) = if work.stage.is_terminal() {
        (LaneState::Done, "Done".to_string())
    } else if work.blocked {
        (LaneState::Blocked, format!("Blocked since {}", clock(work.stage_since.unwrap_or(since))))
    } else if let Some(first) = waits.first() {
        (LaneState::Waiting, format!("Waiting on {} since {}", first.on, clock(first.since)))
    } else if !m.waiting.is_empty() {
        let mut on_what = Vec::new();
        for w in &m.waiting {
            on_what.push(waiting(r, ctx, w)?);
        }
        (LaneState::Waiting, format!("Waiting on {}", on_what.join(", ")))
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
        files: files.iter().map(|(_, path)| path.clone()).collect(),
    })
}

/// What a wait waits on, as the viewer may see it: a reply to a message only when the viewer may read the message.
fn on(r: &dyn Reader, ctx: &Ctx, t: &wait::Trigger) -> Result<String> {
    Ok(match t {
        wait::Trigger::Reply { message } if !may_read(r, ctx, message)? => "a reply".to_string(),
        t => t.describe(),
    })
}

/// A member's waiting state by kind and id: never the words of the ask.
fn waiting(r: &dyn Reader, ctx: &Ctx, w: &Waiting) -> Result<String> {
    Ok(match w {
        Waiting::Owner(id) => format!("the owner ({id})"),
        Waiting::Reply(id) if may_read(r, ctx, id)? => format!("a reply to {id}"),
        Waiting::Reply(_) => "a reply".to_string(),
        Waiting::Lock(lock) => lock.clone(),
    })
}

fn may_read(r: &dyn Reader, ctx: &Ctx, message: &str) -> Result<bool> {
    Ok(room::readable(r, ctx, message, &mut Default::default()).is_ok())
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

/// The files a member's own live reservations hold (`file_claim::active`), each with the item it is for.
fn reserved(r: &dyn Reader, ctx: &Ctx, m: &RoomMember) -> Result<Vec<(Option<String>, Held)>> {
    let q =
        EventQuery { kinds: vec![ty::CLAIM_TAKE.into()], session_id: Some(m.session_id.clone()), ..Default::default() };
    let subjects: BTreeSet<(String, String)> = r
        .events(&q)?
        .iter()
        .filter(|e: &&Event| own(m, e.run_id.as_deref()))
        .filter_map(|e| Some((e.data.get("repo")?.as_str()?.to_string(), e.data.get("path")?.as_str()?.to_string())))
        .collect();
    let mut out = Vec::new();
    for (repo, path) in subjects {
        for res in file_claim::held::on(r, &repo, &path)? {
            let mine = res.holder.session == m.session_id && own(m, res.holder.run.as_deref());
            if mine && file_claim::active(r, ctx, &res)? {
                out.push((res.work.clone(), (repo.clone(), path.clone())));
            }
        }
    }
    Ok(out)
}

/// "No two agents hold the same files. 3 waits armed, 0 model calls spent on them.", and the repos with commits
/// loom has yet to judge.
fn summary(held: &BTreeMap<String, Vec<(String, Held)>>, waits: usize, late: &[String]) -> String {
    let mut holders: BTreeMap<&Held, BTreeSet<&str>> = BTreeMap::new();
    for (holder, files) in held {
        for (_, f) in files {
            holders.entry(f).or_default().insert(holder);
        }
    }
    let twice: Vec<String> =
        holders.into_iter().filter(|(_, h)| h.len() > 1).map(|((repo, path), _)| format!("{repo}:{path}")).collect();
    let files = match twice.len() {
        0 => "No two agents hold the same files.".to_string(),
        1 => format!("1 file is held by two agents: {}.", twice[0]),
        n => format!("{n} files are held by two agents: {}.", twice.join(", ")),
    };
    let s = if waits == 1 { "" } else { "s" };
    let mut out = format!("{files} {waits} wait{s} armed, 0 model calls spent on them.");
    if !late.is_empty() {
        let repos = late.join(", ");
        out.push_str(&format!(
            " Late commits in {repos}: made outside any agent's command, judged within 10 minutes against the \
             reserved files."
        ));
    }
    out
}

/// A time as the room shows it: `HH:MM` UTC.
fn clock(t: Ts) -> String {
    t.to_string().get(11..16).unwrap_or_default().to_string()
}
