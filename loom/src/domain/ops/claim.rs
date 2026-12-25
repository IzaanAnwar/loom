//! Which session owns a PR, a work item or a branch, so one session can't merge or take over another's work.
//! Hooks claim automatically (a pushed branch, a created PR, a started run); `loom claim` claims by hand.
//! A claim holds while its session is live; the owner releases or moves any claim.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// A session silent for longer than this no longer holds its claims (it crashed, or was closed without a
/// SessionEnd). Longer than `runs.lost_after`: a session waits on its owner for hours.
pub const CLAIM_TTL: Duration = Duration::from_secs(12 * 3600);

/// Branches every session shares; never claimed. A PR from one into another is a promotion, not new work.
pub const SHARED_BRANCHES: &[&str] = &["main", "master", "release", "patch-release", "develop", "HEAD"];

/// A claim with the session holding it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Owner {
    #[serde(flatten)]
    pub claim: Claim,
    pub session_name: Option<String>,
    pub session_cwd: Option<String>,
}

pub fn session_live(r: &dyn Reader, id: &str, now: Ts) -> Result<Option<Session>> {
    Ok(r.session(id)?.filter(|s| s.ended_at.is_none() && now.secs_since(s.last_seen_at) < CLAIM_TTL.as_secs() as i64))
}

/// The live owner of `target`. A PR is also owned through its head branch's claim.
/// A work claim's target as the item's first id, whichever label names it; any other target as given.
fn target_of(r: &dyn Reader, kind: ClaimKind, target: &str) -> Result<String> {
    Ok(match kind {
        ClaimKind::Work => r.resolve_work_id(target)?.unwrap_or_else(|| target.to_string()),
        _ => target.to_string(),
    })
}

pub fn owner(r: &dyn Reader, now: Ts, kind: ClaimKind, target: &str) -> Result<Option<Owner>> {
    let target = &target_of(r, kind, target)?;
    let mut candidates = vec![r.claim(kind, target)?];
    if kind == ClaimKind::Pr
        && let Some(branch) = r.pr(target)?.and_then(|p| p.branch)
    {
        candidates.push(r.claim(ClaimKind::Branch, &branch)?);
    }
    for c in candidates.into_iter().flatten() {
        if let Some(s) = session_live(r, &c.session_id, now)? {
            return Ok(Some(Owner { claim: c, session_name: s.name, session_cwd: s.cwd }));
        }
    }
    Ok(None)
}

/// Claims `target` for the caller's session. An automatic claim never takes another live session's; an explicit
/// one by an agent is refused (exit 3) while another live session holds it; the owner's always wins.
pub fn claim(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    kind: ClaimKind,
    target: &str,
    how: ClaimHow,
    session: Option<&str>,
) -> Result<Option<Claim>> {
    let target = &target_of(&*tx, kind, target)?;
    if kind == ClaimKind::Branch && SHARED_BRANCHES.contains(&target.as_str()) {
        return Ok(None);
    }
    let Some(session) = session.or(ctx.session_id.as_deref()) else {
        return Err(Error::usage("claim needs a session (--session, or run it inside a Claude Code session)"));
    };
    if kind == ClaimKind::Work && tx.session(session)?.is_some_and(|s| s.rest_since.is_some()) {
        super::session::wake(tx, ctx, session, "it was given an item")?;
    }
    if let Some(held) = tx.claim(kind, target)? {
        if held.session_id == session {
            return Ok(Some(held));
        }
        if session_live(&*tx, &held.session_id, ctx.now)?.is_some() && !ctx.is_human() {
            if how == ClaimHow::Auto {
                return Ok(None);
            }
            return Err(Error::refused(format!(
                "{target} is claimed by session {}; the owner can release it (`loom claim release {} {target}`)",
                held.session_id,
                kind.as_str()
            ))
            .with_details(json!({ "claimed_by": held.session_id })));
        }
    }
    // A claim taken again after a release or a loss is a new fact; a repeat of the same claim is not.
    let last = tx
        .events(&EventQuery {
            kinds: vec![ty::CLAIM_SET.to_string(), ty::CLAIM_RELEASED.to_string()],
            subject: Some(target.to_string()),
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        })?
        .first()
        .map_or(0, |e| e.seq);
    let c = Claim { kind, target: target.to_string(), session_id: session.to_string(), how, claimed_at: ctx.now };
    tx.put_claim(&c)?;
    let ev = ctx
        .event(ty::CLAIM_SET)
        .session(Some(session))
        .subject(target)
        .data(json!({"kind": kind, "how": how}))
        .dedupe(format!("{}:{}:{target}:{session}:{last}", ty::CLAIM_SET, kind.as_str()));
    emit(tx, ctx, ev)?;
    Ok(Some(c))
}

/// Drops a claim: its own session, or the owner, may.
pub fn release(tx: &mut dyn Tx, ctx: &Ctx, kind: ClaimKind, target: &str) -> Result<bool> {
    let target = &target_of(&*tx, kind, target)?;
    let Some(held) = tx.claim(kind, target)? else { return Ok(false) };
    if !ctx.is_human() && ctx.session_id.as_deref() != Some(held.session_id.as_str()) {
        return Err(Error::refused(format!(
            "{target} is session {}'s claim; only it or the owner releases it",
            held.session_id
        )));
    }
    tx.delete_claim(kind, target)?;
    let ev = ctx
        .event(ty::CLAIM_RELEASED)
        .session(Some(&held.session_id))
        .subject(target)
        .data(json!({"kind": kind, "by": ctx.actor.id}));
    emit(tx, ctx, ev)?;
    Ok(true)
}

/// What a session name may be: 1 to 60 letters, digits, spaces, '-', '_' and '.', with no space at either end. A
/// name lands in prompts and in other sessions' context: one line of plain characters. The team room's
/// addresses take exactly these names (`team::Address::parse`).
pub fn check_session_name(name: &str) -> Result<()> {
    if name.is_empty() || name.chars().count() > 60 || name.trim() != name {
        return Err(Error::usage("a session name is 1 to 60 characters"));
    }
    if !name.chars().all(|c| c.is_alphanumeric() || " -_.".contains(c)) {
        return Err(Error::usage("a session name is letters, digits, spaces, '-', '_' and '.' only"));
    }
    Ok(())
}

/// Names the caller's session (or `session`) for the board.
pub fn name_session(tx: &mut dyn Tx, ctx: &Ctx, session: Option<&str>, name: &str) -> Result<Session> {
    if super::names::caller_agent(tx, ctx)?.is_some() {
        return Err(Error::refused("a subagent can only rename its own handle"));
    }
    if session.is_none() {
        super::session::ensure(tx, ctx)?;
    }
    let id = session.or(ctx.session_id.as_deref()).ok_or_else(|| Error::usage("name which session? (--session)"))?;
    let target = tx.session(id)?.ok_or_else(|| Error::not_found("session", id))?;
    let name = name.trim();
    if target.is_guest() {
        return Err(Error::refused("a guest keeps the name it was added with (`loom room guest add`)"));
    }
    let guest_has_it = tx
        .live_sessions()?
        .iter()
        .any(|s| s.is_guest() && s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)));
    if guest_has_it {
        return Err(Error::refused(format!("{name:?} is a guest's name in the room; pick another")));
    }
    check_session_name(name)?;
    // A living helper's given name is its address: a session never takes it.
    if let Some(res) = super::resident::living_named(&*tx, name, ctx.now)?.first() {
        return Err(Error::refused(format!(
            "{name:?} is {}, a helper living in the room: messages to {name} reach it, so pick another name",
            res.full_name
        )));
    }
    tx.set_session_name(id, Some(name))?;
    emit(tx, ctx, ctx.event(ty::SESSION_NAMED).session(Some(id)).subject(name))?;
    super::msg::deliver_held(tx, ctx, name, id)?;
    super::msg::inherit(tx, ctx, id)?;
    super::inbox::inherit(tx, ctx, id)?;
    Ok(tx.session(id)?.expect("exists"))
}

/// What a handoff's acceptance moved, and what stayed with a third live session.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Transfer {
    pub moved: Vec<Claim>,
    pub kept: Vec<Owner>,
}

/// Moves `targets` to session `to` in one transaction: those `from` holds, nobody holds, or a session that is no
/// longer live holds. A third live session's claim stays (`kept`). `why` is the accepted handoff (`M-n`).
pub fn transfer(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    from: Option<&str>,
    to: &str,
    targets: &[(ClaimKind, String)],
    why: &str,
) -> Result<Transfer> {
    let mut out = Transfer::default();
    let mut seen = std::collections::BTreeSet::new();
    for (kind, target) in targets {
        if !seen.insert((kind.as_str(), target.clone()))
            || (*kind == ClaimKind::Branch && SHARED_BRANCHES.contains(&target.as_str()))
        {
            continue;
        }
        // A PR is also held through its branch: a third live session's branch claim keeps it there.
        if *kind == ClaimKind::Pr
            && let Some(o) = owner(&*tx, ctx.now, ClaimKind::Pr, target)?
            && o.claim.session_id != to
            && Some(o.claim.session_id.as_str()) != from
        {
            out.kept.push(o);
            continue;
        }
        let held = tx.claim(*kind, target)?;
        if let Some(h) = &held {
            if h.session_id == to {
                continue;
            }
            if Some(h.session_id.as_str()) != from
                && let Some(s) = session_live(&*tx, &h.session_id, ctx.now)?
            {
                out.kept.push(Owner { claim: h.clone(), session_name: s.name, session_cwd: s.cwd });
                continue;
            }
        }
        let c = Claim {
            kind: *kind,
            target: target.clone(),
            session_id: to.to_string(),
            how: ClaimHow::Explicit,
            claimed_at: ctx.now,
        };
        tx.put_claim(&c)?;
        let ev = ctx
            .event(ty::CLAIM_SET)
            .session(Some(to))
            .subject(target.as_str())
            .data(json!({"kind": kind, "how": "handoff", "from": held.map(|h| h.session_id), "msg": why}))
            .dedupe(format!("handoff:{why}:{}:{target}", kind.as_str()));
        emit(tx, ctx, ev)?;
        out.moved.push(c);
    }
    Ok(out)
}

fn retire(tx: &mut dyn Tx, ctx: &Ctx, kind: ClaimKind, target: &str, why: &str, cause: i64) -> Result<bool> {
    let Some(held) = tx.claim(kind, target)? else { return Ok(false) };
    tx.delete_claim(kind, target)?;
    let ev = ctx
        .event(ty::CLAIM_RELEASED)
        .session(Some(&held.session_id))
        .subject(target)
        .data(json!({"kind": kind, "by": "loom", "how": "retired", "why": why, "cause_seq": cause}));
    emit(tx, ctx, ev)?;
    Ok(true)
}

/// A teammate on another laptop accepted this laptop's hand-over: the claims it covered leave the session
/// that sent it, nobody's or a session no longer live (the receiver's laptop took them on accept). Another live
/// session's claim stays, as `transfer` keeps it.
pub fn hand_away(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    from: Option<&str>,
    targets: &[(ClaimKind, String)],
    why: &str,
) -> Result<u32> {
    let mut n = 0;
    for (kind, target) in targets {
        let Some(held) = tx.claim(*kind, target)? else { continue };
        if Some(held.session_id.as_str()) != from && session_live(&*tx, &held.session_id, ctx.now)?.is_some() {
            continue;
        }
        tx.delete_claim(*kind, target)?;
        let ev = ctx
            .event(ty::CLAIM_RELEASED)
            .session(Some(&held.session_id))
            .subject(target.as_str())
            .data(json!({"kind": kind, "by": "loom", "how": "handed over", "why": why}));
        emit(tx, ctx, ev)?;
        n += 1;
    }
    Ok(n)
}

/// A merged or closed PR's claim retires on its own, and so does its head branch's once no open PR uses it.
pub fn retire_pr(tx: &mut dyn Tx, ctx: &Ctx, url: &str, cause: i64) -> Result<u32> {
    let Some(pr) = tx.pr(url)? else { return Ok(0) };
    if matches!(pr.state, PrState::Open | PrState::Draft) {
        return Ok(0);
    }
    let why = format!("{} {}", url, pr.state);
    let mut n = u32::from(retire(tx, ctx, ClaimKind::Pr, url, &why, cause)?);
    if let Some(branch) = pr.branch.as_deref().filter(|b| !SHARED_BRANCHES.contains(b)) {
        let open = tx
            .prs(&crate::store::PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })?
            .into_iter()
            .any(|p| p.branch.as_deref() == Some(branch) && p.repo == pr.repo);
        if !open {
            n += u32::from(retire(tx, ctx, ClaimKind::Branch, branch, &why, cause)?);
        }
    }
    Ok(n)
}

/// A finished item's (verified, in prod or cancelled) work claim retires on its own.
pub fn retire_work(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, cause: i64) -> Result<u32> {
    let Some(w) = tx.work(work_id)? else { return Ok(0) };
    if !w.stage.is_terminal() {
        return Ok(0);
    }
    Ok(u32::from(retire(tx, ctx, ClaimKind::Work, work_id, &format!("{work_id} {}", w.stage), cause)?))
}

/// Retires every claim whose PR merged or closed, whose branch has only finished PRs, or whose item finished:
/// claims made before claims retired on their own.
pub fn retire_finished(tx: &mut dyn Tx, ctx: &Ctx) -> Result<u32> {
    let mut n = 0;
    for c in tx.claims(None)? {
        n += match c.kind {
            ClaimKind::Pr => retire_pr(tx, ctx, &c.target, 0)?,
            ClaimKind::Work => retire_work(tx, ctx, &c.target, 0)?,
            ClaimKind::Branch => {
                let prs: Vec<Pr> = tx
                    .prs(&crate::store::PrQuery::default())?
                    .into_iter()
                    .filter(|p| p.branch.as_deref() == Some(c.target.as_str()))
                    .collect();
                if !prs.is_empty() && prs.iter().all(|p| matches!(p.state, PrState::Merged | PrState::Closed)) {
                    u32::from(retire(tx, ctx, ClaimKind::Branch, &c.target, "its PRs are finished", 0)?)
                } else {
                    0
                }
            }
        };
    }
    Ok(n)
}
