//! Attempts (`week1-contracts.md` §2.4, spec §9.3): `authorize` commits `action.intent`, consuming the approval and
//! reserving the grant's budget at once; `start` (`action.started`) once, by the claim's executor, before
//! `start_by`, with no revocation since the intent: that commit is the revocation boundary; `action.lapsed`
//! releases the budget and leaves the approval consumed; `action.result` after the start. Reconciliation of
//! uncertain attempts lands with B1a in this file.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Approval, Obj, Op, World, grant};
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Intent {
    pub approval: String,
    pub grant: String,
    pub executor: String,
    pub at: i64,
    pub start_by: i64,
    pub started: bool,
    pub lapsed: bool,
    pub result: Option<Value>,
}

/// How long an intent's execution claim stands before it lapses.
pub const START_WINDOW_MS: i64 = 30_000;

pub fn authorised(w: &World, op: &Op) -> bool {
    match (op.op, w.objs.get(op.obj)) {
        ("action.result", Some(Obj::Intent(i))) => i.executor == op.author,
        _ => true,
    }
}

/// `action.intent` changes the approval it consumes and the grant it reserves; `action.lapsed` the grant it releases.
pub fn also_touches(w: &World, op: &Op) -> Vec<String> {
    match op.op {
        "action.intent" => match op.s("approval").and_then(|a| w.objs.get(a).map(|o| (a, o))) {
            Some((a, Obj::Approval(ap))) => vec![a.to_string(), ap.grant.clone()],
            _ => Vec::new(),
        },
        "action.lapsed" => match w.objs.get(op.obj) {
            Some(Obj::Intent(i)) => vec![i.grant.clone()],
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "action.intent" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let approval_id = op.s("approval").ok_or(Reject::invariant("approval"))?.to_string();
            let Some(Obj::Approval(a)) = w.objs.get(&approval_id).cloned() else {
                return Err(Reject::invariant("approval_missing"));
            };
            if a.consumed {
                return Err(Reject::invariant("approval_consumed"));
            }
            if !a.usable(op.at) {
                return Err(Reject::invariant("approval_expired"));
            }
            let Some(mut g) = grant::of(w, &a.grant) else { return Err(Reject::NotAuthorised) };
            if !g.live(op.at) {
                return Err(Reject::NotAuthorised);
            }
            if g.reserved >= g.budget {
                return Err(Reject::invariant("budget"));
            }
            g.reserved += 1;
            let grant_id = a.grant.clone();
            w.objs.insert(approval_id.clone(), Obj::Approval(Approval { consumed: true, ..a }));
            w.objs.insert(grant_id.clone(), Obj::Grant(g));
            let intent = Intent {
                approval: approval_id,
                grant: grant_id,
                executor: op.s("executor").ok_or(Reject::invariant("executor"))?.into(),
                at: op.at,
                start_by: op.i("start_by").unwrap_or(op.at + START_WINDOW_MS),
                started: false,
                lapsed: false,
                result: None,
            };
            w.objs.insert(op.obj.into(), Obj::Intent(intent));
        }
        "action.started" => {
            let Some(Obj::Intent(i)) = w.objs.get(op.obj).cloned() else { return Err(Reject::IllegalTransition) };
            if op.s("executor") != Some(i.executor.as_str()) {
                return Err(Reject::NotAuthorised);
            }
            if i.started {
                return Err(Reject::invariant("already_started"));
            }
            if i.lapsed || op.at >= i.start_by {
                return Err(Reject::invariant("start_by_passed"));
            }
            let g = grant::of(w, &i.grant);
            if g.as_ref().and_then(|g| g.revoked_at).is_some_and(|r| r >= i.at) || g.is_none_or(|g| !g.live(op.at)) {
                return Err(Reject::invariant("revoked"));
            }
            w.objs.insert(op.obj.into(), Obj::Intent(Intent { started: true, ..i }));
        }
        "action.lapsed" => {
            let Some(Obj::Intent(i)) = w.objs.get(op.obj).cloned() else { return Err(Reject::IllegalTransition) };
            if i.started || i.lapsed || op.at < i.start_by {
                return Err(Reject::IllegalTransition);
            }
            // The budget is released; the approval stays consumed.
            if let Some(mut g) = grant::of(w, &i.grant) {
                g.reserved = g.reserved.saturating_sub(1);
                w.objs.insert(i.grant.clone(), Obj::Grant(g));
            }
            w.objs.insert(op.obj.into(), Obj::Intent(Intent { lapsed: true, ..i }));
        }
        "action.result" => {
            let Some(Obj::Intent(i)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            // After the start, a revocation no longer stops the act: its result is recorded.
            if !i.started || i.result.is_some() {
                return Err(Reject::IllegalTransition);
            }
            i.result = Some(op.body.clone());
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

/// The intent's `start_by` cutoff: a security expiry (the execution claim lapses on time, never held).
pub fn due(i: &Intent) -> Option<(&'static str, i64)> {
    (!i.started && !i.lapsed).then_some(("action.lapsed", i.start_by))
}
