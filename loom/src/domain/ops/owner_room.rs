//! The room opens on the owner's view (CER-316): what needs them, their desk, one status card per item in play and
//! what changed since they last looked. Nothing here is posted by sessions: a status card is derived from the
//! item's stage, PRs, proof matrix, release and feed; "since you looked" is a cursor the owner moves.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::Serialize;

use super::feed::{FeedFilter, FeedLine};
use super::proof::{Cell, Facts};
use super::{Ctx, cockpit, desk};
use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, PrQuery, Reader, RunQuery, Tx, WorkQuery};

const SEEN: &str = "room.seen";
/// How many items the overview shows a status card for, and how many changes each lists.
const ITEMS_MAX: usize = 12;
const CHANGES_MAX: usize = 8;
const CANDIDATES_MAX: usize = 40;
/// Answered and closed decisions stay on the overview this long, with their state, so an answer never looks open.
const RECENT_FOR: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PrChip {
    /// `app#501`.
    pub label: String,
    pub url: String,
    pub state: PrState,
    pub ci: CiState,
}

/// One item as the owner reads it in ten seconds: where it is, its PRs and CI, its proofs, prod, who works on it,
/// and what changed since the owner looked.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemStatus {
    pub id: String,
    pub title: String,
    pub stage: Stage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub prs: Vec<PrChip>,
    /// Review and CI on the head, QA deploy, QA verified, the deploy-time audit and the rollout order.
    pub cells: Vec<Cell>,
    /// The release that shipped it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prod: Option<String>,
    /// Room handles of the live runs on it.
    pub working: Vec<String>,
    pub blocked: bool,
    /// Newest first, at most `CHANGES_MAX`.
    pub changes: Vec<FeedLine>,
    /// How many lines changed since the owner looked (the list may show fewer).
    pub changed: usize,
    /// The owner looked at the item up to this event seq.
    pub seen_upto: i64,
}

fn seen_key(work: Option<&str>) -> String {
    match work {
        Some(w) => format!("{SEEN}.{w}"),
        None => SEEN.to_string(),
    }
}

fn cursor(r: &dyn Reader, key: &str) -> Result<i64> {
    Ok(r.meta(key)?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// Where the owner last looked at an item: its own mark, or the overview's when that is later.
pub fn seen_upto(r: &dyn Reader, work: &str) -> Result<i64> {
    Ok(cursor(r, &seen_key(Some(work)))?.max(cursor(r, &seen_key(None))?))
}

/// The owner looked: at one item, or at everything (`None`). A cursor never moves back.
pub fn mark_seen(tx: &mut dyn Tx, work: Option<&str>) -> Result<i64> {
    let upto = tx.last_seq()?;
    let key = seen_key(work);
    if upto > cursor(&*tx, &key)? {
        tx.set_meta(&key, &upto.to_string())?;
    }
    Ok(upto)
}

/// What an item's card needs before its proof matrix: who works on it and what changed since the owner looked.
/// Cheap, so the overview reads it for every item and the matrix only for the ones it shows.
struct Motion {
    working: Vec<String>,
    lines: Vec<FeedLine>,
    seen: i64,
}

fn motion(r: &dyn Reader, ctx: &Ctx, work: &Work) -> Result<Motion> {
    let runs = r.runs(&RunQuery {
        work_id: Some(work.id.clone()),
        states: ExecState::ALL.iter().copied().filter(|s| s.is_live()).collect(),
        ..Default::default()
    })?;
    // CER-848: the live session that claims the item works on it (a handoff moves the claim), and a session's own
    // run that still names an item another session claims (the sender of a handoff) does not.
    let claimed_by = r.claim(ClaimKind::Work, &work.id)?.map(|c| c.session_id);
    let mut working = Vec::new();
    // A finished item is on nobody, though a run or a claim that still names it lives on.
    let finished = matches!(work.state, WorkState::Done | WorkState::Cancelled);
    let runs = if finished { Vec::new() } else { runs };
    if let Some(owner) = super::claim::owner(r, ctx.now, ClaimKind::Work, &work.id)?.filter(|_| !finished) {
        working.push(super::msg::handle(r, &super::msg::Member::main(&owner.claim.session_id))?);
    }
    for run in runs {
        let Some(session) = run.session_id.clone() else { continue };
        if run.kind == RunKind::Session && claimed_by.as_ref().is_some_and(|c| *c != session) {
            continue;
        }
        let m = super::msg::Member { session, agent: run.agent_id.clone().filter(|_| run.kind != RunKind::Session) };
        let h = super::msg::handle(r, &m)?;
        if !working.contains(&h) {
            working.push(h);
        }
    }
    let seen = seen_upto(r, &work.id)?;
    let f =
        FeedFilter { work: Some(work.id.clone()), changed_after: Some(seen), limit: Some(50), ..Default::default() };
    Ok(Motion { working, lines: super::feed::lines(r, ctx, &f)?, seen })
}

fn card(r: &dyn Reader, ctx: &Ctx, facts: &Facts, work: &Work, m: Motion) -> Result<ItemStatus> {
    let matrix = super::proof::matrix(r, ctx.cfg, facts, work)?;
    let mut prs: Vec<Pr> = r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })?;
    prs.retain(|p| p.state != PrState::Closed);
    prs.sort_by_key(|p| std::cmp::Reverse(p.opened_at));
    let prs = prs
        .iter()
        .take(4)
        .map(|p| PrChip { label: super::proof::label(ctx.cfg, p), url: p.url.clone(), state: p.state, ci: p.ci })
        .collect();
    let changed = m.lines.len().min(50);
    Ok(ItemStatus {
        id: work.id.clone(),
        title: work.title.clone(),
        stage: work.stage,
        repo: work.repo.clone(),
        prs,
        cells: matrix.cells,
        prod: work.released_in.clone(),
        working: m.working,
        blocked: work.blocked,
        changes: m.lines.into_iter().take(CHANGES_MAX).collect(),
        changed,
        seen_upto: m.seen,
    })
}

pub fn status_of(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<ItemStatus> {
    let work = super::need_work(r, id)?;
    let m = motion(r, ctx, &work)?;
    card(r, ctx, &Facts::read(r, ctx.cfg)?, &work, m)
}

/// The items the overview reads facts for, at most `CANDIDATES_MAX`: those with a live run first, then the ones
/// whose stage moved last (review S5: every item on Now was read before twelve were kept).
fn candidates(mut works: Vec<Work>, live: &BTreeSet<String>) -> Vec<Work> {
    let moved = |w: &Work| w.stage_since.or(w.state_since).unwrap_or(w.created_at);
    works.sort_by(|a, b| live.contains(&b.id).cmp(&live.contains(&a.id)).then(moved(b).cmp(&moved(a))));
    works.truncate(CANDIDATES_MAX);
    works
}

/// The items in play: on Now, started and not shipped, that moved since the owner looked or have a live run, the
/// ones that moved first (newest change first), at most `ITEMS_MAX`.
pub fn items(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<ItemStatus>> {
    let works = r.works(&WorkQuery { horizons: vec![Horizon::Now], ..Default::default() })?;
    let live: BTreeSet<String> = r
        .runs(&RunQuery {
            states: ExecState::ALL.iter().copied().filter(|s| s.is_live()).collect(),
            ..Default::default()
        })?
        .into_iter()
        .filter_map(|run| run.work_id)
        .collect();
    let in_play = works.into_iter().filter(|w| !matches!(w.stage, Stage::Planned | Stage::Cancelled | Stage::InProd));
    let mut moving = Vec::new();
    for w in candidates(in_play.collect(), &live) {
        let m = motion(r, ctx, &w)?;
        if !m.lines.is_empty() || !m.working.is_empty() {
            moving.push((w, m));
        }
    }
    moving.sort_by(|(a, x), (b, y)| {
        let newest = |m: &Motion| m.lines.first().map(|l| l.at);
        (!y.lines.is_empty()).cmp(&!x.lines.is_empty()).then(newest(y).cmp(&newest(x))).then(a.id.cmp(&b.id))
    });
    moving.truncate(ITEMS_MAX);
    let facts = Facts::read(r, ctx.cfg)?;
    moving.into_iter().map(|(w, m)| card(r, ctx, &facts, &w, m)).collect()
}

/// A decision the owner answered or closed lately, with its state, so the overview never shows an answer as open.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Settled {
    pub id: String,
    pub kind: DecisionKind,
    pub what: String,
    pub state: DecisionState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    pub at: Ts,
    /// A task's check by the agent that asked (`decide check`): passed or failed, with what it saw.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<super::question::Check>,
}

/// The owner's view of the room; its items in play load on their own (`items`), as they read the proof matrix.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OwnerRoom {
    /// What needs the owner: the Now page's cards (decisions and tasks with their context), messages and reviews.
    pub now: cockpit::Now,
    pub settled: Vec<Settled>,
    pub desk: Vec<desk::Thread>,
    /// Where the owner last looked at the overview.
    pub seen_upto: i64,
}

pub fn overview(r: &dyn Reader, ctx: &Ctx) -> Result<OwnerRoom> {
    let now = cockpit::now(r, ctx)?;
    let since = ctx.now.minus(RECENT_FOR);
    let mut settled: Vec<Settled> = Vec::new();
    let q = DecisionQuery {
        states: vec![DecisionState::Answered, DecisionState::Done, DecisionState::Dropped],
        ..Default::default()
    };
    for d in r.decisions(&q)? {
        let Some(at) = d.closed_at.or(d.answered_at).filter(|t| *t >= since) else { continue };
        if d.asked_by.starts_with("service:") && d.gate_for.is_some() {
            continue;
        }
        let check = super::question::brief(r, &d.id)?.check;
        settled.push(Settled {
            id: d.id,
            kind: d.kind,
            what: d.what,
            state: d.state,
            answer: d.answer,
            work_id: d.work_id,
            at,
            check,
        });
    }
    settled.sort_by_key(|s| std::cmp::Reverse(s.at));
    settled.truncate(10);
    Ok(OwnerRoom { now, settled, desk: desk::threads(r, ctx)?, seen_upto: cursor(r, &seen_key(None))? })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(n: usize, days_ago: i64) -> Work {
        let now: Ts = "2026-11-10T12:00:00Z".parse().unwrap();
        let mut w: Work = serde_json::from_str(include_str!("../../../fixtures/cli/work.json")).unwrap();
        w.id = format!("CER-{n}");
        w.state_since = None;
        w.stage_since = Some(now.minus(Duration::from_secs(days_ago as u64 * 86_400)));
        w
    }

    // CER-316 review S5: the overview reads the facts of a bounded set of items, the live and the latest first.
    #[test]
    fn the_items_in_play_are_chosen_from_a_bounded_set() {
        let works: Vec<Work> = (1..=60).map(|n| work(n, n as i64)).collect();
        let live = BTreeSet::from(["CER-59".to_string()]);
        let picked = candidates(works, &live);
        assert_eq!(picked.len(), CANDIDATES_MAX);
        assert_eq!(picked[0].id, "CER-59", "a live run's item comes first, however old");
        assert_eq!(picked[1].id, "CER-1", "then the most recently moved");
        assert!(!picked.iter().any(|w| w.id == "CER-60"));
    }
}
