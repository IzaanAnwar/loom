//! Asks to the owner: asks past their end (M5), asks that set none and how long they stayed open (M5.age), and
//! answers an agent recorded in the owner's name (M6). The same question presented again (M4) is `repeats`.

use std::collections::HashMap;

use serde_json::Value;

use super::{Basis, Goal, Measure, Row, Unit, Window, sanitize};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Decision, Event};

/// M5, asks past the end their asker set.
pub const M5: Measure = Measure {
    id: "M5",
    name: "Asks open past their end",
    unit: Unit::Asks,
    goal: Goal::Zero,
    basis: Basis::Recorded,
    definition: "Asks opened in the window still waiting for an answer after the end their asker set: neither \
                 answered nor closed by it. Asks that set no end cannot be judged; M5.age counts them.",
};

/// M5.age, asks that set no end, and how long they stayed open.
pub const M5_AGE: Measure = Measure {
    id: "M5.age",
    name: "Asks that set no end",
    unit: Unit::Asks,
    goal: Goal::Zero,
    basis: Basis::Recorded,
    definition: "Asks opened in the window that recorded no end, so that nobody can tell when they became late. \
                 How long they stayed open (to the first answer by anyone, their close, or the window's end) is \
                 shown as the median, p90 and longest minutes, and those still open at the window's end apart. No \
                 age makes such an ask late: on loom's log their ages fall off smoothly (median 4 minutes, p90 2.5 \
                 hours, p95 8.5 hours, 98% within a day), with nothing that sets one age apart.",
};

/// M6, answers an agent recorded in the owner's name.
pub const M6: Measure = Measure {
    id: "M6",
    name: "Answers an agent gave in the owner's name",
    unit: Unit::Answers,
    goal: Goal::Zero,
    basis: Basis::Recorded,
    definition: "Answers, and replacements of an answer (decision.superseded), written by an agent and marked as \
                 the owner's: relayed (the agent recording what the owner said) or given under a full-access grant \
                 on the owner's behalf. Agent answers with neither mark are shown apart, not counted: one may be an \
                 agent answering its own question.",
};

/// The words that make a question this question: what it asks, its options and its item, normalized.
pub fn question_key(d: &Decision) -> String {
    words_key(&d.what, &d.ask, &d.options, d.work_id.as_deref())
}

/// `question_key` of a question worded `what` and `ask`, as a reword or the first wording had it.
pub fn words_key(what: &str, ask: &str, options: &[String], work: Option<&str>) -> String {
    let words = format!("{what} {ask} {} {}", options.join(" "), work.unwrap_or(""));
    let kept: Vec<String> = words
        .split_whitespace()
        .filter(|w| !is_decision_id(w))
        .map(|w| w.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    sanitize::key(&kept.join(" "))
}

fn is_decision_id(word: &str) -> bool {
    let w = word.trim_matches(|c: char| !c.is_alphanumeric());
    w.strip_prefix(['D', 'd'])
        .and_then(|n| n.strip_prefix('-'))
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

struct Ask {
    opened: Ts,
    ends: Option<Ts>,
    answered: Option<Ts>,
    closed: Option<Ts>,
}

#[derive(Default)]
pub struct Asks {
    asks: HashMap<String, Ask>,
    answers: HashMap<&'static str, u64>,
}

impl Asks {
    /// Reads `e`; an ask or an answer is counted only when `counts` (it is in the window).
    pub fn see(&mut self, e: &Event, counts: bool) {
        match e.kind.as_str() {
            ty::DECISION_ASKED if counts => self.asked(e),
            ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED => self.answered(e, counts),
            ty::DECISION_DONE | ty::DECISION_DROPPED => {
                if let Some(ask) = e.decision_id.as_ref().and_then(|id| self.asks.get_mut(id)) {
                    ask.closed.get_or_insert(e.ts);
                }
            }
            _ => {}
        }
    }

    fn asked(&mut self, e: &Event) {
        let Some(id) = &e.decision_id else { return };
        let ends = e.data.get("ends").and_then(|v| serde_json::from_value(v.clone()).ok());
        self.asks.insert(id.clone(), Ask { opened: e.ts, ends, answered: None, closed: None });
    }

    fn answered(&mut self, e: &Event, counts: bool) {
        let flag = |k: &str| e.data.get(k).and_then(Value::as_bool).unwrap_or(false);
        if counts && e.actor_id.starts_with("agent:") {
            let how = match (flag("relayed"), flag("grant")) {
                (true, _) => "relayed",
                (false, true) => "under_full_access",
                (false, false) => "unmarked_not_counted",
            };
            *self.answers.entry(how).or_default() += 1;
        }
        if let Some(ask) = e.decision_id.as_ref().and_then(|id| self.asks.get_mut(id)) {
            ask.answered.get_or_insert(e.ts);
        }
    }

    pub fn rows(&self, w: Window) -> Vec<Row> {
        let (mut past_end, mut open_at_end) = (0, 0);
        let mut ages: Vec<u64> = Vec::new();
        for ask in self.asks.values() {
            let settled = [ask.answered, ask.closed].into_iter().flatten().min();
            if let Some(end) = ask.ends {
                past_end += u64::from(settled.unwrap_or(w.to) > end && end < w.to);
                continue;
            }
            open_at_end += u64::from(settled.is_none());
            ages.push(((settled.unwrap_or(w.to).unix_ms() - ask.opened.unix_ms()).max(0) / 60_000) as u64);
        }
        ages.sort_unstable();
        let at = |q: f64| ages.get(((ages.len() as f64 * q).ceil() as usize).saturating_sub(1)).copied().unwrap_or(0);
        let n = |k: &str| self.answers.get(k).copied().unwrap_or(0);
        vec![
            Row::of(M5, past_end),
            Row::of(M5_AGE, ages.len() as u64)
                .part("median_open_minutes", at(0.5))
                .part("p90_open_minutes", at(0.9))
                .part("longest_open_minutes", ages.last().copied().unwrap_or(0))
                .part("open_at_end", open_at_end),
            Row::of(M6, n("relayed") + n("under_full_access"))
                .part("relayed", n("relayed"))
                .part("under_full_access", n("under_full_access"))
                .part("unmarked_not_counted", n("unmarked_not_counted")),
        ]
    }
}
