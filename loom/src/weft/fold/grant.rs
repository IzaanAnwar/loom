//! Grant (spec §6.3): activation with the grantor's uv, revocation, and the writer's expiry booking. A grant is
//! expired from `expires_at` onward in every authority check (`live`); `grant.expire` only books it. Proposals,
//! attenuation, delegation, idle suspension and budgets in use land with B1a in this file.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Obj, Op, World};
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub grantor: String,
    pub budget: u32,
    pub reserved: u32,
    /// hub_at of the revocation, once revoked.
    pub revoked_at: Option<i64>,
    pub expires_at: Option<i64>,
    /// `grant.expire` booked it.
    pub expired: bool,
}

impl Grant {
    /// Whether the grant authorises anything at hub_at `at`: not revoked, and before `expires_at`.
    pub fn live(&self, at: i64) -> bool {
        self.revoked_at.is_none() && !self.expired && self.expires_at.is_none_or(|e| at < e)
    }
}

pub fn of(w: &World, id: &str) -> Option<Grant> {
    match w.objs.get(id) {
        Some(Obj::Grant(g)) => Some(g.clone()),
        _ => None,
    }
}

pub fn authorised(w: &World, op: &Op) -> bool {
    match (op.op, w.objs.get(op.obj)) {
        ("grant.revoke", Some(Obj::Grant(g))) => g.grantor == op.author,
        _ => true,
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "grant.activate" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let budget = op.body.get("budget").and_then(Value::as_u64).unwrap_or(1);
            let expires_at = match op.body.get("expires_at") {
                None | Some(Value::Null) => None,
                Some(_) => Some(op.ts("expires_at").ok_or(Reject::invariant("expires_at"))?),
            };
            if expires_at.is_some_and(|e| e <= op.at) {
                return Err(Reject::invariant("expires_at"));
            }
            let grant = Grant {
                grantor: op.author.into(),
                budget: u32::try_from(budget).map_err(|_| Reject::invariant("budget"))?,
                reserved: 0,
                revoked_at: None,
                expires_at,
                expired: false,
            };
            w.objs.insert(op.obj.into(), Obj::Grant(grant));
        }
        "grant.revoke" => {
            let Some(Obj::Grant(g)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            if g.revoked_at.is_some() {
                return Err(Reject::IllegalTransition);
            }
            g.revoked_at = Some(op.at);
        }
        "grant.expire" => {
            let Some(Obj::Grant(g)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
            if g.expired || g.revoked_at.is_some() || g.expires_at.is_none_or(|e| op.at < e) {
                return Err(Reject::IllegalTransition);
            }
            g.expired = true;
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

/// The grant's expiry booking: a security expiry, never held.
pub fn due(g: &Grant) -> Option<(&'static str, i64)> {
    if g.expired || g.revoked_at.is_some() {
        return None;
    }
    g.expires_at.map(|e| ("grant.expire", e))
}
