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
                 already read, with nothing moved in that repository since: no push by anyone that moved a head (a \
                 push recorded before pushes said whether they moved one counts as moving it) and no `gh` write of \
                 the agent's own (a PR merged, readied, closed, reopened, edited, reviewed or opened; a run rerun or \
                 cancelled; a workflow run; an api write). No gap makes a reread new: until then, the state can only \
                 move in a way a wait would have told the agent. State is read per facet of one repository (named \
                 by -R, else the directory the call ran in): a PR's checks, head, state, mergeability or review \
                 (`gh pr checks`, `gh pr view --json` with state fields only), a run (`gh run view` without logs), \
                 a run list with its filters, a commit's checks (`gh api` check and status paths). A first read of \
                 any facet, and a read of a PR's words or a run's logs, is not a poll. Each Bash call stands for \
                 the model call that issued it: the log has no model-turn ids.",
};

#[derive(Default)]
pub struct Polls {
    /// Per run (a session's main agent or a subagent), as the guard sees its caller. A push starts all of them over.
    looks: HashMap<String, Looks>,
    ran: HashMap<&'static str, u64>,
}

impl Polls {
    /// Reads `e`; a poll is counted only when `counts` (the call is in the window).
    pub fn see(&mut self, e: &Event, counts: bool) {
        match e.kind.as_str() {
            ty::GIT_PUSH if e.data.get("changed").and_then(Value::as_bool) != Some(false) => {
                let repo = e.data.get("repo").and_then(Value::as_str);
                self.looks.values_mut().for_each(|looks| looks.moved(repo));
            }
            ty::TOOL_BASH => {
                let Some(caller) = e.run_id.as_ref().or(e.session_id.as_ref()) else { return };
                let looks = self.looks.entry(caller.clone()).or_default();
                if let Some(poll) = e.subject.as_deref().and_then(|c| looks.see(c, None))
                    && counts
                {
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
