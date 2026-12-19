//! M10: agent time idle on its own open question.

use std::collections::HashMap;
use std::time::Duration;

use super::{Basis, Goal, Measure, Row, Unit, Window};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Event;

/// M10, agent time idle on its own open question.
pub const M10: Measure = Measure {
    id: "M10",
    name: "Agent time idle on its own open question",
    unit: Unit::Minutes,
    goal: Goal::Thousandfold,
    basis: Basis::Estimate,
    definition: "Minutes an agent (a run: a session's main agent or a subagent) made no tool call, edit, test run \
                 or message while a question it asked the owner was open: from the question to the first of its \
                 next act, the question's answer or close, its run's or session's end, or the window's end. Waits \
                 that overlap count once per agent; a stretch under 15 minutes is a long turn and not counted. A \
                 stretch that began before the window counts its minutes inside it. \
                 Idleness is read from gaps in the recorded activity.",
};

/// A gap shorter than this is a long turn, not an idle agent.
const IDLE_FROM: Duration = Duration::from_secs(15 * 60);

/// What an agent does when it is not waiting.
const ACTIVITY: &[&str] = &[ty::TOOL_BASH, ty::FILE_CHANGED, ty::TEST_RAN, ty::MSG_SENT];

#[derive(Default)]
pub struct Idle {
    /// Each agent's open waits: the question and when it was asked.
    open: HashMap<String, Vec<(String, Ts)>>,
    session_of: HashMap<String, String>,
    spans: HashMap<String, Vec<(Ts, Ts)>>,
}

impl Idle {
    pub fn see(&mut self, e: &Event) {
        let agent = e.run_id.clone().or_else(|| e.session_id.clone());
        match e.kind.as_str() {
            ty::DECISION_ASKED if e.actor_id.starts_with("agent:") => {
                let (Some(agent), Some(d)) = (agent, e.decision_id.clone()) else { return };
                if let Some(s) = &e.session_id {
                    self.session_of.insert(agent.clone(), s.clone());
                }
                self.open.entry(agent).or_default().push((d, e.ts));
            }
            ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED | ty::DECISION_DONE | ty::DECISION_DROPPED => {
                let Some(d) = &e.decision_id else { return };
                let holders: Vec<String> =
                    self.open.iter().filter(|(_, w)| w.iter().any(|(q, _)| q == d)).map(|(a, _)| a.clone()).collect();
                for a in holders {
                    self.end(&a, e.ts, Some(d));
                }
            }
            ty::RUN_ENDED | ty::RUN_LOST => {
                if let Some(run) = &e.run_id {
                    self.end(&run.clone(), e.ts, None);
                }
            }
            ty::SESSION_ENDED => {
                let Some(s) = &e.session_id else { return };
                let agents: Vec<String> =
                    self.session_of.iter().filter(|(_, v)| *v == s).map(|(a, _)| a.clone()).collect();
                for a in agents {
                    self.end(&a, e.ts, None);
                }
            }
            k if ACTIVITY.contains(&k) => {
                if let Some(a) = agent {
                    self.end(&a, e.ts, None);
                }
            }
            _ => {}
        }
    }

    /// Ends `agent`'s waits at `at`: one question's, or all of them.
    fn end(&mut self, agent: &str, at: Ts, question: Option<&str>) {
        let Some(waits) = self.open.get_mut(agent) else { return };
        let spans = self.spans.entry(agent.to_string()).or_default();
        waits.retain(|(q, from)| {
            let ends = question.is_none_or(|d| d == q);
            if ends {
                spans.push((*from, at));
            }
            !ends
        });
    }

    pub fn row(mut self, w: Window) -> Row {
        let agents: Vec<String> = self.open.keys().cloned().collect();
        for a in agents {
            self.end(&a, w.to, None);
        }
        let mut idle_ms = 0;
        for spans in self.spans.values_mut() {
            spans.sort();
            let mut merged: Vec<(Ts, Ts)> = Vec::new();
            for &(from, to) in spans.iter() {
                match merged.last_mut() {
                    Some(last) if from <= last.1 => last.1 = last.1.max(to),
                    _ => merged.push((from, to)),
                }
            }
            let idle = merged.iter().filter(|(from, to)| to.unix_ms() - from.unix_ms() >= IDLE_FROM.as_millis() as i64);
            idle_ms += idle.map(|(from, to)| (to.unix_ms() - from.max(&w.from).unix_ms()).max(0)).sum::<i64>();
        }
        Row::of(M10, (idle_ms / 60_000) as u64)
    }
}
