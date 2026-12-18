//! Room messages: status messages agents write (M2), copies that never reached a session that went away with
//! nobody told (M7), and a message delivered again (M8) or its words sent again (M8.resend).

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use super::{Basis, Goal, Measure, Row, Unit, Window};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Event;

/// M2, status messages written by agents.
pub const M2: Measure = Measure {
    id: "M2",
    name: "Status messages written by agents",
    unit: Unit::Messages,
    goal: Goal::Thousandfold,
    basis: Basis::Recorded,
    definition: "Room messages of kind fyi (no request, reply, handoff or ack) sent by an agent: a session's main \
                 agent or a subagent. loom's own notices and people's messages are shown apart and not counted.",
};

/// M7, messages lost without anyone knowing.
pub const M7: Measure = Measure {
    id: "M7",
    name: "Messages lost without anyone knowing",
    unit: Unit::Messages,
    goal: Goal::Zero,
    basis: Basis::Recorded,
    definition: "Inbox copies of a message (one per recipient session) not delivered by the window's end whose \
                 session is gone then (it ended, or loom marked it unreachable and it did nothing since), and about \
                 which nobody was told: the message was not escalated, and the owner got no notice when its session \
                 last went away. The notice is the one the unreachable record names (owner_told). Older records name \
                 none; a notice posted in the same instant may be theirs or another session's, so those copies \
                 (owner_told_by_time) make the count a range: at least the copies nobody was told about by record, \
                 at most those and the time-linked ones. A copy waiting on a session that is there at the window's \
                 end, or that loom will resume on its own (its record says fixed_by loom), is shown as still_waiting.",
};

/// M8, a message delivered again.
pub const M8: Measure = Measure {
    id: "M8",
    name: "Duplicate copies of one message",
    unit: Unit::Messages,
    goal: Goal::Zero,
    basis: Basis::Recorded,
    definition: "A second inbox copy of the same message id (M-n) for the same session and subagent.",
};

/// M8.resend, the same words sent again as a new message.
pub const M8_RESEND: Measure = Measure {
    id: "M8.resend",
    name: "The same words sent again as a new message",
    unit: Unit::Messages,
    goal: Goal::Zero,
    basis: Basis::Estimate,
    definition: "A copy delivered within the window whose words equal those of another message id the same sender \
                 (session and subagent, or loom's service) sent the same recipient (session and subagent) before, \
                 however long before: on loom's log no gap sets resends apart (two thirds come within a minute, \
                 the longest after eight hours). Another copy of the same message id is M8's, not a resend. Words \
                 are compared by key; the log has no op id that marks a resend.",
};

/// Whether the owner was told when a session went away.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Told {
    No,
    /// The unreachable record names the owner's notice.
    Recorded,
    /// An older record: a notice to the owner posted in the same instant.
    ByTime,
}

/// An undelivered copy and what happened to its session while it waited.
struct Copy {
    msg: String,
    session: String,
    told: Told,
}

pub struct Messages {
    w: Window,
    fyi: HashMap<&'static str, u64>,
    copies: Vec<Copy>,
    /// Sessions gone now, and whether the owner was told when they went.
    gone: HashMap<String, Told>,
    escalated: HashSet<String>,
    last_owner_notice: Option<Ts>,
    /// Every copy so far: message id, session, subagent.
    seen_copies: HashSet<(String, String, String)>,
    duplicates: u64,
    /// The last message id each sender sent each recipient each words in.
    last_words: HashMap<(String, String, String), String>,
    resends: u64,
}

impl Messages {
    pub fn new(w: Window) -> Messages {
        Messages {
            w,
            fyi: HashMap::new(),
            copies: Vec::new(),
            gone: HashMap::new(),
            escalated: HashSet::new(),
            last_owner_notice: None,
            seen_copies: HashSet::new(),
            duplicates: 0,
            last_words: HashMap::new(),
            resends: 0,
        }
    }

    /// Reads `e`; a message or a copy is counted only when `counts` (it is in the window).
    pub fn see(&mut self, e: &Event, counts: bool) {
        match e.kind.as_str() {
            ty::MSG_SENT => self.sent(e, counts),
            ty::MSG_RECEIVED => self.received(e, counts),
            ty::MSG_ESCALATED => {
                self.escalated.extend(e.subject.clone());
            }
            ty::SESSION_ENDED => self.went(e.session_id.as_deref(), Told::No),
            ty::SESSION_UNREACHABLE if e.data.get("fixed_by").and_then(Value::as_str) == Some("loom") => {
                if let Some(s) = &e.subject {
                    self.gone.remove(s);
                }
            }
            ty::SESSION_UNREACHABLE => {
                let told = match e.data.get("owner_told").and_then(Value::as_bool) {
                    Some(true) => Told::Recorded,
                    Some(false) => Told::No,
                    None if self.last_owner_notice == Some(e.ts) => Told::ByTime,
                    None => Told::No,
                };
                self.went(e.subject.as_deref(), told);
            }
            _ => {
                if let Some(s) = &e.session_id {
                    self.gone.remove(s);
                }
            }
        }
    }

    fn sent(&mut self, e: &Event, counts: bool) {
        let flag = |k: &str| e.data.get(k).and_then(Value::as_bool).unwrap_or(false);
        let service = e.actor_id.starts_with("service:");
        if service && flag("to_owner") {
            self.last_owner_notice = Some(e.ts);
        }
        if !counts || e.data.get("kind").and_then(Value::as_str) != Some("fyi") {
            return;
        }
        let by = match (service, e.actor_id.starts_with("agent:"), flag("subagent")) {
            (true, _, _) => "loom_notices",
            (false, true, true) => "subagents",
            (false, true, false) => "agents",
            (false, false, _) => "people",
        };
        *self.fyi.entry(by).or_default() += 1;
    }

    fn received(&mut self, e: &Event, counts: bool) {
        let Some(session) = &e.to_session else { return };
        let s = |k: &str| e.data.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let msg = s("msg");
        if !self.seen_copies.insert((msg.clone(), session.clone(), s("to_agent"))) {
            self.duplicates += u64::from(counts);
            return;
        }
        let delivered = e.delivered_at.is_some_and(|at| at < self.w.to);
        let sender = match s("from_session").as_str() {
            "" => s("from_actor"),
            from => format!("{from}/{}", s("from_agent")),
        };
        let words = (sender, format!("{session}/{}", s("to_agent")), s("text_key"));
        let earlier = self.last_words.insert(words, msg.clone());
        if counts && delivered && earlier.is_some_and(|prev| prev != msg) {
            self.resends += 1;
        }
        if counts && !delivered {
            let told = self.gone.get(session).copied().unwrap_or(Told::No);
            self.copies.push(Copy { msg, session: session.clone(), told });
        }
    }

    /// `session` went away: what its waiting copies were told is what this going was told.
    fn went(&mut self, session: Option<&str>, told: Told) {
        let Some(session) = session else { return };
        for c in self.copies.iter_mut().filter(|c| c.session == session) {
            c.told = told;
        }
        self.gone.insert(session.to_string(), told);
    }

    pub fn rows(self) -> Vec<Row> {
        let fyi = |k: &str| self.fyi.get(k).copied().unwrap_or(0);
        let (mut lost, mut escalated, mut told, mut told_by_time, mut waiting) = (0, 0, 0, 0, 0);
        for c in &self.copies {
            match (self.escalated.contains(&c.msg), self.gone.contains_key(&c.session), c.told) {
                (_, false, _) => waiting += 1,
                (true, true, _) => escalated += 1,
                (false, true, Told::Recorded) => told += 1,
                (false, true, Told::ByTime) => told_by_time += 1,
                (false, true, Told::No) => lost += 1,
            }
        }
        vec![
            Row::of(M2, fyi("agents") + fyi("subagents"))
                .part("agents", fyi("agents"))
                .part("subagents", fyi("subagents"))
                .part("loom_notices_not_counted", fyi("loom_notices"))
                .part("people_not_counted", fyi("people")),
            Row::of(M7, lost + told_by_time)
                .at_least_when(told_by_time > 0, lost)
                .part("owner_told", told)
                .part("owner_told_by_time", told_by_time)
                .part("escalated", escalated)
                .part("still_waiting", waiting),
            Row::of(M8, self.duplicates),
            Row::of(M8_RESEND, self.resends),
        ]
    }
}
