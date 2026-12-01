//! The one next step on an item and who owns it, read from its open decisions, what blocks it and its proof
//! matrix: "next: QA verify (Kaze): loom evidence add …", "waits on D-135 (owner)", "waits on CER-201 merging".
//! `loom brief`, `work show` and the train print it, so an agent never has to work out what moves an item.

use serde::{Deserialize, Serialize};

use super::proof::{CellKey, Facts, Mark, Matrix};
use super::standing::Standing;
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, PrQuery, Reader};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owes {
    /// Only the owner can move it.
    Owner,
    /// An agent (the claiming session when one is live).
    Agent,
    /// Another item, a deploy or a check: nobody acts, it waits.
    Waits,
    /// Nothing is left.
    Nobody,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NextStep {
    /// "QA verify", "waits on D-135", "nothing: shipped".
    pub what: String,
    pub owes: Owes,
    /// The session that claims the item, for an agent's step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub who: Option<String>,
    /// The exact command, when one moves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

impl NextStep {
    fn new(what: impl Into<String>, owes: Owes) -> NextStep {
        NextStep { what: what.into(), owes, who: None, command: None }
    }

    fn run(mut self, command: impl Into<String>) -> NextStep {
        self.command = Some(command.into());
        self
    }

    /// One line: "next: QA verify (Kaze): `loom evidence add …`".
    pub fn line(&self) -> String {
        let who = match (self.owes, &self.who) {
            (Owes::Owner, _) => " (owner)".to_string(),
            (Owes::Agent, Some(w)) => format!(" ({w})"),
            _ => String::new(),
        };
        let cmd = self.command.as_deref().map(|c| format!(": `{c}`")).unwrap_or_default();
        let lead = if self.what.starts_with("waits on") || self.what.starts_with("nothing") { "" } else { "next: " };
        format!("{lead}{}{who}{cmd}", self.what)
    }
}

/// What a blocker in this stage is still doing, as "waits on CER-n <doing>" says it.
fn doing(stage: Stage) -> &'static str {
    match stage {
        Stage::Planned => "starting",
        Stage::Building => "being built",
        Stage::InPr => "merging",
        Stage::Merged | Stage::OnQa => "reaching prod",
        Stage::QaVerified | Stage::InProd | Stage::Cancelled => "",
    }
}

/// The next step for `work`, given its standing and matrix (both read once by the caller).
pub fn derive(
    r: &dyn Reader,
    cfg: &Config,
    now: Ts,
    work: &Work,
    standing: &Standing,
    matrix: &Matrix,
) -> Result<NextStep> {
    let id = &work.id;
    if work.stage == Stage::Cancelled {
        return Ok(NextStep::new("nothing: cancelled", Owes::Nobody));
    }
    let mut open = r.decisions(&DecisionQuery {
        work_id: Some(id.clone()),
        states: vec![DecisionState::Open],
        ..Default::default()
    })?;
    // CER-583: a gate on a PR closed without merging is no next step (the "next" line pointed at one for two days).
    let mut live = Vec::with_capacity(open.len());
    for d in open {
        if !super::gate::on_closed_pr(r, &d)? {
            live.push(d);
        }
    }
    open = live;
    if let Some(d) = open.iter().find(|d| !d.waits_on_review()) {
        // CER-645: the question as the owner sees it, not its "From X, CER-n" lead.
        let what = format!("waits on {}: {}", d.id, clip(&super::ask_card::headline(&d.what, &d.ask).0, 80));
        return Ok(NextStep::new(what, Owes::Owner).run(format!("loom decide wait {}", d.id)));
    }
    let claimer = super::claim::owner(r, now, ClaimKind::Work, id)?.and_then(|o| o.session_name);
    let agent = |s: NextStep| NextStep { who: claimer.clone(), ..s };
    if let Some(d) = open.first() {
        let step = NextStep::new(format!("review the head, then {} reaches the owner", d.id), Owes::Agent)
            .run(format!("loom evidence add --work {id} --kind review --pass"));
        return Ok(agent(step));
    }
    for b in &work.blocked_reasons {
        match b {
            BlockReason::Dep { work_id, stage, .. } => {
                let mut s = NextStep::new(format!("waits on {work_id} {}", doing(*stage)).trim_end(), Owes::Waits);
                s.who = super::claim::owner(r, now, ClaimKind::Work, work_id)?.and_then(|o| o.session_name);
                return Ok(s);
            }
            BlockReason::After { work_id, .. } => {
                let mut s = NextStep::new(format!("waits on {work_id} merging"), Owes::Waits);
                s.who = super::claim::owner(r, now, ClaimKind::Work, work_id)?.and_then(|o| o.session_name);
                return Ok(s);
            }
            BlockReason::Note { text } => {
                return Ok(NextStep::new(format!("blocked: {}", clip(text, 80)), Owes::Owner)
                    .run(format!("loom work unblock {id}")));
            }
            BlockReason::Gate { .. } => {}
        }
    }
    if standing.finished() {
        if work.released_in.is_some() || work.stage == Stage::InProd {
            return Ok(NextStep::new("nothing: shipped", Owes::Nobody));
        }
        // CER-503: red wins. A verified item whose CI is red on its head, or whose matrix holds it back, never reads
        // "nothing to do" above a matrix saying not ready (CER-469: CI red on eaf239f under "nothing: verified").
        if let Some(c) = matrix.cells.iter().find(|c| c.key == CellKey::Ci && c.mark == Mark::No) {
            let prs = r.prs(&PrQuery { work_id: Some(id.clone()), ..Default::default() })?;
            let step = if prs.iter().any(|p| p.state != PrState::Closed && p.ci == CiState::Failure) {
                agent(NextStep::new(format!("CI is red on the head: {}; fix it before the prod tag", clip(&c.text, 80)), Owes::Agent))
            } else {
                NextStep::new(format!("CI is not green yet: {}", clip(&c.text, 80)), Owes::Waits)
            };
            return Ok(step);
        }
        if !matrix.ready
            && let Some(c) = matrix.cells.iter().find(|c| c.mark == Mark::No)
        {
            let what = format!("verified, but before the prod tag: {}: {}", c.label, clip(&c.text, 80));
            return Ok(agent(NextStep::new(what, Owes::Agent)));
        }
        return Ok(NextStep::new("nothing: verified; it ships with the next prod tag", Owes::Nobody));
    }
    let prs = r.prs(&PrQuery { work_id: Some(id.clone()), ..Default::default() })?;
    let open_pr = prs.iter().find(|p| matches!(p.state, PrState::Open | PrState::Draft));
    if let Some(p) = open_pr {
        let label = super::proof::label(cfg, p);
        let step = if p.ci == CiState::Failure {
            NextStep::new(format!("fix the failing checks on {label}"), Owes::Agent)
        } else if p.review == PrReview::ChangesRequested {
            NextStep::new(format!("address the requested changes on {label}"), Owes::Agent)
        } else if p.state == PrState::Draft {
            NextStep::new(format!("finish {label} and mark it ready"), Owes::Agent)
        } else if p.ci == CiState::Pending {
            NextStep::new(format!("waits on the checks of {label}"), Owes::Waits)
        } else if cell(matrix, CellKey::Review) == Some(Mark::No) {
            NextStep::new(format!("independent review of {label} on its head"), Owes::Agent)
                .run(format!("loom evidence add --work {id} --kind review --pass"))
        } else {
            NextStep::new(format!("merge {label}"), Owes::Agent)
        };
        return Ok(agent(step));
    }
    if prs.iter().all(|p| p.state == PrState::Closed) {
        if work.stage == Stage::Planned {
            return Ok(agent(NextStep::new("start it", Owes::Agent).run(format!("loom run start --work {id}"))));
        }
        // CER-645: the step fits the kind of item: a docs item is written up, an ops item is done and recorded.
        let step = if standing.paused {
            NextStep::new("resume it from its handoff", Owes::Agent).run(format!("loom work handoff {id}"))
        } else {
            match work.kind {
                WorkType::Docs => NextStep::new("write it up and attach the document as its evidence", Owes::Agent)
                    .run(format!("loom evidence add --work {id} --kind manual -f <the document>")),
                WorkType::Ops => NextStep::new("do it and record what was done as its evidence", Owes::Agent)
                    .run(format!("loom evidence add --work {id} --kind manual -f <what was done>")),
                _ => NextStep::new(format!("build it and open a PR whose body says Work: {id}"), Owes::Agent),
            }
        };
        return Ok(agent(step));
    }
    if cell(matrix, CellKey::QaDeploy) == Some(Mark::No) {
        let text = matrix.cells.iter().find(|c| c.key == CellKey::QaDeploy).map(|c| c.text.clone());
        return Ok(NextStep::new(format!("waits on the QA deploy ({})", text.unwrap_or_default()), Owes::Waits));
    }
    if cell(matrix, CellKey::QaVerified) == Some(Mark::No) {
        let step = NextStep::new("QA verify", Owes::Agent)
            .run(format!("loom evidence add --work {id} --kind qa_verified -f verification.md"));
        return Ok(agent(step));
    }
    if let Some(c) = matrix.cells.iter().find(|c| c.mark == Mark::No) {
        return Ok(agent(NextStep::new(format!("{}: {}", c.label, clip(&c.text, 80)), Owes::Agent)));
    }
    if work.stage == Stage::InProd {
        return Ok(NextStep::new("nothing: shipped", Owes::Nobody));
    }
    Ok(NextStep::new("ready for a prod tag", Owes::Owner).run("loom train"))
}

/// The next step on its own, reading the matrix's shared facts itself (one item; a list reads `Facts` once).
pub fn for_work(r: &dyn Reader, cfg: &Config, now: Ts, work: &Work, facts: &Facts) -> Result<NextStep> {
    let standing = super::standing::of(r, cfg, now, work)?;
    let matrix = super::proof::matrix(r, cfg, facts, work)?;
    derive(r, cfg, now, work, &standing, &matrix)
}

fn cell(m: &Matrix, key: CellKey) -> Option<Mark> {
    m.cells.iter().find(|c| c.key == key).map(|c| c.mark)
}

fn clip(s: &str, n: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n {
        return s;
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_names_the_step_its_owner_and_the_command() {
        let s = NextStep { who: Some("Kaze".into()), ..NextStep::new("QA verify", Owes::Agent) }
            .run("loom evidence add --work CER-1 --kind qa_verified -f verification.md");
        assert_eq!(
            s.line(),
            "next: QA verify (Kaze): `loom evidence add --work CER-1 --kind qa_verified -f verification.md`"
        );
        assert_eq!(NextStep::new("waits on D-4: Approve", Owes::Owner).line(), "waits on D-4: Approve (owner)");
        assert_eq!(NextStep::new("waits on CER-2 merging", Owes::Waits).line(), "waits on CER-2 merging");
    }
}
