//! Epics, their progress, the roadmap and the owner's overview. All derived: an epic is a top-level item with
//! children (or an open plan proposal), and its progress counts the recorded facts of its direct children.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{Ctx, plan, work};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx, WorkQuery};

/// A finished epic stays on the roadmap this long by default.
const DONE_FOR: Duration = Duration::from_secs(14 * 86_400);
/// The overview's "moved" window and its cap.
const MOVED_FOR: Duration = Duration::from_secs(7 * 86_400);
const SHIPS_MAX: usize = 30;

/// The owner's cursor into the plan-change feed (meta), and how far a first look goes back.
const SEEN_KEY: &str = "plan.seen";
const FIRST_LOOK: Duration = Duration::from_secs(7 * 86_400);
const CHANGES_MAX: usize = 50;
const CHANGES_SCANNED: usize = 2000;
/// The edits that change the plan: what an item is, where it hangs, what it waits on, what proves it.
const PLAN_FIELDS: [&str; 6] = ["parent_id", "blocked_by", "proofs", "title", "body_md", "priority"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    /// Direct children, cancelled ones left out.
    pub children: u32,
    /// Every direct child by state, cancelled included.
    pub by_state: BTreeMap<WorkState, u32>,
    /// Every direct child by derived stage, cancelled included (CER-196).
    #[serde(default)]
    pub by_stage: BTreeMap<Stage, u32>,
    /// The epic's stage, rolled up from its own work and its children.
    #[serde(default)]
    pub stage: Stage,
    /// Children a recorded prod release shipped.
    pub released: u32,
    /// Its parts (`standing::Parts`): how much is live, the one progress measure every surface shows.
    #[serde(default)]
    pub parts: super::standing::Parts,
    /// Over the children and the epic itself.
    pub proofs_met: u32,
    pub proofs_total: u32,
    pub prs_merged: u32,
    /// Open and draft PRs.
    pub prs_open: u32,
    /// Children not on now that haven't started: an agent's addition waiting on the owner.
    pub proposed: u32,
    /// Open children blocked by something other than an open sibling (a gate, a block note, another item),
    /// with an open PR whose CI fails, or with a lost or interrupted run. Waiting on a sibling is sequencing.
    pub stuck: u32,
    /// The newest event on a child or the epic.
    pub moved_at: Option<Ts>,
}

/// A plan an agent proposed with `work decompose --propose`, waiting on the owner's approval.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub decision_id: String,
    pub asked_by: String,
    pub opened_at: Ts,
    pub items: Vec<PlanItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Epic {
    pub card: WorkCard,
    pub progress: Progress,
    /// Direct children in roadmap order, cancelled ones left out; empty on the overview.
    pub children: Vec<WorkCard>,
    pub proposal: Option<Proposal>,
}

/// `loom roadmap` and `GET /api/roadmap`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Roadmap {
    pub at: Ts,
    pub seq: i64,
    /// The owner's cursor into `changes` (meta `plan.seen`); 0 before the first look.
    pub seen_seq: i64,
    /// Now, then next, then later; within each by rank, priority and age.
    pub epics: Vec<Epic>,
    /// Plan changes by anyone but the owner since `seen_seq`, newest first.
    pub changes: Vec<Event>,
}

#[derive(Clone, Debug, Default)]
pub struct RoadmapQuery {
    pub epic: Option<String>,
    pub horizons: Vec<Horizon>,
    /// Finished epics done before this are left out (default: the last 14 days are kept).
    pub done_since: Option<Ts>,
}

/// A PR on its way to prod, with the item it delivers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShipPr {
    pub pr: Pr,
    pub work: Option<WorkRef>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ServiceShips {
    pub key: String,
    /// Its newest recorded prod tag.
    pub tag: Option<String>,
    /// Merged since that tag was recorded, newest first.
    pub merged: Vec<ShipPr>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ships {
    pub services: Vec<ServiceShips>,
    /// Done items in a repo that releases, with no recorded release yet; the newest 30.
    pub done_unreleased: Vec<WorkRef>,
    /// In review on now with an open PR whose checks passed and review approved, no gate waiting on review.
    pub ready_to_merge: Vec<ShipPr>,
}

/// `GET /api/overview`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overview {
    pub at: Ts,
    pub seq: i64,
    /// The last 7 days of starts, reviews, done, merges, releases, new and cancelled items, newest first.
    pub moved: Vec<Event>,
    /// This week's totals (`kpi::metrics`), counted over every record (not over `moved`).
    #[serde(default)]
    pub counts: WeekCounts,
    /// The items `moved` names.
    pub works: BTreeMap<String, WorkRef>,
    pub ships: Ships,
    pub epics: Vec<Epic>,
}

/// This week's counts (Monday 00:00 UTC on), from the one metrics layer.
pub use crate::kpi::metrics::Counts as WeekCounts;

fn work_ref(w: &Work) -> WorkRef {
    WorkRef::from(w)
}

/// Counts over an epic's direct children (cancelled ones included only in `by_state`), with its parts.
pub fn progress(
    epic: &WorkCard,
    children: &[WorkCard],
    touched: &BTreeMap<String, Ts>,
    parts: super::standing::Parts,
) -> Progress {
    let mut p = Progress {
        parts,
        stage: epic.work.stage,
        proofs_met: epic.proofs_done,
        proofs_total: epic.proofs_total,
        moved_at: touched.get(&epic.work.id).copied(),
        ..Default::default()
    };
    let siblings: BTreeSet<&str> = children.iter().map(|c| c.work.id.as_str()).collect();
    for c in children {
        let w = &c.work;
        *p.by_state.entry(w.state).or_default() += 1;
        *p.by_stage.entry(w.stage).or_default() += 1;
        p.moved_at = p.moved_at.max(touched.get(&w.id).copied());
        if w.state == WorkState::Cancelled {
            continue;
        }
        p.children += 1;
        p.released += u32::from(w.released_in.is_some());
        p.proofs_met += c.proofs_done;
        p.proofs_total += c.proofs_total;
        p.prs_merged += c.prs.iter().filter(|pr| pr.state == PrState::Merged).count() as u32;
        let open_prs = || c.prs.iter().filter(|pr| matches!(pr.state, PrState::Open | PrState::Draft));
        p.prs_open += open_prs().count() as u32;
        p.proposed += u32::from(w.horizon != Horizon::Now && matches!(w.state, WorkState::Backlog | WorkState::Todo));
        let lost = [ExecState::Lost, ExecState::Interrupted]
            .iter()
            .any(|s| w.exec_summary.counts.get(s).is_some_and(|n| *n > 0));
        let failing = open_prs().any(|pr| pr.ci == CiState::Failure);
        let blocked = w
            .blocked_reasons
            .iter()
            .any(|b| !matches!(b, BlockReason::Dep { work_id, .. } if siblings.contains(work_id.as_str())));
        p.stuck += u32::from(!w.stage.is_terminal() && (blocked || failing || lost));
    }
    p
}

/// The item's direct children as cards, in roadmap order.
fn children_of(r: &dyn Reader, id: &str) -> Result<Vec<WorkCard>> {
    let mut cards = work::list(r, &WorkQuery { parent_id: Some(id.to_string()), ..Default::default() })?;
    plan::order(&mut cards);
    Ok(cards)
}

/// The progress `GET /api/work/:id` shows: null for an item with no children.
pub fn progress_of(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Option<Progress>> {
    let children = children_of(r, id)?;
    if children.is_empty() {
        return Ok(None);
    }
    let Some(card) = work::list(r, &WorkQuery { ids: vec![id.to_string()], ..Default::default() })?.pop() else {
        return Ok(None);
    };
    let mut touched = BTreeMap::new();
    for id in children.iter().map(|c| &c.work.id).chain([&card.work.id]) {
        let q = EventQuery { work_id: Some(id.clone()), newest_first: true, limit: Some(1), ..Default::default() };
        if let Some(e) = r.events(&q)?.pop() {
            touched.insert(id.clone(), e.ts);
        }
    }
    let parts = super::standing::parts(r, ctx.cfg, ctx.now, &card.work)?.unwrap_or_default();
    Ok(Some(progress(&card, &children, &touched, parts)))
}

pub fn roadmap(r: &dyn Reader, ctx: &Ctx, q: &RoadmapQuery) -> Result<Roadmap> {
    let (epics, on_plan) = epics(r, ctx, q)?;
    let seen_seq = seen(r)?;
    let changes = changes(r, ctx, &on_plan, seen_seq)?;
    Ok(Roadmap { at: ctx.now, seq: r.last_seq()?, seen_seq, epics, changes })
}

/// The epics in roadmap order, and every item on them (the epics and all their children, cancelled included).
fn epics(r: &dyn Reader, ctx: &Ctx, q: &RoadmapQuery) -> Result<(Vec<Epic>, BTreeSet<String>)> {
    let since = q.done_since.unwrap_or_else(|| ctx.now.minus(DONE_FOR));
    let all = r.works(&WorkQuery::default())?;
    let parents: BTreeSet<&str> =
        all.iter().filter(|w| w.state != WorkState::Cancelled).filter_map(|w| w.parent_id.as_deref()).collect();
    let proposals = super::proposal::open(r, ctx)?;
    let mut ids: Vec<String> = Vec::new();
    for w in all
        .iter()
        .filter(|w| w.parent_id.is_none() && w.state != WorkState::Cancelled)
        .filter(|w| parents.contains(w.id.as_str()) || proposals.contains_key(&w.id))
        .filter(|w| q.epic.as_deref().is_none_or(|e| e == w.id))
        .filter(|w| q.horizons.is_empty() || q.horizons.contains(&w.horizon))
    {
        // Finished is every part shipped (CER-503), not a rolled-up shipped stage: an epic whose own work shipped
        // with follow-ups still planned stays on the roadmap.
        let finished = if w.stage.is_shipped() {
            super::standing::parts(r, ctx.cfg, ctx.now, w)?.is_none_or(|p| p.live + p.tested == p.total)
        } else {
            false
        };
        if !finished || w.stage_since.is_some_and(|t| t >= since) {
            ids.push(w.id.clone());
        }
    }
    let mut cards = if ids.is_empty() { vec![] } else { work::list(r, &WorkQuery { ids, ..Default::default() })? };
    plan::order(&mut cards);
    let touched = r.work_touched()?;
    let acted = r.work_acted()?;
    let mut epics = Vec::new();
    let mut on_plan = BTreeSet::new();
    for mut card in cards {
        card.touched_at = touched.get(&card.work.id).copied();
        work::set_acted(&mut card, &acted);
        let mut children = children_of(r, &card.work.id)?;
        for c in &mut children {
            c.touched_at = touched.get(&c.work.id).copied();
            work::set_acted(c, &acted);
        }
        let parts = super::standing::parts(r, ctx.cfg, ctx.now, &card.work)?.unwrap_or_default();
        let progress = progress(&card, &children, &touched, parts);
        on_plan.insert(card.work.id.clone());
        on_plan.extend(children.iter().map(|c| c.work.id.clone()));
        children.retain(|c| c.work.state != WorkState::Cancelled);
        let proposal = proposals.get(&card.work.id).cloned();
        epics.push(Epic { card, progress, children, proposal });
    }
    Ok((epics, on_plan))
}

fn seen(r: &dyn Reader) -> Result<i64> {
    Ok(r.meta(SEEN_KEY)?.and_then(|v| v.parse().ok()).unwrap_or(0))
}

/// `POST /api/roadmap/seen`: the owner looked at the plan changes up to `seq`. The cursor only moves forward.
pub fn mark_seen(tx: &mut dyn Tx, ctx: &Ctx, seq: i64) -> Result<i64> {
    ctx.as_owner("the plan-change cursor is the owner's")?;
    let seq = seq.clamp(0, tx.last_seq()?).max(seen(tx)?);
    tx.set_meta(SEEN_KEY, &seq.to_string())?;
    Ok(seq)
}

/// Changes to the plan by anyone but the owner after the cursor: on the epics and their children (new, split,
/// cancelled, replanned, or edited where it changes the plan), proposals asked and answered, and any agent's
/// item created straight onto now.
fn changes(r: &dyn Reader, ctx: &Ctx, on_plan: &BTreeSet<String>, seen: i64) -> Result<Vec<Event>> {
    let kinds = [
        ty::WORK_CREATED,
        ty::WORK_DECOMPOSED,
        ty::WORK_CANCELLED,
        ty::WORK_PLANNED,
        ty::WORK_EDITED,
        ty::DECISION_ASKED,
        ty::DECISION_ANSWERED,
    ];
    let events = r.events(&EventQuery {
        kinds: kinds.iter().map(|k| k.to_string()).collect(),
        after_seq: Some(seen),
        since: (seen == 0).then(|| ctx.now.minus(FIRST_LOOK)),
        newest_first: true,
        limit: Some(CHANGES_SCANNED),
        ..Default::default()
    })?;
    let mut out = Vec::new();
    for e in events {
        if e.actor_id == ctx.cfg.me.id {
            continue;
        }
        let planned = e.work_id.as_ref().is_some_and(|w| on_plan.contains(w));
        let keep = match e.kind.as_str() {
            ty::WORK_CREATED => {
                planned
                    || (e.actor_id.starts_with("agent:")
                        && e.data.get("horizon").and_then(|h| h.as_str()) == Some("now"))
            }
            ty::WORK_EDITED => {
                planned
                    && e.data["fields"]
                        .as_array()
                        .is_some_and(|f| f.iter().any(|f| f.as_str().is_some_and(|f| PLAN_FIELDS.contains(&f))))
            }
            ty::DECISION_ASKED | ty::DECISION_ANSWERED => {
                planned
                    && e.decision_id.as_deref().map(|d| super::proposal::stored(r, d)).transpose()?.flatten().is_some()
            }
            _ => planned,
        };
        if keep {
            out.push(e);
            if out.len() == CHANGES_MAX {
                break;
            }
        }
    }
    Ok(out)
}

pub fn overview(r: &dyn Reader, ctx: &Ctx) -> Result<Overview> {
    let since = ctx.now.minus(MOVED_FOR);
    let kinds = [
        ty::WORK_STAGE_CHANGED,
        ty::WORK_STATE_CHANGED,
        ty::PR_MERGED,
        ty::RELEASE_RECORDED,
        ty::WORK_CREATED,
        ty::WORK_CANCELLED,
    ];
    let all = r.events(&EventQuery {
        kinds: kinds.iter().map(|k| k.to_string()).collect(),
        since: Some(since),
        newest_first: true,
        ..Default::default()
    })?;
    // Stage changes say more than state changes; state changes stand in only before stages were recorded.
    let first_stage = all.iter().filter(|e| e.kind == ty::WORK_STAGE_CHANGED).map(|e| e.seq).min();
    let to = |e: &Event| e.data.get("to").and_then(|t| t.as_str()).map(str::to_string);
    let mut moved: Vec<Event> = all
        .into_iter()
        .filter(|e| match e.kind.as_str() {
            ty::WORK_STAGE_CHANGED => to(e).is_some_and(|t| t != "planned" && t != "cancelled"),
            ty::WORK_STATE_CHANGED => {
                first_stage.is_none_or(|s| e.seq < s)
                    && matches!(to(e).as_deref(), Some("in_progress" | "in_review" | "done"))
            }
            _ => true,
        })
        .collect();
    // A merge that moved the item's stage is one move: its stage change says it.
    let caused: BTreeSet<(String, i64)> = moved
        .iter()
        .filter(|e| e.kind == ty::WORK_STAGE_CHANGED)
        .filter_map(|e| Some((e.work_id.clone()?, e.data.get("cause_seq")?.as_i64()?)))
        .collect();
    moved.retain(|e| e.kind != ty::PR_MERGED || !e.work_id.clone().is_some_and(|w| caused.contains(&(w, e.seq))));
    // Merges and openings carry GitHub's time, which can be older than events recorded before them.
    moved.sort_by_key(|e| std::cmp::Reverse((e.ts, e.seq)));
    let mut works = BTreeMap::new();
    for id in moved.iter().filter_map(|e| e.work_id.as_deref()) {
        if !works.contains_key(id)
            && let Some(w) = r.work(id)?
        {
            works.insert(id.to_string(), work_ref(&w));
        }
    }
    let changes = crate::kpi::metrics::read_changes(r)?;
    let week = crate::kpi::insights::week_of(ctx.now);
    let counts = crate::kpi::metrics::counts(r, &changes, week, ctx.now.plus(Duration::from_secs(1)))?;
    let (mut epics, _) = epics(r, ctx, &RoadmapQuery::default())?;
    for e in &mut epics {
        e.children.clear();
    }
    Ok(Overview { at: ctx.now, seq: r.last_seq()?, moved, counts, works, ships: ships(r, ctx)?, epics })
}

fn ship(r: &dyn Reader, pr: Pr) -> Result<ShipPr> {
    let work = match pr.work_id.as_deref() {
        Some(id) => r.work(id)?.as_ref().map(work_ref),
        None => None,
    };
    Ok(ShipPr { pr, work })
}

fn ships(r: &dyn Reader, ctx: &Ctx) -> Result<Ships> {
    let mut services = Vec::new();
    for s in crate::gh::release::status(r, &ctx.cfg.gh)? {
        let mut merged: Vec<Pr> = s.merged_since.into_values().flatten().collect();
        merged.sort_by_key(|p| std::cmp::Reverse(p.merged_at));
        merged.truncate(SHIPS_MAX);
        let merged = merged.into_iter().map(|p| ship(r, p)).collect::<Result<_>>()?;
        services.push(ServiceShips { key: s.key, tag: s.tag, merged });
    }
    let released_repos: BTreeSet<&str> = ctx.cfg.gh.repos.values().map(String::as_str).collect();
    let mut unreleased: Vec<Work> = r
        .works(&WorkQuery { states: vec![WorkState::Done], ..Default::default() })?
        .into_iter()
        .filter(|w| w.released_in.is_none() && w.repo.as_deref().is_some_and(|repo| released_repos.contains(repo)))
        .collect();
    unreleased.sort_by_key(|w| std::cmp::Reverse(w.state_since));
    let done_unreleased = unreleased.iter().take(SHIPS_MAX).map(work_ref).collect();
    let in_review = work::list(
        r,
        &WorkQuery { states: vec![WorkState::InReview], horizons: vec![Horizon::Now], ..Default::default() },
    )?;
    let mut ready_to_merge = Vec::new();
    for c in in_review.iter().filter(|c| c.gates_waiting == 0) {
        let ready = c
            .prs
            .iter()
            .filter(|p| p.state == PrState::Open && p.ci == CiState::Success && p.review == PrReview::Approved);
        for chip in ready {
            if let Some(pr) = r.pr(&chip.url)? {
                ready_to_merge.push(ShipPr { pr, work: Some(work_ref(&c.work)) });
            }
        }
    }
    Ok(Ships { services, done_unreleased, ready_to_merge })
}
