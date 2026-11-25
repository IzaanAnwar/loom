//! The board keeps itself true (CER-493). `loom serve` runs `sweep` after each GitHub sync and on a schedule: every
//! open item whose stored stage or state is behind what its facts say now is set to the facts (`work.checked`, a
//! derived event, so nobody runs anything), claims of sessions that truly ended are released, and items
//! with no act past their stage's normal time are marked stale and their session is asked once for a line. A prod
//! release 12h without prod checks, which no later checked release covers, is told to the room once (CER-506). What
//! it measured is kept in meta `truth`, which the board shows as a quiet freshness mark.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery, Tx, WorkQuery};

pub const KEY: &str = "truth";
const HOUR: u64 = 3600;
/// An item with a fact or an act this recent counts as confirmed.
const CONFIRMED_FOR: Duration = Duration::from_secs(72 * HOUR);
/// A release's prod checks are due this long after it was recorded.
pub const CHECKS_DUE: Duration = Duration::from_secs(12 * HOUR);
/// Older releases are only marked, not told: the first sweep after an upgrade must not flood the room.
const CHECKS_TOLD_WITHIN: Duration = Duration::from_secs(7 * 24 * HOUR);

/// How long a stage normally goes without a fact before the item counts as stale.
fn normal(stage: Stage) -> Option<Duration> {
    Some(Duration::from_secs(match stage {
        Stage::Building => 72 * HOUR,
        Stage::InPr => 120 * HOUR,
        Stage::Merged | Stage::OnQa => 72 * HOUR,
        Stage::QaVerified => 168 * HOUR,
        Stage::Planned | Stage::InProd | Stage::Cancelled => return None,
    }))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Truth {
    pub at: Option<Ts>,
    /// Open items on now.
    pub open: u32,
    /// Of those, with a fact or an act in the last 72 hours.
    pub confirmed: u32,
    /// Items the facts settled differently this run, now fixed.
    pub fixed: Vec<String>,
    /// Items past their stage's normal time with no fact, with the hours since their last one.
    pub stale: BTreeMap<String, u64>,
    /// Claims released because their session ended (or showed no sign of life for a week).
    pub claims_released: u32,
    /// Items the check set to their facts in the last 24 hours.
    #[serde(default)]
    pub corrected_24h: u32,
    /// Releases past `CHECKS_DUE` with no prod checks, none covering them.
    #[serde(default)]
    pub checks_missing: Vec<String>,
}

impl Truth {
    pub fn read(r: &dyn Reader) -> Result<Truth> {
        Ok(r.meta(KEY)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
    }

    /// "8 of 9 active items have news in the last 3 days · 2 corrected today", or None before the first check. When
    /// it was checked is said apart (`at`), so an old check never reads as current.
    pub fn line(&self) -> Option<String> {
        self.at?;
        let mut s = format!("{} of {} active items have news in the last 3 days", self.confirmed, self.open);
        if self.corrected_24h > 0 {
            s.push_str(&format!(" · {} corrected today", self.corrected_24h));
        }
        Some(s)
    }
}

/// Whether an event is a fact about the work or someone's act on it: runs, git, PRs, evidence, releases, deploys,
/// decisions, handoffs and moves. Room messages (loom's own stale nudge included), loom's checks and marks, sync
/// bookkeeping, usage samples, claims and overlaps are not (review B1: they made a stale mark flap off).
pub fn is_fact(kind: &str) -> bool {
    const FACT_PREFIXES: &[&str] =
        &["run.", "git.", "worktree.", "pr.", "evidence.", "release.", "deploy.", "install.", "decision.", "work."];
    FACT_PREFIXES.iter().any(|p| kind.starts_with(p))
        && !matches!(kind, ty::RUN_USAGE | ty::WORK_CHECKED | ty::WORK_STALE | ty::RELEASE_UNCHECKED)
}

/// The newest fact or act on an item.
pub fn last_fact(r: &dyn Reader, id: &str) -> Result<Option<Ts>> {
    let q = EventQuery { work_id: Some(id.to_string()), newest_first: true, limit: Some(400), ..Default::default() };
    Ok(r.events(&q)?.into_iter().find(|e| is_fact(&e.kind)).map(|e| e.ts))
}

/// Claims stay with a silent or paused session (a usage limit can last days); they go when it truly ended, or after
/// a week without a sign of it.
const CLAIMS_KEPT_FOR: u64 = 7 * 24 * HOUR;

fn claims_released(r: &dyn Reader, session: &str, now: Ts) -> Result<bool> {
    let Some(s) = r.session(session)? else { return Ok(true) };
    let quiet = now.secs_since(s.last_seen_at).max(0) as u64;
    let paused = s.end_reason.as_deref().is_some_and(|r| r.contains("usage") || r.contains("limit"));
    Ok((s.ended_at.is_some() && !paused) || quiet > CLAIMS_KEPT_FOR)
}

/// One pass. `fix` false is the debug audit (`loom audit board`): it measures and changes nothing.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx, fix: bool) -> Result<Truth> {
    let mut t = Truth { at: Some(ctx.now), ..Default::default() };
    let open = vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview];
    let items = tx.works(&WorkQuery { states: open, ..Default::default() })?;
    for w in &items {
        if let Some((stage, state)) = crate::domain::project::verdict(&*tx, ctx.cfg, &w.id, ctx.now)? {
            t.fixed.push(w.id.clone());
            if fix {
                let data =
                    json!({"from": {"stage": w.stage, "state": w.state}, "to": {"stage": stage, "state": state}});
                emit(tx, ctx, ctx.event(ty::WORK_CHECKED).work(Some(&w.id)).data(data))?;
            }
        }
    }
    let now_items = tx.works(&WorkQuery {
        states: vec![WorkState::Todo, WorkState::InProgress, WorkState::InReview],
        horizons: vec![Horizon::Now],
        ..Default::default()
    })?;
    let live_runs: std::collections::BTreeSet<String> = tx
        .runs(&RunQuery { states: super::live_states(), ..Default::default() })?
        .into_iter()
        .filter_map(|r| r.work_id)
        .collect();
    for w in &now_items {
        t.open += 1;
        let last = last_fact(&*tx, &w.id)?;
        let age = last.map(|l| ctx.now.secs_since(l).max(0) as u64);
        if age.is_some_and(|a| a < CONFIRMED_FOR.as_secs()) || live_runs.contains(&w.id) {
            t.confirmed += 1;
        }
        if let (Some(limit), Some(a)) = (normal(w.stage), age)
            && a > limit.as_secs()
            && !live_runs.contains(&w.id)
        {
            t.stale.insert(w.id.clone(), a / HOUR);
            if fix {
                ask_owner(tx, ctx, w, a / HOUR)?;
            }
        }
    }
    for c in tx.claims(None)? {
        if claims_released(&*tx, &c.session_id, ctx.now)? {
            t.claims_released += 1;
            if fix {
                tx.delete_claim(c.kind, &c.target)?;
                let ev = ctx
                    .event(ty::CLAIM_RELEASED)
                    .session(Some(&c.session_id))
                    .subject(c.target.clone())
                    .data(json!({"kind": c.kind, "reason": "its session ended"}));
                emit(tx, ctx, ev)?;
            }
        }
    }
    t.checks_missing = checks_missing(tx, ctx, fix)?;
    let day_ago = ctx.now.minus(Duration::from_secs(24 * HOUR));
    let checked = EventQuery { kinds: vec![ty::WORK_CHECKED.into()], since: Some(day_ago), ..Default::default() };
    t.corrected_24h = tx.events(&checked)?.len() as u32;
    if fix {
        tx.set_meta(KEY, &serde_json::to_string(&t)?)?;
    }
    Ok(t)
}

/// Asks the session that last worked on a stale item, once per stale episode, for a one-line update in its handoff.
fn ask_owner(tx: &mut dyn Tx, ctx: &Ctx, w: &Work, hours: u64) -> Result<()> {
    let runs = tx.runs(&RunQuery { work_id: Some(w.id.clone()), ..Default::default() })?;
    let Some(session) = runs.iter().rev().find_map(|r| r.session_id.clone()) else { return Ok(()) };
    if super::claim::session_live(&*tx, &session, ctx.now)?.is_none() {
        return Ok(());
    }
    let key = format!("truth.asked:{}:{}", w.id, w.stage_since.map(|t| t.to_string()).unwrap_or_default());
    if tx.has_dedupe(&key)? {
        return Ok(());
    }
    let text = format!(
        "{} \"{}\" shows {} with no fact for {hours}h. One line in its handoff says where it stands (`loom work handoff {} \
         -m \"...\"`), or say it is paused or done.",
        w.id,
        w.title,
        w.stage.words(),
        w.id
    );
    let post = super::msg::Post { to: Some(session), text, work: Some(w.id.clone()), ..Default::default() };
    if super::msg::post(tx, ctx, &post).is_ok() {
        emit(tx, ctx, ctx.event(ty::WORK_STALE).work(Some(&w.id)).data(json!({"hours": hours})).dedupe(key))?;
    }
    Ok(())
}

/// The releases whose prod checks are overdue (D-642): recorded `CHECKS_DUE` ago, not verified and covered by no later
/// checked release. With `fix`, the room hears of each recent one that items wait on, once: the session that
/// recorded it, or everyone for one the sync detected. No decision is opened; the board only marks the release.
pub fn checks_missing(tx: &mut dyn Tx, ctx: &Ctx, fix: bool) -> Result<Vec<String>> {
    let checked = crate::domain::project::checked_releases(&*tx, i64::MAX - 1)?;
    let recorded = tx.events(&EventQuery { kinds: vec![ty::RELEASE_RECORDED.into()], ..Default::default() })?;
    let mut missing = Vec::new();
    for rel in tx.releases()? {
        let age = ctx.now.secs_since(rel.recorded_at).max(0) as u64;
        if checked.contains(&rel.id) || age < CHECKS_DUE.as_secs() {
            continue;
        }
        missing.push(rel.id.clone());
        let key = format!("{}:{}", ty::RELEASE_UNCHECKED, rel.id);
        if !fix || age > CHECKS_TOLD_WITHIN.as_secs() || tx.has_dedupe(&key)? {
            continue;
        }
        let mut waiting = Vec::new();
        for id in &rel.work_ids {
            if tx.work(id)?.is_some_and(|w| !matches!(w.state, WorkState::Done | WorkState::Cancelled)) {
                waiting.push(id.clone());
            }
        }
        if waiting.is_empty() {
            continue;
        }
        let by =
            recorded.iter().find(|e| e.subject.as_deref() == Some(rel.id.as_str())).and_then(|e| e.session_id.clone());
        let to = match by.map(|s| tx.session(&s)).transpose()?.flatten() {
            Some(s) => s.name.unwrap_or(s.id),
            None => "all".to_string(),
        };
        let tags: Vec<String> = rel.tags.iter().map(|(k, t)| format!("{k} {t}")).collect();
        let text = format!(
            "{} ({}) has had no prod checks for {}h, and no later release of its services passed any. Waiting on it: \
             {}. Run the prod checks, fill templates/release.md, then `loom release verify {} --file checks.md`.",
            rel.id,
            tags.join(", "),
            age / HOUR,
            waiting.join(", "),
            rel.id
        );
        let post = super::msg::Post { to: Some(to.clone()), text, ..Default::default() };
        if super::msg::post(tx, ctx, &post).is_ok() {
            let ev = ctx
                .event(ty::RELEASE_UNCHECKED)
                .subject(rel.id.as_str())
                .data(json!({"hours": age / HOUR, "work_ids": waiting, "to": to}))
                .dedupe(key);
            emit(tx, ctx, ev)?;
        }
    }
    Ok(missing)
}
