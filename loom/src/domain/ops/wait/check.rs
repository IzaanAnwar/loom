//! What a wait's trigger shows now, and when it happened: the time loom recorded for it, or the time of the
//! observation that shows it (`super` says which counts against the deadline).

use serde_json::Value;

use super::settle::Probes;
use super::{Found, HEAD_SETTLE, HELD_AFTER, PinnedBy, Trigger, Wait, same, seen_key, short};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::*;
use crate::domain::ops::{desk, msg, room};
use crate::error::Result;
use crate::gh::snapshot::{only_cancelled, stored_state};
use crate::gh::sync::commit_seen_key;
use crate::store::{EventQuery, Reader};

/// A trigger that happened: what it found, and when.
pub(super) struct Happened {
    pub found: Found,
    pub at: Ts,
}

impl Happened {
    fn new(outcome: &str, detail: impl Into<String>, at: Ts) -> Option<Happened> {
        Some(Happened { found: Found { outcome: outcome.into(), detail: detail.into() }, at })
    }
}

/// What `w`'s trigger shows at `now`, or `None` while it has not happened (or loom has no fresh enough look).
pub(super) fn happened(r: &dyn Reader, cfg: &Config, w: &Wait, probes: &Probes, now: Ts) -> Result<Option<Happened>> {
    Ok(match &w.trigger {
        Trigger::Ci { pr, head } => on_pr(r, w, pr, head, Some(now))?,
        Trigger::Head { pr, head } => on_pr(r, w, pr, head, None)?,
        Trigger::Ask { decision } => r.decision(decision)?.filter(|d| d.state != DecisionState::Open).and_then(|d| {
            let detail = d.answer.clone().unwrap_or_else(|| format!("{decision} {}", d.state.as_str()));
            Happened::new(d.state.as_str(), detail, d.answered_at.or(d.closed_at).unwrap_or(now))
        }),
        Trigger::Reply { message } => answer(r, cfg, w, message)?
            .and_then(|m| Happened::new("replied", format!("{} answers {message}: `loom room show {0}`", m.id), m.at)),
        Trigger::Process { .. } | Trigger::Port { .. } => on_machine(&w.trigger, probes),
        Trigger::Timer { at } => (now >= *at).then(|| Happened::new("due", format!("{at} came"), *at)).flatten(),
        Trigger::Unknown => None,
    })
}

/// What a process or port trigger shows in `probes`, which hold the whole truth for it.
pub(super) fn on_machine(trigger: &Trigger, probes: &Probes) -> Option<Happened> {
    match trigger {
        Trigger::Process { pid } => probes
            .running(*pid)
            .filter(|running| !running)
            .and_then(|_| Happened::new("exited", format!("process {pid} exited"), probes.at)),
        Trigger::Port { port } => probes
            .listening(*port)
            .filter(|listening| *listening)
            .and_then(|_| Happened::new("listening", format!("port {port} listens"), probes.at)),
        _ => None,
    }
}

/// The PR's row, when loom synced it at or after the wait's `fresh_from`.
pub(super) fn fresh_pr(r: &dyn Reader, w: &Wait, url: &str) -> Result<Option<Pr>> {
    Ok(r.pr(url)?.filter(|p| w.fresh_from.is_none_or(|from| p.synced_at >= from)))
}

/// What a CI or head wait's PR shows, seen at its sync. A merge or a close ends it. On the pinned commit a CI wait
/// ends when that commit's CI does. Any other head is a move, whoever pushed it, once GitHub has shown the pin
/// (`sighted`) or on a row synced `HEAD_SETTLE` after the arm; before that it may be GitHub not yet showing a push.
/// `ci_at`: the time a CI wait is judged at; None for a head wait.
fn on_pr(r: &dyn Reader, w: &Wait, url: &str, pin: &str, ci_at: Option<Ts>) -> Result<Option<Happened>> {
    let Some(p) = fresh_pr(r, w, url)? else { return Ok(None) };
    match p.state {
        PrState::Merged => return Ok(Happened::new("merged", format!("{} merged", p.url), p.synced_at)),
        PrState::Closed => return Ok(Happened::new("closed", format!("{} closed", p.url), p.synced_at)),
        _ => {}
    }
    let Some(head) = p.head_sha.as_deref() else { return Ok(None) };
    if same(head, pin) {
        return Ok(ci_at.and_then(|now| ci_finished(&p, w, now)));
    }
    let settled = p.synced_at >= w.armed_at.plus(HEAD_SETTLE);
    if !settled && !sighted(r, w, &p)? {
        return Ok(None);
    }
    let detail = format!("{} moved from {} to {}", p.url, short(pin), short(head));
    Ok(Happened::new("moved", detail, p.synced_at))
}

/// Whether GitHub has shown `w`'s pinned commit since the wait was armed: the pin was GitHub's own read, a settle saw
/// it as the head (`wait.seen`), or the sync recorded it among the PR's commits (`commit.seen`, whenever: a commit
/// GitHub lists on the PR is one the branch has had; found by its full sha, so a short `--head` is sighted only as
/// the head). Both are read on the dedupe key's unique index: this runs on every settle while the wait waits.
fn sighted(r: &dyn Reader, w: &Wait, p: &Pr) -> Result<bool> {
    let Some(pin) = w.trigger.head() else { return Ok(false) };
    if w.pinned_by == Some(PinnedBy::Github) || r.has_dedupe(&seen_key(w))? {
        return Ok(true);
    }
    let listed = EventQuery { dedupe: Some(commit_seen_key(&p.repo, pin)), ..Default::default() };
    Ok(r.events(&listed)?.iter().any(|e| e.data.get("pr").and_then(Value::as_str) == Some(p.url.as_str())))
}

/// CI on the PR's head, once every check on it has an outcome (`gh::snapshot::check_state`, as stored) and its
/// rollup is no longer pending: a failed check while others still run is no end. It failed when a check failed or the
/// rollup did (it also covers checks past the first page). It happened when the last check completed, or at the sync
/// when a check's completion time is unknown.
fn ci_finished(p: &Pr, w: &Wait, now: Ts) -> Option<Happened> {
    let checks: &[Value] = p.checks.as_array().map_or(&[], Vec::as_slice);
    if checks.iter().any(|c| stored_state(c) == CiState::Pending) {
        return None;
    }
    if p.ci == CiState::Pending {
        return held(p, checks, w, now);
    }
    let name = |c: &Value| c.get("name").and_then(Value::as_str).unwrap_or("a check").to_string();
    let failed: Vec<String> = checks.iter().filter(|c| stored_state(c) == CiState::Failure).map(name).collect();
    let completed: Option<Vec<Ts>> = checks.iter().map(completed_at).collect();
    let at = completed.and_then(|ts| ts.into_iter().max()).unwrap_or(p.synced_at);
    match (failed.is_empty(), p.ci) {
        (false, _) if only_cancelled(checks) => {
            Happened::new("cancelled", format!("CI cancelled: {}", failed.join(", ")), at)
        }
        (false, _) => Happened::new("failure", format!("CI failed: {}", failed.join(", ")), at),
        (true, CiState::Failure) => Happened::new("failure", "CI failed", at),
        (true, CiState::Success) => {
            Happened::new("success", format!("CI passed on {}", short(p.head_sha.as_deref().unwrap_or_default())), at)
        }
        (true, _) => None,
    }
}

/// A CI wait whose checks all finished but whose head stays held on something no check will deliver (a required
/// check that never reports, a run awaiting approval) ends as held `HELD_AFTER` later, so the waiter can act.
fn held(p: &Pr, checks: &[Value], w: &Wait, now: Ts) -> Option<Happened> {
    let hold = p.detail.ci_hold.as_deref().filter(|_| p.detail.ci_blocked)?;
    let at = checks.iter().filter_map(completed_at).max().unwrap_or(w.armed_at).max(w.armed_at).plus(HELD_AFTER);
    let head = short(p.head_sha.as_deref().unwrap_or_default());
    let again = if p.detail.ci_slow_check { "; arm `loom wait ci` again if a slow check is expected" } else { "" };
    let detail = format!("CI held on {head}: {hold}{again}");
    (now >= at).then(|| Happened::new("held", detail, at)).flatten()
}

/// When a stored check finished.
fn completed_at(check: &Value) -> Option<Ts> {
    check.get("completed_at").cloned().and_then(|v| serde_json::from_value(v).ok())
}

/// The reply that answers `message`, among those the waiter may read: its session's desk, as `room wait` reads.
fn answer(r: &dyn Reader, cfg: &Config, w: &Wait, message: &str) -> Result<Option<msg::Message>> {
    let orig = msg::original(r, message)?;
    let reader = room::MessageReader { agent: w.by_agent, session: w.session.as_deref() };
    let replies = room::replies_visible_to(r, cfg, &orig, reader, &mut desk::Memo::default())?;
    Ok(room::answer_in(&orig, replies))
}
