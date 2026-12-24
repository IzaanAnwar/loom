//! Gates (`decide ask --gate release|prod|done`): owner decisions that hold a transition until the owner passes them.
//! Merges have none: a PR merges when its checks pass (`ops::merge`).

use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, Reader, Tx};

use super::{Ctx, need_work};

/// The PR URL a decision names at the end of its `unblocks` ("ITEM-1 merge (<url>)"): on github.com or a GitHub
/// Enterprise Server, read by the shared PR URL parser.
pub fn pr_of(unblocks: &str) -> Option<&str> {
    let inner = unblocks.trim_end().strip_suffix(')')?;
    let start = inner.rfind('(')?;
    let url = &inner[start + 1..];
    crate::gh::parse_pr_url(url).is_ok().then_some(url)
}

/// Why a gate was dropped when its PR closed without merging.
pub const CLOSED_PR_GATE: &str = "its PR was closed without merging";

/// A PR closed without merging leaves its gates moot: they are dropped, so no next step points at a
/// review of a PR that is gone.
pub fn retire_closed_pr(tx: &mut dyn Tx, ctx: &Ctx, url: &str) -> Result<()> {
    let q = DecisionQuery { states: vec![DecisionState::Open], gates_only: true, ..Default::default() };
    let gates: Vec<Decision> = tx.decisions(&q)?.into_iter().filter(|d| pr_of(&d.unblocks) == Some(url)).collect();
    if gates.is_empty() {
        return Ok(());
    }
    let loom = loom_ctx(tx, ctx)?;
    for d in gates {
        let ev = loom.event(crate::domain::event::ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
        super::emit(tx, &loom, ev.data(serde_json::json!({"reason": CLOSED_PR_GATE})))?;
    }
    Ok(())
}

/// Loom's own acts (a gate dropped for a closed PR, a merge line opened or closed) are recorded as `service:loom`'s,
/// whoever's command led to them.
pub fn loom_ctx<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>) -> Result<Ctx<'a>> {
    let actor = super::overlap::service();
    if tx.actor(&actor.id)?.is_none() {
        tx.upsert_actor(&actor)?;
    }
    Ok(Ctx { actor, session_id: None, run_id: None, grant: None, on_behalf_of: None, ..ctx.clone() })
}

/// The team hub as an actor, for what a teammate did on the team board (a card cancelled there
/// cancels its item here): never recorded as this laptop's owner's act.
pub fn hub_ctx<'a>(tx: &mut dyn Tx, ctx: &Ctx<'a>) -> Result<Ctx<'a>> {
    let actor = Actor {
        id: "service:hub".to_string(),
        kind: ActorKind::Service,
        name: Some("team hub".to_string()),
        gh_login: None,
        linear_id: None,
        is_self: false,
    };
    if tx.actor(&actor.id)?.is_none() {
        tx.upsert_actor(&actor)?;
    }
    Ok(Ctx { actor, session_id: None, run_id: None, grant: None, on_behalf_of: None, ..ctx.clone() })
}

/// A gate whose PR is closed without merging: moot, whatever its state says (gates from before LOOM-583).
pub fn on_closed_pr(r: &dyn Reader, d: &Decision) -> Result<bool> {
    let Some(url) = pr_of(&d.unblocks) else { return Ok(false) };
    Ok(r.pr(url)?.is_some_and(|p| p.state == PrState::Closed))
}

/// The item's gates that hold the transition: open, or answered with anything but a yes ("Hold", "explain the changes
/// and ask again").
pub fn holding(r: &dyn Reader, work: &str, before: GateFor) -> Result<Vec<Decision>> {
    let q = DecisionQuery {
        work_id: Some(work.to_string()),
        states: vec![DecisionState::Open, DecisionState::Answered, DecisionState::Done],
        gate_for: Some(before),
        ..Default::default()
    };
    Ok(r.decisions(&q)?
        .into_iter()
        .filter(|d| {
            d.state == DecisionState::Open
                || !d.answer.as_deref().is_some_and(|a| super::decide::gate_approves(d.kind, &d.options, a))
        })
        .collect())
}

/// Whether the transition may happen now; `ok` is false while a gate holds it (the CLI exits 5). Before a merge
/// (`--pr`): no gate, but the PR's readiness and who may merge it (`merge::check`).
pub fn check(r: &dyn Reader, ctx: &Ctx, work_id: Option<&str>, pr: Option<&str>, before: GateFor) -> Result<GateCheck> {
    if before == GateFor::Merge {
        let url = pr.ok_or_else(|| Error::usage("gate check --before merge needs --pr: a merge is of a PR"))?;
        return check_merge(r, ctx, url, &super::merge::Pin::default());
    }
    let work = match (work_id, pr) {
        (Some(w), _) => Some(need_work(r, w)?.id),
        (None, Some(url)) => r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?.work_id,
        (None, None) => return Err(Error::usage("gate check needs --work or --pr")),
    };
    let open = work.as_deref().map(|w| holding(r, w, before)).transpose()?.unwrap_or_default();
    let ok = open.is_empty();
    let pr = pr.map(str::to_string);
    Ok(GateCheck { work_id: work, pr, before, ok, open, claimed_by: None, ready: None, refused: None, claims: None })
}

/// Whether the caller may merge the PR at `url` now, at exactly what `pin` pins: its readiness and who may merge it
/// (`merge::check`), and no other live session holding it. One read: the verdict is for that head and base.
pub fn check_merge(r: &dyn Reader, ctx: &Ctx, url: &str, pin: &super::merge::Pin) -> Result<GateCheck> {
    let p = r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    let claimed_by = super::claim::owner(r, ctx.now, ClaimKind::Pr, url)?
        .filter(|o| !ctx.is_human() && ctx.session_id.as_deref() != Some(o.claim.session_id.as_str()));
    let (ready, refused) = match super::merge::check(r, ctx, &p, pin)? {
        Ok(ready) => (Some(ready), None),
        Err(why) => (None, Some(why)),
    };
    let ok = claimed_by.is_none() && ready.as_ref().is_some_and(|x| x.ready);
    let (work_id, pr) = (p.work_id, Some(p.url));
    Ok(GateCheck {
        work_id,
        pr,
        before: GateFor::Merge,
        ok,
        open: Vec::new(),
        claimed_by,
        ready,
        refused,
        claims: None,
    })
}

/// Why an item's open gates are dropped once it shipped or was cancelled.
pub const SHIPPED_GATE: &str = "the item shipped; its gate is moot";

/// The gate's answer is the owner's own: given on the board or in a terminal (or imported), never an agent's, the
/// council's or a rule's, and not an agent acting on the owner's behalf.
pub fn answered_by_owner(d: &Decision) -> bool {
    match &d.answer_from {
        Some(f) => {
            matches!(f.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Import) && d.answered_grant.is_none()
        }
        None => {
            d.answered_grant.is_none()
                && d.answered_by.as_deref().is_some_and(|b| !b.starts_with("service:") && !b.starts_with("agent:"))
        }
    }
}

/// Two spellings of one commit: equal, or one a prefix (7 or more characters) of the other.
pub fn same_sha(a: &str, b: &str) -> bool {
    let n = a.len().min(b.len());
    n >= 7 && a[..n].eq_ignore_ascii_case(&b[..n])
}

pub fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

/// `ref` names a PR other than `url` (a PR link with `/files` or `#...` after it is the same PR).
pub fn names_other_pr(reference: Option<&str>, url: &str) -> bool {
    let Some(r) = reference.map(str::trim) else { return false };
    r.contains("/pull/") && r != url && !r.starts_with(&format!("{url}/")) && !r.starts_with(&format!("{url}#"))
}

/// An item past the point its gates guard: in prod or cancelled. Its open gates are moot.
/// A gate whose item shipped or was cancelled is moot: no list puts it to the owner.
pub fn moot(r: &dyn Reader, d: &Decision) -> Result<bool> {
    Ok(d.gate_for.is_some() && item_shipped(r, d.work_id.as_deref())?)
}

pub fn item_shipped(r: &dyn Reader, work: Option<&str>) -> Result<bool> {
    let Some(w) = work.map(|w| r.work(w)).transpose()?.flatten() else { return Ok(false) };
    Ok(matches!(w.stage, Stage::InProd | Stage::Cancelled))
}

/// Drops the open gates of an item that shipped or was cancelled, with why; the next fact can open new ones.
pub fn close_shipped(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str) -> Result<()> {
    if !item_shipped(&*tx, Some(work_id))? {
        return Ok(());
    }
    let q = DecisionQuery {
        work_id: Some(work_id.into()),
        states: vec![DecisionState::Open],
        gates_only: true,
        ..Default::default()
    };
    let moot = tx.decisions(&q)?;
    if moot.is_empty() {
        return Ok(());
    }
    let loom = loom_ctx(tx, ctx)?;
    for d in moot {
        let ev = loom.event(crate::domain::event::ty::DECISION_DROPPED).decision(&d.id).work(Some(work_id));
        super::emit(tx, &loom, ev.data(serde_json::json!({"reason": SHIPPED_GATE})))?;
    }
    Ok(())
}
