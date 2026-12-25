//! The three sections of Needs you: what only the owner decides, the chores only he does, and what he approves in
//! bulk. A chore is answered Done, Remind me or Can't; Remind me hides it until then.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{ANSWER_OP, Action, Row, RowKind};
use crate::clock::Ts;
use crate::domain::model::DecisionState;
use crate::domain::ops::{Ctx, emit};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    /// A real question or gate: options on the row.
    #[default]
    Decide,
    /// A chore in the world only the owner does.
    Do,
    /// Ready to go on his word, many at once: ready merges.
    Approve,
}

/// How many rows each section holds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sections {
    pub decide: usize,
    #[serde(rename = "do")]
    pub chores: usize,
    pub approve: usize,
}

pub(super) fn of(kind: RowKind) -> Section {
    match kind {
        RowKind::Merge | RowKind::Gate | RowKind::Look => Section::Approve,
        RowKind::Task | RowKind::Command => Section::Do,
        _ => Section::Decide,
    }
}

/// The operation a chore's Remind me calls (`{id, hours}`).
pub const REMIND_OP: &str = "needs_you.remind";
/// A chore the owner is reminded of later (`{until}`): hidden until then.
pub const REMIND_EVENT: &str = "needs_you.reminded";
/// How long Remind me hides a chore by default: until the same time tomorrow.
pub const REMIND_HOURS: u64 = 24;

/// A chore's buttons: it is done, the owner is reminded later, or he can't do it.
pub(super) fn chore_actions(id: &str) -> Vec<Action> {
    let answer = |label: &str| Action {
        label: label.into(),
        op: ANSWER_OP.into(),
        args: json!({"id": id, "answer": label}),
        touch_id: false,
    };
    let remind = Action {
        label: "Remind me".into(),
        op: REMIND_OP.into(),
        args: json!({"id": id, "hours": REMIND_HOURS}),
        touch_id: false,
    };
    vec![answer("Done"), remind, answer("Can't")]
}

/// The owner asks to be reminded of open decision `id` in `hours`: its row hides until then.
pub fn remind(tx: &mut dyn Tx, ctx: &Ctx, id: &str, hours: u64) -> Result<Ts> {
    let d = tx.decision(id)?.ok_or_else(|| Error::not_found("decision", id))?;
    if d.state != DecisionState::Open {
        return Err(Error::refused(format!("{id} is already {}", d.state)));
    }
    if !(1..=24 * 14).contains(&hours) {
        return Err(Error::usage("remind in 1 hour to 14 days"));
    }
    let until = ctx.now.plus(std::time::Duration::from_secs(hours * 3600));
    let ev = ctx.event(REMIND_EVENT).decision(id).work(d.work_id.as_deref());
    emit(tx, ctx, ev.data(json!({"until": until.to_string()})))?;
    Ok(until)
}

/// Until when the owner put off decision `id`, while that is still ahead of `now`.
pub fn reminded_until(r: &dyn Reader, id: &str, now: Ts) -> Result<Option<Ts>> {
    let q = EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![REMIND_EVENT.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let at = r.events(&q)?.into_iter().next().and_then(|e| e.data["until"].as_str().and_then(|t| t.parse().ok()));
    Ok(at.filter(|until: &Ts| *until > now))
}

/// Counts each section's rows, waiting rows and same-subject rows included; stale rows count in none.
pub(super) fn count(rows: &[Row]) -> Sections {
    let mut out = Sections::default();
    fn walk(rows: &[Row], out: &mut Sections) {
        for r in rows {
            if !r.stale {
                match r.section {
                    Section::Decide => out.decide += 1,
                    Section::Do => out.chores += 1,
                    Section::Approve => out.approve += 1,
                }
            }
            walk(&r.under, out);
            walk(&r.same, out);
        }
    }
    walk(rows, &mut out);
    out
}
