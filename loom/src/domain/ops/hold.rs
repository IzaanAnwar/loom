//! Holds (v15, CER-200): a topic a session is on, a migration number or port it reserved, a process it runs. Like
//! claims they are operational state that warns others and retires on its own:
//! - a topic when its session ends or goes silent (12 h), its run ends, or its item finishes;
//! - a migration number when its branch's PR merges or closes, or 24 h after its session was last alive with no
//!   open PR on the branch;
//! - a port when its session ends or goes silent;
//! - a process when it exits (the caller that can see processes says so) or its session is long gone.

use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{HoldQuery, PrQuery, Reader, Tx};

/// Why a hold no longer holds, or None while it does. Processes are also checked for being alive by the caller.
pub fn lapsed(r: &dyn Reader, now: Ts, h: &Hold) -> Result<Option<String>> {
    let session = match &h.session_id {
        Some(s) => r.session(s)?,
        None => return Ok(None),
    };
    let live = match &h.session_id {
        Some(s) => super::claim::session_live(r, s, now)?.is_some(),
        None => true,
    };
    if let Some(run) = h.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten()
        && run.exec_state.is_ended()
    {
        return Ok(Some(format!("its run {}", run.exec_state)));
    }
    if let Some(w) = h.work_id.as_deref().map(|id| r.work(id)).transpose()?.flatten()
        && h.kind == HoldKind::Topic
        && w.stage.is_terminal()
    {
        return Ok(Some(format!("{} {}", w.id, w.stage)));
    }
    Ok(match h.kind {
        HoldKind::Topic | HoldKind::Port => (!live).then(|| "its session ended or went silent".to_string()),
        HoldKind::Migration | HoldKind::Process => {
            let gone = session.as_ref().is_none_or(|s| {
                let alive = s.ended_at.map_or(s.last_seen_at, |e| e.max(s.last_seen_at));
                alive.plus(super::area::LAPSE) <= now
            });
            let open_pr = h.kind == HoldKind::Migration && branch_pr(r, h, &[PrState::Open, PrState::Draft])?.is_some();
            (gone && !open_pr).then(|| "its session has been gone for 24 h".to_string())
        }
    })
}

fn branch_pr(r: &dyn Reader, h: &Hold, states: &[PrState]) -> Result<Option<Pr>> {
    let (Some(repo), Some(branch)) = (&h.repo, &h.branch) else { return Ok(None) };
    let q = PrQuery { states: states.to_vec(), ..Default::default() };
    Ok(r.prs(&q)?.into_iter().find(|p| p.branch.as_deref() == Some(branch.as_str()) && repo_is(&p.repo, repo)))
}

/// `owner/name` or `name`.
pub fn repo_is(pr_repo: &str, name: &str) -> bool {
    pr_repo == name || pr_repo.rsplit('/').next() == Some(name)
}

/// Live holds of `q`'s kinds, oldest first.
pub fn live(r: &dyn Reader, now: Ts, q: &HoldQuery) -> Result<Vec<Hold>> {
    let mut out = Vec::new();
    for h in r.holds(q)? {
        if lapsed(r, now, &h)?.is_none() {
            out.push(h);
        }
    }
    Ok(out)
}

pub fn set(tx: &mut dyn Tx, ctx: &Ctx, h: &Hold) -> Result<Hold> {
    let h = tx.insert_hold(h)?;
    let ev = ctx.event(ty::HOLD_SET).session(h.session_id.as_deref()).work(h.work_id.as_deref()).subject(&h.id);
    let data = json!({"kind": h.kind, "repo": h.repo, "value": h.value, "label": h.label, "branch": h.branch});
    emit(tx, ctx, ev.data(data))?;
    Ok(h)
}

fn retire(tx: &mut dyn Tx, ctx: &Ctx, h: &Hold, why: &str) -> Result<bool> {
    if !tx.release_hold(&h.id, ctx.now, why)? {
        return Ok(false);
    }
    let ev = ctx.event(ty::HOLD_RELEASED).session(h.session_id.as_deref()).work(h.work_id.as_deref()).subject(&h.id);
    emit(tx, ctx, ev.data(json!({"kind": h.kind, "value": h.value, "why": why, "by": ctx.actor.id})))?;
    Ok(true)
}

/// Its session or the owner releases a hold; anyone releases one that already lapsed.
pub fn release(tx: &mut dyn Tx, ctx: &Ctx, id: &str, why: Option<&str>) -> Result<Hold> {
    let h = tx.hold(id)?.ok_or_else(|| Error::not_found("hold", id))?;
    if h.released_at.is_some() {
        return Ok(h);
    }
    let lapsed = lapsed(&*tx, ctx.now, &h)?;
    let mine = h.session_id.is_none() || h.session_id == ctx.session_id;
    if !mine && !ctx.is_human() && lapsed.is_none() {
        return Err(Error::refused(format!(
            "{id} is session {}'s; only it or the owner releases it",
            h.session_id.as_deref().unwrap_or("?")
        )));
    }
    let why = why.map(str::to_string).or(lapsed).unwrap_or_else(|| "released".to_string());
    retire(tx, ctx, &h, &why)?;
    tx.hold(id)?.ok_or_else(|| Error::not_found("hold", id))
}

/// A merged or closed PR releases the migration numbers held for its branch.
pub fn retire_pr(tx: &mut dyn Tx, ctx: &Ctx, url: &str) -> Result<u32> {
    let Some(pr) = tx.pr(url)? else { return Ok(0) };
    let Some(branch) = pr.branch.clone().filter(|_| matches!(pr.state, PrState::Merged | PrState::Closed)) else {
        return Ok(0);
    };
    let mut n = 0;
    for h in tx.holds(&HoldQuery { kinds: vec![HoldKind::Migration], ..Default::default() })? {
        if h.branch.as_deref() == Some(branch.as_str()) && h.repo.as_deref().is_some_and(|r| repo_is(&pr.repo, r)) {
            n += u32::from(retire(tx, ctx, &h, &format!("{url} {}", pr.state))?);
        }
    }
    Ok(n)
}

/// Releases every hold that lapsed, with why.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<u32> {
    let mut n = 0;
    for h in tx.holds(&HoldQuery::default())? {
        if let Some(why) = lapsed(&*tx, ctx.now, &h)? {
            n += u32::from(retire(tx, ctx, &h, &why)?);
        }
    }
    Ok(n)
}

/// A registered process the caller saw exit.
pub fn exited(tx: &mut dyn Tx, ctx: &Ctx, h: &Hold) -> Result<bool> {
    retire(tx, ctx, h, "the process exited")
}

/// The hold's session as the room names it.
pub fn holder(r: &dyn Reader, h: &Hold) -> Result<Option<String>> {
    Ok(match &h.session_id {
        Some(s) => Some(super::msg::handle(r, &super::msg::Member::main(s))?),
        None => None,
    })
}
