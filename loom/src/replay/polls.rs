//! M1: polling.

use std::collections::HashMap;

use serde_json::Value;

use super::{Basis, Goal, Measure, Row, Unit};
use crate::cli::hook::poll::{Looks, Poll};
use crate::domain::event::ty;
use crate::domain::model::Event;

/// M1, model calls spent polling.
pub const M1: Measure = Measure {
    id: "M1",
    name: "Model calls spent polling",
    unit: Unit::Calls,
    goal: Goal::Thousandfold,
    basis: Basis::Proxy,
    definition: "Bash calls that wait for something mechanical, as `cli/hook/poll.rs` reads them: a `sleep`; a CI \
                 watch (`gh pr checks --watch`, `gh run watch`); or a call that only reads state the same agent \
                 already read in the last 10 minutes, with no recorded push that moved a head of that repository \
                 since. State is read per facet of one repository (named by -R, else the directory the call ran \
                 in): a PR's checks, head, state, mergeability or review (`gh pr checks`, `gh pr view --json` with \
                 state fields only), a run (`gh run view` without logs), a run list with its filters, a commit's \
                 checks (`gh api` check and status paths). A first read of any facet, and a read of a PR's words or a \
                 run's logs, is not a poll. Each Bash call stands for the model call that issued it: the log has no \
                 model-turn ids.",
};

#[derive(Default)]
pub struct Polls {
    /// Per run (a session's main agent or a subagent), as the guard sees its caller.
    looks: HashMap<String, Looks>,
    ran: HashMap<&'static str, u64>,
}

impl Polls {
    pub fn see(&mut self, e: &Event) {
        let Some(caller) = e.run_id.as_ref().or(e.session_id.as_ref()) else { return };
        let looks = self.looks.entry(caller.clone()).or_default();
        match e.kind.as_str() {
            ty::GIT_PUSH if e.data.get("changed").and_then(Value::as_bool) == Some(true) => {
                looks.pushed(e.data.get("repo").and_then(Value::as_str));
            }
            ty::TOOL_BASH => {
                if let Some(poll) = e.subject.as_deref().and_then(|c| looks.see(c, None, e.ts)) {
                    *self.ran.entry(poll.as_str()).or_default() += 1;
                }
            }
            _ => {}
        }
    }

    pub fn row(&self) -> Row {
        let ran = |p: Poll| self.ran.get(p.as_str()).copied().unwrap_or(0);
        Row::of(M1, ran(Poll::Sleep) + ran(Poll::Watch) + ran(Poll::Reread))
            .part("sleep", ran(Poll::Sleep))
            .part("watch", ran(Poll::Watch))
            .part("reread", ran(Poll::Reread))
    }
}
