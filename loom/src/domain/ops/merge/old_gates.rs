//! The merge gates from before merges stopped asking: dropped at sync, and closed on the team hub once.

use serde_json::json;

use super::super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, Tx};

/// Why loom drops the merge gates still open from before merges stopped asking.
pub const GATES_GONE: &str = "merge approvals are gone; this PR merges when its checks pass";
/// The meta row set once every closed merge gate was also closed on the team hub.
const HUB_GATES_CLOSED: &str = "merge.hub_gates_closed";

/// Merges ask nobody: every merge gate still open is dropped, as loom's own act. Once, every merge gate already
/// closed here is closed on the team hub too, where an older loom may have left it waiting on the owner; local
/// decisions stay as they were.
pub fn drop_old_gates(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    let q = DecisionQuery { states: vec![DecisionState::Open], gate_for: Some(GateFor::Merge), ..Default::default() };
    let open = tx.decisions(&q)?;
    let hub_done = tx.meta(HUB_GATES_CLOSED)?.is_some();
    if open.is_empty() && hub_done {
        return Ok(());
    }
    let loom = super::super::gate::loom_ctx(tx, ctx)?;
    for d in open {
        let ev = loom.event(ty::DECISION_DROPPED).decision(&d.id).work(d.work_id.as_deref());
        emit(tx, &loom, ev.data(json!({"reason": GATES_GONE})))?;
    }
    if hub_done {
        return Ok(());
    }
    let closed = vec![DecisionState::Answered, DecisionState::Done, DecisionState::Dropped];
    let q = DecisionQuery { states: closed, gate_for: Some(GateFor::Merge), ..Default::default() };
    for d in tx.decisions(&q)? {
        let ev = loom.event(ty::HUB_GATE_CLOSED).decision(&d.id).work(d.work_id.as_deref());
        emit(tx, &loom, ev.dedupe(format!("{}:{}", ty::HUB_GATE_CLOSED, d.id)).data(json!({"reason": GATES_GONE})))?;
    }
    tx.set_meta(HUB_GATES_CLOSED, "1")
}
