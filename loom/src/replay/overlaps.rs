//! M9: overlapping edits.

use serde_json::Value;

use super::{Basis, Goal, Measure, Row, Unit};
use crate::domain::event::ty;
use crate::domain::model::Event;

/// M9, overlapping edits loom warned about after they were made.
pub const M9: Measure = Measure {
    id: "M9",
    name: "Overlapping edits found after they were made",
    unit: Unit::Warnings,
    goal: Goal::Zero,
    basis: Basis::Proxy,
    definition: "loom's warnings that two open branches change the same files in a way git cannot merge or that \
                 both add one migration number (overlap.found), one per pair. A stand-in for the overlaps: edits \
                 the detector never saw (no commits read, or no session on either branch) are not in it.",
};

#[derive(Default)]
pub struct Overlaps {
    both_held: u64,
    one_held: u64,
}

impl Overlaps {
    pub fn see(&mut self, e: &Event) {
        if e.kind != ty::OVERLAP_FOUND {
            return;
        }
        match e.data.get("held").and_then(Value::as_u64) {
            Some(2) => self.both_held += 1,
            _ => self.one_held += 1,
        }
    }

    pub fn row(&self) -> Row {
        Row::of(M9, self.both_held + self.one_held)
            .part("both_branches_held_by_sessions", self.both_held)
            .part("one_branch_held_by_a_session", self.one_held)
    }
}
