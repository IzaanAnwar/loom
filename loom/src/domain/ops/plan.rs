//! The horizon: what is on now (the board, `next`), what comes next or later (the Planned page), and the open
//! GitHub issues no item links to yet.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit, need_work, work};
use crate::clock::Ts;
use crate::domain::derive;
use crate::domain::event::ty;
use crate::domain::input::WorkCreate;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, IssueQuery, Reader, RunQuery, Tx, WorkQuery};

/// A backlog item on now stays on the board this long after it was last touched, unless it is triaged.
pub const BOARD_TOUCHED: Duration = Duration::from_secs(14 * 86_400);
/// A planned item untouched this long is stale.
pub const STALE_AFTER: Duration = Duration::from_secs(60 * 86_400);

/// `GET /api/planned`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Planned {
    pub at: Ts,
    /// Backlog items on now the board leaves out: untriaged and untouched for `BOARD_TOUCHED`.
    pub now_off_board: Vec<WorkCard>,
    /// In the owner's order (rank, then priority, then age).
    pub next: Vec<WorkCard>,
    pub later: Vec<WorkCard>,
    /// Open issues in the `[gh.repos]` repos that no item links to, newest first.
    pub issues: Vec<GhIssue>,
    /// Of `issues`, those untouched on GitHub for `STALE_AFTER`: the owner parks them in one go.
    #[serde(default)]
    pub stale_issues: Vec<String>,
    /// Builder slots free now, and how each next or later item fits them.
    #[serde(default)]
    pub free_slots: u32,
    #[serde(default)]
    pub fits: BTreeMap<String, PlanFit>,
    pub issues_synced_at: Option<Ts>,
}

/// How a planned item fits the builder slots free now: the lanes it needs (its open children, or one), what it
/// waits on first, and whether it could start now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanFit {
    pub size: u32,
    pub deps: Vec<String>,
    pub fits: bool,
}

fn fits(r: &dyn Reader, ctx: &Ctx, cards: &[&WorkCard]) -> Result<(u32, BTreeMap<String, PlanFit>)> {
    let live =
        r.runs(&RunQuery { kind: Some(RunKind::Builder), states: super::live_states(), ..Default::default() })?;
    let free = super::capacity::builders_limit(r, ctx.cfg)?.saturating_sub(live.len() as u32);
    let mut open_children: BTreeMap<String, u32> = BTreeMap::new();
    for w in r.works(&WorkQuery::default())?.into_iter().filter(|w| !w.stage.is_terminal()) {
        if let Some(p) = w.parent_id {
            *open_children.entry(p).or_default() += 1;
        }
    }
    let mut out = BTreeMap::new();
    for c in cards {
        let size = open_children.get(&c.work.id).copied().unwrap_or(1).max(1);
        let deps: Vec<String> = c
            .work
            .blocked_reasons
            .iter()
            .filter_map(|b| match b {
                BlockReason::Dep { work_id, .. } | BlockReason::After { work_id, .. } => Some(work_id.clone()),
                _ => None,
            })
            .collect();
        let fits = deps.is_empty() && size <= free;
        out.insert(c.work.id.clone(), PlanFit { size, deps, fits });
    }
    Ok((free, out))
}

/// Whether a backlog card on now shows on the board: triaged (a priority, or the owner put it on now or moved
/// it) or touched within `BOARD_TOUCHED`.
pub fn on_board(r: &dyn Reader, ctx: &Ctx, card: &WorkCard) -> Result<bool> {
    if card.work.priority != Priority::None {
        return Ok(true);
    }
    if card.touched_at.is_some_and(|t| t >= ctx.now.minus(BOARD_TOUCHED)) {
        return Ok(true);
    }
    let owner_acts = r.events(&EventQuery {
        kinds: vec![ty::WORK_PLANNED.to_string(), ty::WORK_MOVED.to_string()],
        work_id: Some(card.work.id.clone()),
        ..Default::default()
    })?;
    Ok(owner_acts.iter().any(|e| !e.actor_id.contains(':')))
}

/// Sets the horizon (and the place within it). Work in progress or further along stays on now; putting an item
/// on now is the owner's, so agents plan only next and later.
pub fn plan(tx: &mut dyn Tx, ctx: &Ctx, id: &str, to: Horizon, rank: Option<f64>) -> Result<Work> {
    let w = need_work(tx, id)?;
    if w.state == WorkState::Cancelled {
        return Err(Error::refused(format!("{id} is cancelled")));
    }
    if derive::always_now(w.state) && to != Horizon::Now {
        return Err(Error::refused(format!(
            "{id} is {}: work in progress or further along stays on now",
            w.state.as_str().replace('_', " ")
        )));
    }
    if rank.is_some_and(|r| !r.is_finite()) {
        return Err(Error::usage("a rank is a finite number"));
    }
    let owner_ctx;
    let ctx = if to == Horizon::Now && w.horizon != Horizon::Now && !ctx.is_human() {
        owner_ctx = ctx.as_owner(&format!(
            "putting {id} on now is the owner's (the board and `loom next` follow it); plan next or later, \
             or ask with `loom decide ask`"
        ))?;
        &owner_ctx
    } else {
        ctx
    };
    let rank = rank.or(if w.horizon == to { w.plan_rank } else { None });
    if w.horizon == to && w.plan_rank == rank {
        return Ok(w);
    }
    let mut ev = ctx.event(ty::WORK_PLANNED).work(Some(id)).data(json!({"from": w.horizon, "to": to, "rank": rank}));
    if ctx.notifies() && w.horizon != to {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    need_work(tx, id)
}

/// Horizon, then the owner's rank, then priority, then age.
pub(super) fn order(cards: &mut [WorkCard]) {
    cards.sort_by(|a, b| {
        let rank = |c: &WorkCard| c.work.plan_rank.unwrap_or(f64::INFINITY);
        a.work
            .horizon
            .cmp(&b.work.horizon)
            .then(rank(a).total_cmp(&rank(b)))
            .then(a.work.priority.cmp(&b.work.priority))
            .then(a.work.created_at.cmp(&b.work.created_at))
            .then(a.work.id.cmp(&b.work.id))
    });
}

pub fn planned(r: &dyn Reader, ctx: &Ctx) -> Result<Planned> {
    let touched = r.work_touched()?;
    let open = vec![WorkState::Backlog, WorkState::Todo];
    let cards = |horizon: Horizon| -> Result<Vec<WorkCard>> {
        let q = WorkQuery { states: open.clone(), horizons: vec![horizon], ..Default::default() };
        let mut out = work::list(r, &q)?;
        for c in &mut out {
            c.touched_at = touched.get(&c.work.id).copied();
            c.stale = horizon != Horizon::Now && c.touched_at.unwrap_or(c.work.created_at) < ctx.now.minus(STALE_AFTER);
        }
        order(&mut out);
        Ok(out)
    };
    let mut now_off_board = Vec::new();
    for c in cards(Horizon::Now)? {
        if c.work.state == WorkState::Backlog && !on_board(r, ctx, &c)? {
            now_off_board.push(c);
        }
    }
    let issues = untriaged(r, ctx)?;
    let (next, later) = (cards(Horizon::Next)?, cards(Horizon::Later)?);
    let (free_slots, fits) = fits(r, ctx, &next.iter().chain(&later).collect::<Vec<_>>())?;
    Ok(Planned {
        at: ctx.now,
        now_off_board,
        next,
        later,
        free_slots,
        fits,
        stale_issues: stale(&issues, ctx.now),
        issues,
        issues_synced_at: r.issues_synced_at()?,
    })
}

fn stale(issues: &[GhIssue], now: Ts) -> Vec<String> {
    issues.iter().filter(|i| i.updated_at < now.minus(STALE_AFTER)).map(|i| i.reference.clone()).collect()
}

/// When the owner last parked each issue.
fn parked(r: &dyn Reader) -> Result<std::collections::BTreeMap<String, Ts>> {
    let mut out = std::collections::BTreeMap::new();
    for e in r.events(&EventQuery { kinds: vec![ty::ISSUE_PARKED.into()], ..Default::default() })? {
        for x in e.data.get("refs").and_then(|v| v.as_array()).into_iter().flatten() {
            if let Some(reference) = x.as_str() {
                out.insert(reference.to_string(), e.ts);
            }
        }
    }
    Ok(out)
}

/// Parks untriaged issues (the given ones, or every stale one): they leave the Planned page until GitHub shows a
/// change on them. The owner's call, like planning one.
pub fn park_issues(tx: &mut dyn Tx, ctx: &Ctx, refs: &[String]) -> Result<Vec<String>> {
    let ctx = &ctx.as_owner("only the owner parks GitHub issues")?;
    let open = untriaged(tx, ctx)?;
    let refs: Vec<String> = if refs.is_empty() {
        stale(&open, ctx.now)
    } else {
        let known: BTreeSet<&str> = open.iter().map(|i| i.reference.as_str()).collect();
        let mut out = Vec::new();
        for r in refs {
            let reference = super::issue::parse_ref(r)?;
            if !known.contains(reference.as_str()) {
                return Err(Error::usage(format!("{reference} is not an untriaged issue")));
            }
            out.push(reference);
        }
        out
    };
    if !refs.is_empty() {
        emit(tx, ctx, ctx.event(ty::ISSUE_PARKED).data(json!({"refs": refs})))?;
    }
    Ok(refs)
}

/// Open issues in the configured repos that no item links to: no issue link, no imported item, no synced link.
pub fn untriaged(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<GhIssue>> {
    let parked = parked(r)?;
    let repos: BTreeSet<String> = ctx.cfg.gh.repo_names().iter().map(|n| format!("{}/{n}", ctx.cfg.gh.owner)).collect();
    let mut linked: BTreeSet<String> = r.issue_links(None)?.into_iter().map(|l| l.reference).collect();
    linked.extend(
        r.works(&WorkQuery::default())?
            .into_iter()
            .filter(|w| w.ext_source == Some(ExtSource::Github))
            .filter_map(|w| w.ext_ref),
    );
    let mut out: Vec<GhIssue> = r
        .issues(&IssueQuery { state: Some(IssueState::Open), ..Default::default() })?
        .into_iter()
        .filter(|i| repos.contains(&i.repo) && i.work_id.is_none() && !linked.contains(&i.reference))
        .filter(|i| parked.get(&i.reference).is_none_or(|at| i.updated_at > *at))
        .collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(a.reference.cmp(&b.reference)));
    Ok(out)
}

/// "Plan it": a new item for an untriaged issue, linked to it (so loom writes back when it is done or released).
/// The owner's, like any issue link.
pub fn plan_issue(tx: &mut dyn Tx, ctx: &Ctx, issue: &str, horizon: Option<Horizon>) -> Result<WorkCreated> {
    let ctx = &ctx.as_owner("only the owner plans a GitHub issue (loom writes back to linked issues)")?;
    let reference = super::issue::parse_ref(issue)?;
    let Some(i) = tx.issue(&reference)? else {
        return Err(Error::usage(format!("{reference} is not synced yet; `loom sync gh` reads open issues")));
    };
    if let Some(l) = tx.issue_links(None)?.into_iter().find(|l| l.reference == reference) {
        return Err(Error::usage(format!("{reference} is already planned as {}", l.work_id)));
    }
    let has = |names: &[&str]| i.labels.iter().any(|l| names.iter().any(|n| l.eq_ignore_ascii_case(n)));
    let kind = if has(&["bug"]) {
        WorkType::Bug
    } else if has(&["docs", "documentation"]) {
        WorkType::Docs
    } else {
        WorkType::Feature
    };
    let repo = i.repo.rsplit('/').next().unwrap_or(&i.repo).to_string();
    let created = work::create(
        tx,
        ctx,
        &WorkCreate {
            title: i.title.clone(),
            body_md: format!("From [{reference}]({}).\n", i.url),
            kind: Some(kind),
            repo: Some(repo),
            state: Some(WorkState::Backlog),
            horizon: Some(horizon.unwrap_or(Horizon::Next)),
            ..Default::default()
        },
    )?;
    super::issue::link(tx, ctx, &created.work.id, &reference)?;
    Ok(created)
}
