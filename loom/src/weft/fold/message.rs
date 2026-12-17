//! Messages (spec §6.9): sending, and the handoff acceptance that moves every claim the message carries in one
//! transaction (MSG-006). Kinds, delivery states, readbacks and receipts land with C5 in this file.

use serde::{Deserialize, Serialize};

use super::{Obj, Op, World};
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Msg {
    pub from: String,
    pub to: String,
    pub claims: Vec<String>,
    pub accepted: bool,
}

pub fn authorised(w: &World, op: &Op) -> bool {
    match (op.op, w.objs.get(op.obj)) {
        ("msg.accept", Some(Obj::Msg(m))) => m.to == op.author,
        _ => true,
    }
}

/// `msg.accept` changes every claim the message carries: each is in its compare-and-set set.
pub fn also_touches(w: &World, op: &Op) -> Vec<String> {
    match (op.op, w.objs.get(op.obj)) {
        ("msg.accept", Some(Obj::Msg(m))) => m.claims.iter().filter(|c| w.objs.contains_key(*c)).cloned().collect(),
        _ => Vec::new(),
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    match op.op {
        "msg.send" => {
            if w.objs.contains_key(op.obj) {
                return Err(Reject::IllegalTransition);
            }
            let msg = Msg {
                from: op.author.into(),
                to: op.s("to").ok_or(Reject::invariant("to"))?.into(),
                claims: op.list("claims"),
                accepted: false,
            };
            w.objs.insert(op.obj.into(), Obj::Msg(msg));
        }
        "msg.accept" => {
            let Some(Obj::Msg(m)) = w.objs.get(op.obj).cloned() else { return Err(Reject::IllegalTransition) };
            if m.accepted {
                return Err(Reject::IllegalTransition);
            }
            // A multi-object op: every claim moves, or none.
            for id in &m.claims {
                match w.objs.get_mut(id) {
                    Some(Obj::Claim(c)) if c.holder == m.from && !c.released => c.holder = m.to.clone(),
                    _ => return Err(Reject::IllegalTransition),
                }
            }
            if let Some(Obj::Msg(msg)) = w.objs.get_mut(op.obj) {
                msg.accepted = true;
            }
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}
