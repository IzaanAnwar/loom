//! R4 approvals (spec §6.3.6): given with the approver's uv over the full intent, voided by the approver, expired by
//! the writer, consumed once by `authorize` (`action.rs`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Obj, Op, World, grant};
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Approval {
    pub approver: String,
    pub grant: String,
    pub expires_at: i64,
    pub consumed: bool,
    pub voided: bool,
    /// `approval.expire` booked it.
    pub expired: bool,
}

impl Approval {
    /// Whether `authorize` may consume it at hub_at `at`.
    pub fn usable(&self, at: i64) -> bool {
        !self.consumed && !self.voided && !self.expired && at < self.expires_at
    }
}

pub fn authorised(w: &World, op: &Op) -> bool {
    match (op.op, w.objs.get(op.obj)) {
        ("approval.void", Some(Obj::Approval(a))) => a.approver == op.author,
        _ => true,
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "approval.give" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let grant = op.s("grant").ok_or(Reject::invariant("grant"))?.to_string();
            if grant::of(w, &grant).is_none_or(|g| !g.live(op.at)) {
                return Err(Reject::NotAuthorised);
            }
            // The intent names this approval: a uv over another approval's intent can't be carried here.
            if op.body.pointer("/intent/approval_id").and_then(Value::as_str) != Some(op.obj) {
                return Err(Reject::invariant("intent"));
            }
            // An approval is signed by its channel device (spec §9.1 "Binding a portable key").
            if op.body.pointer("/intent/channel_device").and_then(Value::as_str) != Some(op.device) {
                return Err(Reject::invariant("channel_device"));
            }
            let expires_at = op
                .body
                .pointer("/intent/expires_at")
                .and_then(Value::as_str)
                .and_then(crate::weft::hlc::parse_ts)
                .ok_or(Reject::invariant("expires_at"))?;
            let approval = Approval {
                approver: op.author.into(),
                grant,
                expires_at,
                consumed: false,
                voided: false,
                expired: false,
            };
            w.objs.insert(op.obj.into(), Obj::Approval(approval));
        }
        "approval.void" => match w.objs.get_mut(op.obj) {
            Some(Obj::Approval(a)) if !a.consumed && !a.voided && !a.expired => a.voided = true,
            _ => return Err(Reject::IllegalTransition),
        },
        "approval.expire" => match w.objs.get_mut(op.obj) {
            Some(Obj::Approval(a)) if !a.consumed && !a.voided && !a.expired && op.at >= a.expires_at => {
                a.expired = true;
            }
            _ => return Err(Reject::IllegalTransition),
        },
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

/// The approval's expiry booking: a security expiry, never held.
pub fn due(a: &Approval) -> Option<(&'static str, i64)> {
    (!a.consumed && !a.voided && !a.expired).then_some(("approval.expire", a.expires_at))
}
