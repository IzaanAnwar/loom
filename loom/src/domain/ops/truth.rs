//! The board keeps itself true (CER-493). `loom serve` runs `sweep` after each GitHub sync and on a schedule: every
//! open item whose stored stage or state is behind what its facts say now is set to the facts (`work.checked`, a
//! derived event, so nobody runs anything), claims of sessions that truly ended are released, and items
//! with no act past their stage's normal time are marked stale and their session is asked once for a line. A prod
//! release 12h without prod checks, which no later checked release covers, is told to the room once (CER-506). What
//! it measured is kept in meta `truth`, which the board shows as a quiet freshness mark.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, RunQuery, Tx, WorkQuery};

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

    /// "33 items quiet 3+ days · 2 corrected today" (CER-645: what needs a look, not what is fine), or None before
    /// the first check. When it was checked is said apart (`at`), so an old check never reads as current.
    pub fn line(&self) -> Option<String> {
        self.at?;
        let quiet = self.open.saturating_sub(self.confirmed);
        let mut s = match quiet {
            0 => format!("all {} active items have news in the last 3 days", self.open),
            1 => "1 item quiet 3+ days".to_string(),
            n => format!("{n} items quiet 3+ days"),
        };
        if self.corrected_24h > 0 {
            s.push_str(&format!(" · {} corrected today", self.corrected_24h));
        }
        Some(s)
    }
}

/// Whether an event is a fact about the work or someone's act on it: runs, git, PRs, evidence, releases, deploys,
/// decisions, handoffs and moves. Room messages (loom's own stale nudge included), loom's checks and marks, sync
/// bookkeeping, usage samples, claims and overlaps are not (they made a stale mark flap off), nor (CER-784)
/// a release carried to a renamed `[gh.repos]` key: config bookkeeping, not news about any item.
pub fn is_fact(kind: &str) -> bool {
    const FACT_PREFIXES: &[&str] =
        &["run.", "git.", "worktree.", "pr.", "evidence.", "release.", "deploy.", "install.", "decision.", "work."];
    FACT_PREFIXES.iter().any(|p| kind.starts_with(p))
        && !matches!(
            kind,
            ty::RUN_USAGE
                | ty::WORK_CHECKED
                | ty::WORK_STALE
                | ty::WORK_HANDOFF_DRAFT
                | ty::RELEASE_UNCHECKED
                | ty::RELEASE_KEY_RENAMED
        )
}

/// Every event kind `is_fact` counts, so a read asks the store for facts alone (review S8: not the newest few
/// hundred events, filtered after, which a busy item's sync bookkeeping pushed its last fact out of).
pub const FACT_KINDS: &[&str] = &[
    ty::RUN_STARTED, ty::RUN_QUEUED, ty::RUN_REFUSED, ty::RUN_BOUND, ty::RUN_CHECK_STARTED, ty::RUN_CHECK_FINISHED,
    ty::RUN_ERROR, ty::RUN_ENDED, ty::RUN_LOST, ty::RUN_REVIVED, ty::RUN_REOPENED, ty::RUN_RESUMED, ty::WORK_CREATED,
    ty::WORK_EDITED, ty::WORK_MOVED, ty::WORK_STATE_CHANGED, ty::WORK_STAGE_CHANGED, ty::WORK_BLOCKED,
    ty::WORK_UNBLOCKED, ty::WORK_CANCELLED, ty::WORK_COMMENTED, ty::WORK_DECOMPOSED, ty::WORK_PLANNED,
    ty::WORK_HANDOFF, ty::WORK_ORDERED, ty::EVIDENCE_ADDED, ty::EVIDENCE_SUPERSEDED, ty::DECISION_ASKED,
    ty::DECISION_ANSWERED, ty::DECISION_DONE, ty::DECISION_DROPPED, ty::DECISION_REVIEWED, ty::DECISION_STAGED,
    ty::DECISION_SUPERSEDED, ty::DECISION_CONFLICT, ty::DECISION_JOINED, ty::DECISION_SHARED, ty::DECISION_REWORDED,
    ty::DECISION_WAITING, ty::DECISION_DISTINCT, ty::DECISION_NOTED, ty::DECISION_CHECKED, ty::DECISION_EXPLAIN,
    ty::PR_LINKED, ty::PR_OPENED, ty::PR_UPDATED, ty::PR_MERGED, ty::PR_CLOSED, ty::PR_UNLINKED, ty::PR_LINK_PROPOSED,
    ty::PR_LINK_DISMISSED, ty::PR_CI, ty::PR_JIRA_NOTED, ty::PR_JIRA_NOTE_FAILED, ty::DEPLOY_FINISHED,
    ty::RELEASE_RECORDED, ty::RELEASE_VERIFIED, ty::RELEASE_AMENDED, ty::RELEASE_UNLINKED, ty::RELEASE_MERGED,
    ty::INSTALL_RECORDED, ty::GIT_COMMIT, ty::GIT_PUSH, ty::WORKTREE_ADDED,
];

/// The newest fact or act on an item, leaving out the kinds in `skip`.
pub fn last_fact_event(r: &dyn Reader, id: &str, skip: &[&str]) -> Result<Option<Event>> {
    let kinds = FACT_KINDS.iter().filter(|k| !skip.contains(k)).map(|k| k.to_string()).collect();
    let q = EventQuery { work_id: Some(id.to_string()), kinds, newest_first: true, limit: Some(1), ..Default::default() };
    Ok(r.events(&q)?.into_iter().next())
}

/// Facts that only echo another fact (a stage or state the projection moved): never news of their own, so an item's
/// last fact is the act behind them, on Home, the board and its stale check alike.
pub const ECHOES: &[&str] = &[ty::WORK_STATE_CHANGED, ty::WORK_STAGE_CHANGED];

/// The newest fact or act on an item.
pub fn last_fact(r: &dyn Reader, id: &str) -> Result<Option<Ts>> {
    Ok(last_fact_event(r, id, ECHOES)?.map(|e| e.ts))
}

/// CER-645: an item that reads as quiet, the one definition Home's "N items quiet 3+ days" and the board's Quiet
/// filter share: on the Now horizon and not finished (todo, in progress, in review), nothing running on it, and no
/// fact for `CONFIRMED_FOR` (or none at all).
pub fn is_quiet(w: &Work, last: Option<Ts>, running: bool, now: Ts) -> bool {
    let watched = matches!(w.state, WorkState::Todo | WorkState::InProgress | WorkState::InReview) && w.horizon == Horizon::Now;
    watched && !running && last.is_none_or(|l| now.secs_since(l).max(0) as u64 >= CONFIRMED_FOR.as_secs())
}

/// Claims stay with a session paused by a usage limit (it can last days) for a week; they go when a session truly
/// ended, or (CER-645) after two quiet days of any other session, so a card never names an owner long gone, unless
/// that session still waits on something (review S5): a question it asked that is open, or a PR it holds with an open
/// gate. Why they went, in words; None: they stay.
const CLAIMS_KEPT_FOR: u64 = 7 * 24 * HOUR;
pub const QUIET_CLAIMS_KEPT_FOR: u64 = 48 * HOUR;
pub const QUIET_RELEASE: &str = "its session was quiet for two days with nothing waiting on it";

fn claims_released(r: &dyn Reader, session: &str, now: Ts, waiting: &BTreeSet<String>) -> Result<Option<&'static str>> {
    let Some(s) = r.session(session)? else { return Ok(Some("its session is gone")) };
    let quiet = now.secs_since(s.last_seen_at).max(0) as u64;
    let paused = s.end_reason.as_deref().is_some_and(|r| r.contains("usage") || r.contains("limit"));
    if s.ended_at.is_some() && !paused {
        return Ok(Some("its session ended"));
    }
    if quiet > CLAIMS_KEPT_FOR {
        return Ok(Some("its session was quiet for a week"));
    }
    if !paused && quiet > QUIET_CLAIMS_KEPT_FOR && !waiting.contains(session) {
        return Ok(Some(QUIET_RELEASE));
    }
    Ok(None)
}

/// The sessions still waiting on something: an open question they asked, or a PR they hold with an open gate, or a
/// merge gate someone else passed, dropped or held that still waits on the owner (re-review nit).
fn sessions_waiting(r: &dyn Reader, ctx: &Ctx, claims: &[Claim]) -> Result<BTreeSet<String>> {
    let mut open = r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
    open.extend(super::home::passed_without_owner(r, ctx)?);
    let mut out: BTreeSet<String> = open.iter().filter_map(|d| d.asked_by_session.clone()).collect();
    let mut gated: BTreeSet<String> = BTreeSet::new();
    for d in open.iter().filter(|d| d.gate_for.is_some()) {
        match (super::gate::pr_of(&d.unblocks), d.state, d.work_id.as_deref()) {
            (Some(url), _, _) => {
                gated.insert(url.to_string());
            }
            // An agent-asked gate naming no PR holds its item's open PRs.
            (None, s, Some(w)) if s != DecisionState::Open => {
                let q = PrQuery { work_id: Some(w.to_string()), states: vec![PrState::Open, PrState::Draft], ..Default::default() };
                gated.extend(r.prs(&q)?.into_iter().map(|p| p.url));
            }
            _ => {}
        }
    }
    for c in claims.iter().filter(|c| c.kind == ClaimKind::Pr && gated.contains(&c.target)) {
        out.insert(c.session_id.clone());
    }
    Ok(out)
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
        if !is_quiet(w, last, live_runs.contains(&w.id), ctx.now) {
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
    let claims = tx.claims(None)?;
    let waiting = sessions_waiting(&*tx, ctx, &claims)?;
    for c in claims {
        if let Some(reason) = claims_released(&*tx, &c.session_id, ctx.now, &waiting)? {
            t.claims_released += 1;
            if fix {
                tx.delete_claim(c.kind, &c.target)?;
                let ev = ctx
                    .event(ty::CLAIM_RELEASED)
                    .session(Some(&c.session_id))
                    .subject(c.target.clone())
                    .data(json!({"kind": c.kind, "reason": reason}));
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
/// checked release. With `fix`, the room hears once of each recent one that items wait on, in at most one message per
/// sweep: to the session that recorded them all, else everyone (a release the sync detected has no session). No
/// decision is opened; the board only marks the release.
pub fn checks_missing(tx: &mut dyn Tx, ctx: &Ctx, fix: bool) -> Result<Vec<String>> {
    let checked = crate::domain::project::checked_releases(&*tx, i64::MAX - 1)?;
    let recorded = tx.events(&EventQuery { kinds: vec![ty::RELEASE_RECORDED.into()], ..Default::default() })?;
    let mut missing = Vec::new();
    let mut tell: Vec<(Release, u64, Vec<String>, Option<String>)> = Vec::new();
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
        let by = match by.map(|s| tx.session(&s)).transpose()?.flatten() {
            Some(s) => Some(s.name.unwrap_or(s.id)),
            None => None,
        };
        tell.push((rel, age, waiting, by));
    }
    if tell.is_empty() {
        return Ok(missing);
    }
    let to = match tell[0].3.clone() {
        Some(s) if tell.iter().all(|t| t.3.as_deref() == Some(s.as_str())) => s,
        _ => "all".to_string(),
    };
    let line = |(rel, age, waiting, _): &(Release, u64, Vec<String>, Option<String>)| {
        let tags: Vec<String> = rel.tags.iter().map(|(k, t)| format!("{k} {t}")).collect();
        (format!("{} ({})", rel.id, tags.join(", ")), age / HOUR, waiting.join(", "), rel.id.clone())
    };
    let text = match tell.as_slice() {
        [one] => {
            let (name, hours, waiting, id) = line(one);
            format!(
                "{name} has had no prod checks for {hours}h, and no later release of its services passed any. Waiting \
                 on it: {waiting}. Run the prod checks, fill templates/release.md, then `loom release verify {id} --file \
                 checks.md`."
            )
        }
        many => {
            let mut t = format!(
                "{} releases have had no prod checks for 12h or more, and no later release of their services passed any:",
                many.len()
            );
            for one in many {
                let (name, hours, waiting, id) = line(one);
                t.push_str(&format!(
                    "\n- {name}, {hours}h; waiting on it: {waiting}; `loom release verify {id} --file checks.md`"
                ));
            }
            t.push_str("\nRun the prod checks and fill templates/release.md for each.");
            t
        }
    };
    let post = super::msg::Post { to: Some(to.clone()), text, ..Default::default() };
    if super::msg::post(tx, ctx, &post).is_ok() {
        for (rel, age, waiting, _) in &tell {
            let ev = ctx
                .event(ty::RELEASE_UNCHECKED)
                .subject(rel.id.as_str())
                .data(json!({"hours": age / HOUR, "work_ids": waiting, "to": to}))
                .dedupe(format!("{}:{}", ty::RELEASE_UNCHECKED, rel.id));
            emit(tx, ctx, ev)?;
        }
    }
    Ok(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every fact kind loom emits is in `FACT_KINDS`, and nothing else is.
    #[test]
    fn the_fact_kinds_are_every_fact_and_only_facts() {
        let src = include_str!("../event.rs");
        let ty = &src[src.find("pub mod ty").unwrap()..];
        let ty = &ty[..ty.find("\n}\n").unwrap()];
        let mut kinds = Vec::new();
        for line in ty.lines().map(str::trim).filter(|l| l.starts_with("pub const ") && l.contains(": &str = \"")) {
            let v = line.split('"').nth(1).unwrap();
            kinds.push(v.to_string());
        }
        assert!(kinds.len() > 100, "{}", kinds.len());
        for k in &kinds {
            assert_eq!(is_fact(k), FACT_KINDS.contains(&k.as_str()), "{k}");
        }
        for k in FACT_KINDS {
            assert!(kinds.iter().any(|x| x == k), "{k}");
        }
    }
}
