//! `loom replay`: the Room and Brief measures (M1 to M10 but M3, which lives in the owner's prompts) counted from
//! loom's own event log over a window, in one pass in log order. Every event is first cut down to what the measures
//! read (`sanitize`), so a measure on the live log and on a checked-in fixture reads the same thing. `seen` is
//! what the log shows; `with_rules` is what loom's rules would have left of it, filled in by each rule as it lands,
//! from the same code its hook or command runs. A window from before a rule shows its replay; a window after it
//! shows the live count. Each measure's definition is the `Measure` constant in its module.

mod asks;
mod idle;
mod messages;
pub mod overlaps;
mod polls;
mod repeats;
pub mod sanitize;

pub use asks::{question_key, words_key};

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Decision, Event, RunKind};
use crate::error::Result;
use crate::store::{DecisionQuery, EventQuery, Reader, RunQuery};

const PAGE: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub from: Ts,
    pub to: Ts,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub from: Ts,
    pub to: Ts,
    pub measures: Vec<Row>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unit {
    Calls,
    Messages,
    Asks,
    Answers,
    Warnings,
    Minutes,
}

impl Unit {
    pub fn as_str(self) -> &'static str {
        match self {
            Unit::Calls => "calls",
            Unit::Messages => "messages",
            Unit::Asks => "asks",
            Unit::Answers => "answers",
            Unit::Warnings => "warnings",
            Unit::Minutes => "minutes",
        }
    }
}

/// What a measure must reach (design §2.2): a thousandth of what the log shows, or nothing at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Goal {
    Thousandfold,
    Zero,
}

/// How directly the log records what a measure names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// The log records the thing itself.
    Recorded,
    /// The log records a stand-in for it, named in the definition.
    Proxy,
    /// Inferred from words or timing; the definition says how.
    Estimate,
}

/// A measure's one definition: what it counts, how, and what the log lacks for it.
#[derive(Clone, Copy, Debug)]
pub struct Measure {
    pub id: &'static str,
    pub name: &'static str,
    pub unit: Unit,
    pub goal: Goal,
    pub basis: Basis,
    pub definition: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub measure: String,
    pub unit: Unit,
    pub basis: Basis,
    pub definition: String,
    pub seen: u64,
    /// When part of `seen` rests on an estimate, the least the log allows: the count is the range `seen_low` to
    /// `seen`, never one number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_low: Option<u64>,
    /// What the rules that exist would have left; `None` until the rule for this measure is built.
    pub with_rules: Option<u64>,
    pub goal: Goal,
    /// The most `with_rules` may be for the goal.
    pub target: u64,
    /// `seen` split by cause, and what the log could not count, for reading the number.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<String, u64>,
}

impl Row {
    fn of(m: Measure, seen: u64) -> Row {
        let target = match m.goal {
            Goal::Thousandfold => seen / 1000,
            Goal::Zero => 0,
        };
        Row {
            id: m.id.into(),
            measure: m.name.into(),
            unit: m.unit,
            basis: m.basis,
            definition: m.definition.into(),
            seen,
            seen_low: None,
            with_rules: None,
            goal: m.goal,
            target,
            parts: BTreeMap::new(),
        }
    }

    /// When `estimated`, the count is a range: at least `low` (which leaves out what was estimated), at most `seen`.
    fn at_least_when(mut self, estimated: bool, low: u64) -> Row {
        self.seen_low = estimated.then_some(low);
        self
    }

    fn part(mut self, name: &str, n: u64) -> Row {
        self.parts.insert(name.into(), n);
        self
    }

    /// Whether the rules meet the goal; `None` while no rule replays this measure.
    pub fn met(&self) -> Option<bool> {
        self.with_rules.map(|n| n <= self.target)
    }
}

/// What the measures look up besides the events, read once: which runs are subagents, and each question's words
/// over time.
#[derive(Default)]
pub struct Known {
    pub subagent_runs: HashSet<String>,
    wordings: HashMap<String, Wording>,
}

/// One question's words: those it was opened in, then each reword's, with the seq of the reword, oldest first.
struct Wording {
    opened: String,
    rewords: Vec<(i64, String)>,
}

impl Known {
    pub fn read(r: &dyn Reader) -> Result<Known> {
        let runs = r.runs(&RunQuery::default())?;
        let subagent_runs = runs.into_iter().filter(|run| run.kind != RunKind::Session).map(|run| run.id).collect();
        let decisions: HashMap<String, Decision> =
            r.decisions(&DecisionQuery::default())?.into_iter().map(|d| (d.id.clone(), d)).collect();
        let mut wordings: HashMap<String, Wording> = HashMap::new();
        let rewords = r.events(&EventQuery { kinds: vec![ty::DECISION_REWORDED.into()], ..Default::default() })?;
        for e in &rewords {
            let Some(d) = e.decision_id.as_ref().and_then(|id| decisions.get(id)) else { continue };
            let words = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            let key =
                |v: &Value| asks::words_key(&words(v, "what"), &words(v, "ask"), &d.options, d.work_id.as_deref());
            let w = wordings.entry(d.id.clone()).or_insert_with(|| Wording {
                opened: e.data.get("before").map_or_else(|| asks::question_key(d), key),
                rewords: Vec::new(),
            });
            w.rewords.push((e.seq, key(&e.data)));
        }
        for (id, d) in &decisions {
            wordings
                .entry(id.clone())
                .or_insert_with(|| Wording { opened: asks::question_key(d), rewords: Vec::new() });
        }
        Ok(Known { subagent_runs, wordings })
    }

    /// The words `decision` had right after event `seq`: those of the last reword up to it, else its opening words.
    pub fn words_at(&self, decision: &str, seq: i64) -> Option<&str> {
        let w = self.wordings.get(decision)?;
        let reworded = w.rewords.iter().rev().find(|(at, _)| *at <= seq).map(|(_, key)| key);
        Some(reworded.unwrap_or(&w.opened))
    }
}

/// The events of `w` the measures read, cut down by `sanitize`, in log order: what `measure` counts and what a
/// fixture holds.
pub fn sanitized(r: &dyn Reader, w: Window, mut each: impl FnMut(Event) -> Result<()>) -> Result<()> {
    let known = Known::read(r)?;
    let mut after = None;
    loop {
        let page = r.events(&EventQuery {
            after_seq: after,
            kinds: sanitize::KINDS.iter().map(|k| k.to_string()).collect(),
            since: Some(w.from),
            until: Some(w.to),
            limit: Some(PAGE),
            ..Default::default()
        })?;
        let Some(last) = page.last() else { return Ok(()) };
        after = Some(last.seq);
        let full = page.len() == PAGE;
        for e in &page {
            each(sanitize::event(e, &known))?;
        }
        if !full {
            return Ok(());
        }
    }
}

/// Every measure over `w`, from the log `r` reads.
/// Each measure reads the log from its start, so what happened before the window (a question shown, a state read,
/// a session gone) is known in it, and counts only what happened in the window.
pub fn measure(r: &dyn Reader, w: Window) -> Result<Report> {
    let mut tally = Tally::new(w);
    sanitized(r, Window { from: Ts::from_unix_ms(0), to: w.to }, |e| {
        tally.see(&e);
        Ok(())
    })?;
    Ok(tally.report())
}

/// The measures' running counts over sanitized events; each event goes to every measure that reads its type.
struct Tally {
    w: Window,
    polls: polls::Polls,
    messages: messages::Messages,
    asks: asks::Asks,
    repeats: repeats::Repeats,
    idle: idle::Idle,
    overlaps: overlaps::Overlaps,
}

impl Tally {
    fn new(w: Window) -> Tally {
        Tally {
            w,
            polls: Default::default(),
            messages: messages::Messages::new(w),
            asks: Default::default(),
            repeats: Default::default(),
            idle: Default::default(),
            overlaps: Default::default(),
        }
    }

    fn see(&mut self, e: &Event) {
        let counts = e.ts >= self.w.from;
        self.polls.see(e, counts);
        self.messages.see(e, counts);
        self.asks.see(e, counts);
        self.repeats.see(e, counts);
        self.idle.see(e);
        self.overlaps.see(e, counts);
    }

    fn report(self) -> Report {
        let mut measures = vec![self.polls.row(), self.idle.row(self.w), self.overlaps.row(), self.repeats.row()];
        measures.extend(self.messages.rows());
        measures.extend(self.asks.rows(self.w));
        measures.sort_by_key(|m| order(&m.id));
        Report { from: self.w.from, to: self.w.to, measures }
    }
}

/// `M8` before `M8.resend` before `M9`.
fn order(id: &str) -> (u32, String) {
    let (n, rest) = id[1..].split_once('.').unwrap_or((&id[1..], ""));
    (n.parse().unwrap_or(u32::MAX), rest.to_string())
}

/// Every difference between a recorded report and a new one: its window, a row recorded twice, a row missing on
/// either side, and any field of a row, its parts and definition included.
pub fn differences(recorded: &Report, now: &Report) -> Vec<String> {
    let mut out = Vec::new();
    if (recorded.from, recorded.to) != (now.from, now.to) {
        out.push(format!("window: recorded {}..{}, now {}..{}", recorded.from, recorded.to, now.from, now.to));
    }
    let ids = |r: &Report| r.measures.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    let (want, got) = (ids(recorded), ids(now));
    for (side, list) in [("recorded", &want), ("measured", &got)] {
        if list.iter().collect::<HashSet<_>>().len() != list.len() {
            out.push(format!("a measure is {side} twice: {list:?}"));
        }
    }
    out.extend(want.iter().filter(|id| !got.contains(id)).map(|id| format!("{id}: recorded, not measured now")));
    out.extend(got.iter().filter(|id| !want.contains(id)).map(|id| format!("{id}: measured now, not recorded")));
    for w in &recorded.measures {
        if let Some(g) = now.measures.iter().find(|m| m.id == w.id)
            && g != w
        {
            let show = |r: &Row| serde_json::to_string(r).unwrap_or_default();
            out.push(format!("{}: recorded {}\n    now {}", w.id, show(w), show(g)));
        }
    }
    out
}
