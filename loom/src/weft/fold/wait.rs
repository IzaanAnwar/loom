//! Wait (spec §6.5): arming bound to a work item, the hub-issued evaluator lease (WT3), fires only by the current
//! epoch's holder before `lease_until` (or the writer), and the writer's timeout. The engine (triggers, the CEL subset,
//! supersede, action results) lands with A1 (CER-857) in this file.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Obj, Op, World};
use crate::weft::verdict::Reject;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitState {
    Armed,
    Fired,
    Done,
    TimedOut,
    Cancelled,
}

/// The evaluator lease (WT3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lease {
    pub device: String,
    pub epoch: u64,
    pub until: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wait {
    pub armed_by: String,
    pub bound_to: String,
    pub deadline: i64,
    pub state: WaitState,
    pub evaluator: Lease,
    /// The actions planned by each committed fire (WT3b: intent first, results after).
    pub planned: Vec<Value>,
}

/// A lease's default length.
pub const LEASE_MS: i64 = 10 * 60_000;

pub fn authorised(w: &World, op: &Op) -> bool {
    match (op.op, w.objs.get(op.obj)) {
        ("wait.fire" | "wait.done", Some(Obj::Wait(wt))) => {
            // WT3: the current epoch's holder, before lease_until; or the writer itself.
            let epoch = op.body.get("epoch").and_then(Value::as_u64);
            op.writer()
                || (wt.evaluator.device == op.device && epoch == Some(wt.evaluator.epoch) && op.at < wt.evaluator.until)
        }
        ("wait.cancel", Some(Obj::Wait(wt))) => wt.armed_by == op.author,
        _ => true,
    }
}

pub fn apply(w: &mut World, op: &Op) -> Result<(), Reject> {
    if op.op == "wait.arm" {
        if w.objs.contains_key(op.obj) {
            return Err(Reject::IllegalTransition);
        }
        // WT1: bound to a work item. WT9: a deadline at most 7 days ahead.
        let bound_to = op.s("bound_to").ok_or(Reject::invariant("bound"))?.to_string();
        let deadline = op.ts("deadline").ok_or(Reject::invariant("deadline"))?;
        if deadline <= op.at || deadline - op.at > 7 * 86_400_000 {
            return Err(Reject::invariant("deadline"));
        }
        let evaluator = Lease { device: op.device.into(), epoch: 1, until: op.at + LEASE_MS };
        let wait =
            Wait { armed_by: op.author.into(), bound_to, deadline, state: WaitState::Armed, evaluator, planned: Vec::new() };
        w.objs.insert(op.obj.into(), Obj::Wait(wait));
        return Ok(());
    }
    let Some(Obj::Wait(wait)) = w.objs.get_mut(op.obj) else { return Err(Reject::IllegalTransition) };
    match op.op {
        "wait.lease" => {
            let epoch = op.body.get("epoch").and_then(Value::as_u64).ok_or(Reject::invariant("epoch"))?;
            if epoch <= wait.evaluator.epoch || wait.state != WaitState::Armed {
                return Err(Reject::IllegalTransition);
            }
            wait.evaluator = Lease {
                device: op.s("device").ok_or(Reject::invariant("device"))?.into(),
                epoch,
                until: op.i("lease_until").ok_or(Reject::invariant("lease_until"))?,
            };
        }
        "wait.fire" => {
            if wait.state != WaitState::Armed {
                return Err(Reject::IllegalTransition);
            }
            wait.state = WaitState::Fired;
            wait.planned.push(op.body.get("actions").cloned().unwrap_or(Value::Null));
        }
        "wait.done" if wait.state == WaitState::Fired => wait.state = WaitState::Done,
        "wait.cancel" if wait.state == WaitState::Armed => wait.state = WaitState::Cancelled,
        "wait.timeout" if wait.state == WaitState::Armed && op.at >= wait.deadline => {
            wait.state = WaitState::TimedOut;
        }
        _ => return Err(Reject::IllegalTransition),
    }
    Ok(())
}

/// The wait's timeout, a work timer.
pub fn due(wait: &Wait) -> Option<(&'static str, i64)> {
    (wait.state == WaitState::Armed).then_some(("wait.timeout", wait.deadline))
}
