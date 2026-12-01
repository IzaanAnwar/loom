use clap::{ArgGroup, Subcommand};

use super::text;
use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::{self, gate};
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum GateCmd {
    /// Exit 5 while a gate for the transition is open.
    #[command(group(ArgGroup::new("subject").required(true).args(["work", "pr"])))]
    Check {
        #[arg(long)]
        work: Option<String>,
        #[arg(long)]
        pr: Option<String>,
        #[arg(long)]
        before: GateFor,
    },
}

pub fn run(app: &mut App, cmd: GateCmd) -> Result<Out> {
    let GateCmd::Check { work, pr, before } = cmd;
    let g = app.read(|r, ctx| gate::check(r, ctx, work.as_deref(), pr.as_deref(), before))?;
    let text = if g.ok { format!("No open {before} gate.") } else { closed_by(&g) };
    let exit = if g.ok { 0 } else { 5 };
    Ok(Out::new(&g, text)?.exit(exit))
}

/// Why the transition is refused, with what clears each part (CER-308: the failing council check and its command).
pub fn closed_by(g: &GateCheck) -> String {
    let mut t = Vec::new();
    if !g.open.is_empty() {
        t.push(format!("Open {} gates:", g.before));
    }
    for d in &g.open {
        t.push(text::decision_line(d));
        let approved = d.answer.as_deref().is_some_and(|a| ops::decide::gate_approves(d.kind, &d.options, a));
        if d.state == DecisionState::Dropped {
            // D-1023: a merge gate dropped while its PR is open still waits on the owner (no supersede for agents).
            t.push("  dropped while its PR is open, not by the owner's answer: waits on the owner's own Approve on \
                    Needs you"
                .to_string());
        } else if approved && d.state != DecisionState::Open {
            let by = d.answer_from.as_ref().map(ops::decide::describe).or(d.answered_by.clone()).unwrap_or_default();
            t.push(format!("  approved by {by}, not the owner: waits on the owner's own Approve on Needs you"));
        } else if let Some(a) = d.answer.as_deref().filter(|_| d.state != DecisionState::Open && g.before == GateFor::Merge) {
            // An owner-held merge gate waits on their Approve on Needs you; no terminal supersede needed.
            t.push(format!("  answered \"{a}\", not a yes: waits on the owner's Approve on Needs you"));
        } else if let Some(a) = d.answer.as_deref().filter(|_| d.state != DecisionState::Open) {
            t.push(format!(
                "  answered \"{a}\", not a yes; if the owner approves: `loom decide supersede {} --answer Approve \
                 --reason \"...\"`",
                d.id
            ));
        }
        for w in g.waiting.iter().filter(|w| w.decision == d.id) {
            t.extend(w.why.iter().map(|y| format!("  {y}")));
            t.extend(w.failing.iter().filter_map(|c| c.fix.as_ref().map(|f| format!("  to clear {}: {f}", c.name))));
        }
    }
    if let Some(v) = g.council.as_ref().filter(|v| !v.passed) {
        t.push(format!("The council no longer passes {} at its head:", v.label));
        for c in v.checks.iter().filter(|c| c.mark != crate::domain::ops::council::Mark::Pass) {
            let fix = c.fix.as_deref().map(|f| format!("; to clear: {f}")).unwrap_or_default();
            t.push(format!("  {}: {}{fix}", c.name, c.why));
        }
    }
    if let Some(o) = &g.claimed_by {
        t.push(format!("Claimed by session {}", o.claim.session_id));
    }
    t.join("\n")
}
