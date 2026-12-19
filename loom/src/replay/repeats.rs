//! M4: the same question presented to the owner again. A question is presented when the question box shows it: a
//! pop-up call (one AskUserQuestion, `call`) is shown unless every question in it was answered before the box opened,
//! by an owner rule in the same instant or by an earlier answer loom reused. A question opened from the command line
//! goes to the board and the asker's "Needs you" block, which the log cannot see being read: its delivery is
//! unknown, so a repeat involving one is shown apart, never counted. Each presentation is keyed by the words it had
//! then, so a later reword changes nothing. No time apart makes a showing new: the owner sees the same words again.
//! The decision events are read in time order, so the count is the same whatever order the log wrote them in.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{Basis, Goal, Measure, Row, Unit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Event;

/// M4, the same question presented to the owner again.
pub const M4: Measure = Measure {
    id: "M4",
    name: "The same question presented again",
    unit: Unit::Asks,
    goal: Goal::Zero,
    basis: Basis::Estimate,
    definition: "A question shown to the owner whose words match one shown before, however long before: \
                 while_waiting when that one still waited, after_answer when it was settled. Shown means the \
                 question box opened on it, by an ask or a join: a pop-up call is shown unless every question in \
                 it was answered before it opened (by an owner rule, or an answer loom reused). Words are those the \
                 question had when shown (what, ask, options and item, lowercased, without punctuation or D-n ids). \
                 A question asked on the command line reaches the board, whose reading the log does not record: \
                 repeats involving one are shown as unknown_delivery, not counted. Copies loom refused \
                 (decision.waiting) are shown apart.",
};

/// One pop-up call's questions, held until every event of its instant is read.
struct Call {
    at: Ts,
    /// Its place among the calls held, so calls of one instant are shown in the order they came.
    order: u64,
    /// Whether it is in the window, so its showing counts.
    counts: bool,
    questions: Vec<(String, String)>,
}

/// M4's events, read in time order whatever order the log wrote them in: a write can land after a later event, and
/// an answer stamped in its question's instant must still count as given in it.
#[derive(Default)]
pub struct Repeats {
    events: Vec<(Event, bool)>,
}

impl Repeats {
    /// Keeps `e` when M4 reads its kind; it is counted only when `counts` (it is in the window).
    pub fn see(&mut self, e: &Event, counts: bool) {
        if READS.contains(&e.kind.as_str()) {
            self.events.push((e.clone(), counts));
        }
    }

    pub fn row(mut self) -> Row {
        self.events.sort_by(|(a, _), (b, _)| {
            let rank = |e: &Event| READS.iter().position(|k| *k == e.kind).unwrap_or(READS.len());
            (a.ts, rank(a), &a.decision_id, a.seq).cmp(&(b.ts, rank(b), &b.decision_id, b.seq))
        });
        let mut shown = Shown::default();
        for (e, counts) in &self.events {
            shown.see(e, *counts);
        }
        shown.row()
    }
}

/// The kinds M4 reads, in the order it reads those of one instant: a question settled in an instant is settled
/// before anything else of that instant is read.
const READS: &[&str] = &[
    ty::DECISION_ANSWERED,
    ty::DECISION_SUPERSEDED,
    ty::DECISION_DONE,
    ty::DECISION_DROPPED,
    ty::DECISION_ASKED,
    ty::DECISION_JOINED,
    ty::DECISION_WAITING,
];

/// The showings so far, read in time order.
#[derive(Default)]
struct Shown {
    /// Decisions answered, done or dropped.
    settled: HashSet<String>,
    calls: HashMap<String, Call>,
    calls_held: u64,
    /// By words: the decision the box last showed them in, and the last one asked in them on the command line.
    last_shown: HashMap<String, String>,
    last_unknown: HashMap<String, String>,
    while_waiting: u64,
    after_answer: u64,
    unknown_delivery: u64,
    refused_copies: u64,
}

impl Shown {
    /// Reads `e`; a showing is counted only when `counts` (it is in the window), but every showing is remembered.
    fn see(&mut self, e: &Event, counts: bool) {
        self.close_calls(Some(e.ts));
        let decision = e.decision_id.clone();
        match e.kind.as_str() {
            ty::DECISION_ASKED => {
                let (Some(d), Some(key)) = (decision, text(e, "question_key")) else { return };
                match text(e, "call") {
                    Some(call) => self.hold(call, e.ts, counts, d, key),
                    None => self.show(key, d, false, counts),
                }
            }
            ty::DECISION_JOINED => {
                if let (Some(d), Some(key), Some(call)) = (decision, text(e, "question_key"), text(e, "call")) {
                    self.hold(call, e.ts, counts, d, key);
                }
            }
            ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED | ty::DECISION_DONE | ty::DECISION_DROPPED => {
                self.settled.extend(decision);
            }
            ty::DECISION_WAITING => self.refused_copies += u64::from(counts),
            _ => {}
        }
    }

    fn hold(&mut self, call: String, at: Ts, counts: bool, decision: String, key: String) {
        let calls_held = &mut self.calls_held;
        let held = self.calls.entry(call).or_insert_with(|| {
            *calls_held += 1;
            Call { at, order: *calls_held, counts, questions: Vec::new() }
        });
        held.questions.push((decision, key));
    }

    /// Settles the calls of instants before `now` (all of them with `None`): every answer given in their instant has
    /// been read by then.
    fn close_calls(&mut self, now: Option<Ts>) {
        let before = |c: &Call| now.is_none_or(|t| c.at < t);
        let done: Vec<String> = self.calls.iter().filter(|(_, c)| before(c)).map(|(id, _)| id.clone()).collect();
        let mut closed: Vec<Call> = done.iter().filter_map(|id| self.calls.remove(id)).collect();
        closed.sort_by_key(|c| (c.at, c.order));
        for call in closed {
            if call.questions.iter().all(|(d, _)| self.settled.contains(d)) {
                continue;
            }
            for (decision, key) in call.questions {
                self.show(key, decision, true, call.counts);
            }
        }
    }

    /// Records `decision` worded `key`, shown by the box or (`by_box` false) asked where nobody sees it shown, and
    /// counts it when those words were shown before.
    fn show(&mut self, key: String, decision: String, by_box: bool, counts: bool) {
        let asked_unseen = self.last_unknown.contains_key(&key);
        match (by_box, self.last_shown.get(&key)) {
            _ if !counts => {}
            (true, Some(prev)) if self.settled.contains(prev) => self.after_answer += 1,
            (true, Some(_)) => self.while_waiting += 1,
            (_, shown) if shown.is_some() || asked_unseen => self.unknown_delivery += 1,
            _ => {}
        }
        let last = if by_box { &mut self.last_shown } else { &mut self.last_unknown };
        last.insert(key, decision);
    }

    fn row(mut self) -> Row {
        self.close_calls(None);
        Row::of(M4, self.while_waiting + self.after_answer)
            .part("while_waiting", self.while_waiting)
            .part("after_answer", self.after_answer)
            .part("unknown_delivery_not_counted", self.unknown_delivery)
            .part("refused_copies_not_counted", self.refused_copies)
    }
}

fn text(e: &Event, k: &str) -> Option<String> {
    e.data.get(k).and_then(Value::as_str).map(str::to_string)
}
