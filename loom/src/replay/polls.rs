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
                 already read, with nothing moved in that repository since and no CI or head wait of the agent's \
                 fired: no push by anyone that moved a head (a push recorded before pushes said whether they moved \
                 one counts as moving it) and no `gh` write of the agent's own (a PR merged, readied, closed, \
                 reopened, edited, reviewed or opened; a run rerun or cancelled; a workflow run; an api write). No \
                 gap makes a reread new, and nor does a timer, a timeout or another wait's end: until then, the \
                 state can only move in a way a wait would have told the agent. State is read per facet of one \
                 repository (named by -R, else the directory the call ran in): a PR's checks, head, state, \
                 mergeability or review (`gh pr checks`, `gh pr view --json` with state fields only), a run (`gh run \
                 view` without logs), a run list with its filters, a commit's checks (`gh api` check and status \
                 paths). A first read of any facet, and a read of a PR's words or a run's logs, is not a poll. A \
                 call the pre-bash guard refused (poll.refused) counts too: its model call was spent. Each Bash call \
                 stands for the model call that issued it: the log has no model-turn ids. With rules: when the guard \
                 judged every Bash call of the window (tool.bash poll_guard), what it left is what the log shows, \
                 its refusals and any poll that got past it; for any other window it is unknown.",
};

#[derive(Default)]
pub struct Polls {
    /// Per run (a session's main agent or a subagent), as the guard sees its caller. A push starts all of them over.
    looks: HashMap<String, Looks>,
    ran: HashMap<&'static str, u64>,
    refused: u64,
    bash_calls: u64,
    guarded_calls: u64,
}

impl Polls {
    /// Reads `e`; a call is counted only when `counts` (it is in the window), but every call is remembered.
    pub fn see(&mut self, e: &Event, counts: bool) {
        match e.kind.as_str() {
            ty::POLL_REFUSED => self.refused += u64::from(counts),
            ty::TOOL_BASH if counts => {
                self.bash_calls += 1;
                self.guarded_calls += u64::from(e.data.get("poll_guard").and_then(Value::as_bool) == Some(true));
            }
            ty::GIT_PUSH => {
                self.looks.values_mut().for_each(|looks| _ = looks.see_event(e));
                return;
            }
            _ => {}
        }
        let Some(caller) = e.run_id.as_ref().or(e.session_id.as_ref()) else { return };
        if let Some(poll) = self.looks.entry(caller.clone()).or_default().see_event(e)
            && counts
        {
            *self.ran.entry(poll.as_str()).or_default() += 1;
        }
    }

    pub fn row(&self) -> Row {
        let ran = |p: Poll| self.ran.get(p.as_str()).copied().unwrap_or(0);
        let seen = ran(Poll::Sleep) + ran(Poll::Watch) + ran(Poll::Reread) + self.refused;
        let mut row = Row::of(M1, seen)
            .part("sleep", ran(Poll::Sleep))
            .part("watch", ran(Poll::Watch))
            .part("reread", ran(Poll::Reread))
            .part("refused", self.refused);
        let guarded = self.bash_calls > 0 && self.guarded_calls == self.bash_calls;
        row.with_rules = guarded.then_some(seen);
        row
    }
}
