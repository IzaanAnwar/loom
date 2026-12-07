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
    /// CER-728: ask the owner once per PR head whether to merge before CI finishes ("Merge now" / "Wait for CI").
    /// Exits 0 on the owner's own "Merge now", 3 when they chose to wait, 5 while it is open. With --merged, records
    /// the early merge as evidence on the item.
    SkipCi {
        #[arg(long)]
        pr: String,
        #[arg(long)]
        head: String,
        /// A check still running (repeatable).
        #[arg(long)]
        pending: Vec<String>,
        /// A check that already failed (repeatable): only named ones may be merged over.
        #[arg(long)]
        failed: Vec<String>,
        #[arg(long)]
        merged: bool,
    },
}

pub fn run(app: &mut App, cmd: GateCmd) -> Result<Out> {
    let (work, pr, before) = match cmd {
        GateCmd::Check { work, pr, before } => (work, pr, before),
        GateCmd::SkipCi { pr, head, pending, failed, merged } => {
            return skip_ci(app, &pr, &head, &pending, &failed, merged);
        }
    };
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

fn skip_ci(app: &mut App, pr: &str, head: &str, pending: &[String], failed: &[String], merged: bool) -> Result<Out> {
    if merged {
        let e = app.write(Source::Cli, |tx, ctx| ops::skip_ci::record_merged(tx, ctx, pr, head))?;
        let text = match &e {
            Some(e) => format!("recorded the early merge of {pr} on {}", e.work_id),
            None => "already recorded".to_string(),
        };
        return Out::new(&e, text);
    }
    let s = app.write(Source::Cli, |tx, ctx| ops::skip_ci::ask(tx, ctx, pr, head, pending, failed))?;
    let (text, exit) = match (s.approved, s.wait) {
        (true, _) => (format!("{}: the owner said {}", s.decision, ops::skip_ci::MERGE_NOW), 0),
        (false, true) => (format!("{}: the owner chose \"{}\"", s.decision, s.answer.clone().unwrap_or_default()), 3),
        _ => (format!("{} waits on the owner: {} or {}", s.decision, ops::skip_ci::MERGE_NOW, ops::skip_ci::WAIT), 5),
    };
    Ok(Out::new(&s, text)?.exit(exit))
}
