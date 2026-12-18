//! Room messages: status messages agents write (M2), copies that never reached a session that went away with
//! nobody told (M7), and a message delivered again (M8) or its words sent again (M8.resend).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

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
    definition: "Inbox copies of a message (one per recipient session) not delivered by the window's end, whose \
                 session ended or became unreachable while the copy waited, and about which nobody was told: the \
                 message was not escalated, and loom posted the owner no notice when it marked that session \
                 unreachable. A send held for a name tells its sender at once and is not counted; a copy still \
                 waiting on a live session is shown as still_waiting.",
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
    definition: "A delivered copy whose words equal one the same sender (session and subagent, or loom's service) \
                 sent the same recipient (session and subagent) within the hour before, under a new message id. \
                 Words are compared by key; the log has no op id that marks a resend.",
};

const RESEND_WITHIN: Duration = Duration::from_secs(3600);

struct Copy {
    msg: String,
    went_away: bool,
    owner_told: bool,
}

pub struct Messages {
    w: Window,
    fyi: HashMap<&'static str, u64>,
    copies: Vec<Copy>,
    /// Undelivered copies per session that is still there, by index into `copies`.
    waiting: HashMap<String, Vec<usize>>,
    /// Sessions gone now, and whether the owner was told.
    gone: HashMap<String, bool>,
    escalated: HashSet<String>,
    last_owner_notice: Option<Ts>,
    delivered: HashSet<(String, String, String)>,
    duplicates: u64,
    last_words: HashMap<(String, String, String), Ts>,
    resends: u64,
}

impl Messages {
    pub fn new(w: Window) -> Messages {
        Messages {
            w,
            fyi: HashMap::new(),
            copies: Vec::new(),
            waiting: HashMap::new(),
            gone: HashMap::new(),
            escalated: HashSet::new(),
            last_owner_notice: None,
            delivered: HashSet::new(),
            duplicates: 0,
            last_words: HashMap::new(),
            resends: 0,
        }
    }

    pub fn see(&mut self, e: &Event) {
        match e.kind.as_str() {
            ty::MSG_SENT => self.sent(e),
            ty::MSG_RECEIVED => self.received(e),
            ty::MSG_ESCALATED => {
                self.escalated.extend(e.subject.clone());
            }
            ty::SESSION_ENDED => self.went(e.session_id.as_deref(), false),
            ty::SESSION_UNREACHABLE => {
                let told = self.last_owner_notice == Some(e.ts);
                self.went(e.subject.as_deref(), told);
            }
            _ => {
                if let Some(s) = &e.session_id {
                    self.gone.remove(s);
                }
            }
        }
    }

    fn sent(&mut self, e: &Event) {
        let flag = |k: &str| e.data.get(k).and_then(Value::as_bool).unwrap_or(false);
        let service = e.actor_id.starts_with("service:");
        if service && flag("to_owner") {
            self.last_owner_notice = Some(e.ts);
        }
        if e.data.get("kind").and_then(Value::as_str) != Some("fyi") {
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

    fn received(&mut self, e: &Event) {
        let Some(session) = &e.to_session else { return };
        let s = |k: &str| e.data.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let recipient = format!("{session}/{}", s("to_agent"));
        if !self.delivered.insert((s("msg"), session.clone(), s("to_agent"))) {
            self.duplicates += 1;
        }
        let sender = match s("from_session").as_str() {
            "" => s("from_actor"),
            from => format!("{from}/{}", s("from_agent")),
        };
        if let Some(prev) = self.last_words.insert((sender, recipient, s("text_key")), e.ts)
            && e.ts.unix_ms() - prev.unix_ms() < RESEND_WITHIN.as_millis() as i64
        {
            self.resends += 1;
        }
        if e.delivered_at.is_some_and(|at| at < self.w.to) {
            return;
        }
        let gone = self.gone.get(session).copied();
        self.copies.push(Copy { msg: s("msg"), went_away: gone.is_some(), owner_told: gone.unwrap_or(false) });
        if gone.is_none() {
            self.waiting.entry(session.clone()).or_default().push(self.copies.len() - 1);
        }
    }

    fn went(&mut self, session: Option<&str>, owner_told: bool) {
        let Some(session) = session else { return };
        for i in self.waiting.remove(session).unwrap_or_default() {
            self.copies[i].went_away = true;
            self.copies[i].owner_told |= owner_told;
        }
        self.gone.insert(session.to_string(), owner_told);
    }

    pub fn rows(self) -> Vec<Row> {
        let fyi = |k: &str| self.fyi.get(k).copied().unwrap_or(0);
        let gone: Vec<&Copy> = self.copies.iter().filter(|c| c.went_away).collect();
        let escalated = gone.iter().filter(|c| self.escalated.contains(&c.msg)).count() as u64;
        let owner_told = gone.iter().filter(|c| c.owner_told && !self.escalated.contains(&c.msg)).count() as u64;
        let lost = gone.len() as u64 - escalated - owner_told;
        vec![
            Row::of(M2, fyi("agents") + fyi("subagents"))
                .part("agents", fyi("agents"))
                .part("subagents", fyi("subagents"))
                .part("loom_notices_not_counted", fyi("loom_notices"))
                .part("people_not_counted", fyi("people")),
            Row::of(M7, lost)
                .part("owner_told", owner_told)
                .part("escalated", escalated)
                .part("still_waiting", (self.copies.len() - gone.len()) as u64),
            Row::of(M8, self.duplicates),
            Row::of(M8_RESEND, self.resends),
        ]
    }
}
