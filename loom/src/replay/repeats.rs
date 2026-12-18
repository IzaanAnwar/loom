//! M4: the same question presented to the owner again. A question is presented when the question box shows it: a
//! pop-up call (one AskUserQuestion, `call`) is shown unless every question in it was answered before the box opened,
//! by an owner rule in the same instant or by an earlier answer loom reused. A question opened from the command line
//! goes to the board and the asker's "Needs you" block, which the log cannot see being read: its delivery is
//! unknown, so a repeat involving one is shown apart, never counted. Each presentation is keyed by the words it had
//! then, so a later reword changes nothing.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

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
    definition: "A question shown to the owner whose words match one shown in the 24 hours before, while that one \
                 still waited or after its answer. Shown means the question box opened on it: a pop-up call is shown \
                 unless every question in it was answered before it opened (by an owner rule, or an answer loom \
                 reused). Words are those the question had when shown (what, ask, options and item, lowercased, \
                 without punctuation or D-n ids). A question asked on the command line reaches the board, whose \
                 reading the log does not record: repeats involving one are shown as unknown_delivery, not counted. \
                 Copies loom refused (decision.waiting) are shown apart.",
};

/// How far back a question counts as presented already.
const SAME_WITHIN: Duration = Duration::from_secs(24 * 3600);

/// A question shown, or opened where the log cannot see it shown.
#[derive(Clone)]
struct Shown {
    decision: String,
    at: Ts,
}

/// One pop-up call's questions, held until every event of its instant is read.
struct Call {
    at: Ts,
    questions: Vec<(String, String)>,
}

#[derive(Default)]
pub struct Repeats {
    /// Each decision's words now, by key: what a later showing of it presents.
    words: HashMap<String, String>,
    /// Decisions answered, done or dropped.
    settled: HashSet<String>,
    calls: HashMap<String, Call>,
    /// By question: the last time the box showed it, and the last command-line ask of it.
    last_shown: HashMap<String, Shown>,
    last_unknown: HashMap<String, Shown>,
    while_waiting: u64,
    after_answer: u64,
    unknown_delivery: u64,
    refused_copies: u64,
}

impl Repeats {
    pub fn see(&mut self, e: &Event) {
        self.close_calls(Some(e.ts));
        let decision = e.decision_id.clone();
        match e.kind.as_str() {
            ty::DECISION_ASKED => {
                let (Some(d), Some(key)) = (decision, text(e, "question_key")) else { return };
                self.words.insert(d.clone(), key.clone());
                match text(e, "call") {
                    Some(call) => self.hold(call, e.ts, d, key),
                    None => self.show(key, Shown { decision: d, at: e.ts }, false),
                }
            }
            ty::DECISION_JOINED => {
                let (Some(d), Some(call)) = (decision, text(e, "call")) else { return };
                if let Some(key) = self.words.get(&d).cloned() {
                    self.hold(call, e.ts, d, key);
                }
            }
            ty::DECISION_REWORDED => {
                if let (Some(d), Some(key)) = (decision, text(e, "question_key")) {
                    self.words.insert(d, key);
                }
            }
            ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED | ty::DECISION_DONE | ty::DECISION_DROPPED => {
                self.settled.extend(decision);
            }
            ty::DECISION_WAITING => self.refused_copies += 1,
            _ => {}
        }
    }

    fn hold(&mut self, call: String, at: Ts, decision: String, key: String) {
        self.calls.entry(call).or_insert_with(|| Call { at, questions: Vec::new() }).questions.push((decision, key));
    }

    /// Settles the calls of instants before `now` (all of them with `None`): every answer given in their instant has
    /// been read by then.
    fn close_calls(&mut self, now: Option<Ts>) {
        let before = |c: &Call| now.is_none_or(|t| c.at < t);
        let done: Vec<String> = self.calls.iter().filter(|(_, c)| before(c)).map(|(id, _)| id.clone()).collect();
        let mut closed: Vec<Call> = done.iter().filter_map(|id| self.calls.remove(id)).collect();
        closed.sort_by_key(|c| c.at);
        for call in closed {
            if call.questions.iter().all(|(d, _)| self.settled.contains(d)) {
                continue;
            }
            for (decision, key) in call.questions {
                self.show(key, Shown { decision, at: call.at }, true);
            }
        }
    }

    /// Records `now`, shown by the box or (`by_box` false) asked where nobody sees it shown, and counts it when a
    /// showing of its question came within the day before.
    fn show(&mut self, key: String, now: Shown, by_box: bool) {
        let recent =
            |m: &HashMap<String, Shown>| m.get(&key).filter(|p| within(p.at, now.at)).map(|p| p.decision.clone());
        let (shown, unknown) = (recent(&self.last_shown), recent(&self.last_unknown));
        match (by_box, shown) {
            (true, Some(prev)) if self.settled.contains(&prev) => self.after_answer += 1,
            (true, Some(_)) => self.while_waiting += 1,
            (_, shown) if shown.is_some() || unknown.is_some() => self.unknown_delivery += 1,
            _ => {}
        }
        let last = if by_box { &mut self.last_shown } else { &mut self.last_unknown };
        last.insert(key, now);
    }

    pub fn row(mut self) -> Row {
        self.close_calls(None);
        Row::of(M4, self.while_waiting + self.after_answer)
            .part("while_waiting", self.while_waiting)
            .part("after_answer", self.after_answer)
            .part("unknown_delivery_not_counted", self.unknown_delivery)
            .part("refused_copies_not_counted", self.refused_copies)
    }
}

fn within(earlier: Ts, now: Ts) -> bool {
    now.unix_ms() - earlier.unix_ms() < SAME_WITHIN.as_millis() as i64
}

fn text(e: &Event, k: &str) -> Option<String> {
    e.data.get(k).and_then(Value::as_str).map(str::to_string)
}
