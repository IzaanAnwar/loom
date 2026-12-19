use clap::{ArgGroup, Subcommand};

use super::text;
use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::{self, gate};
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum GateCmd {
    /// Exit 5 while a gate for the transition is open; before a merge (`--pr`), until the PR is ready and the
    /// caller may merge it.
    #[command(group(ArgGroup::new("subject").required(true).args(["work", "pr"])))]
    Check {
        #[arg(long)]
        work: Option<String>,
        #[arg(long)]
        pr: Option<String>,
        #[arg(long)]
        before: GateFor,
        /// Before a merge: the head it merges; the verdict is for exactly this head.
        #[arg(long, requires = "pr")]
        head: Option<String>,
        /// Before a merge: the base it merges into.
        #[arg(long, requires = "pr")]
        base: Option<String>,
        /// Before a merge: the owner merges a PR on which no checks ran (refused for an agent).
        #[arg(long, requires = "pr")]
        no_ci: bool,
        /// Before a merge: the owner merges before CI finishes, over the checks still running or failed now (refused
        /// for an agent).
        #[arg(long, requires = "pr")]
        early: bool,
    },
}

pub fn run(app: &mut App, cmd: GateCmd) -> Result<Out> {
    let (work, pr, before, pin) = match cmd {
        GateCmd::Check { work, pr, before, head, base, no_ci, early } => {
            (work, pr, before, ops::merge::Pin { head, base, no_ci, early })
        }
    };
    let g = app.read(|r, ctx| match (before, pr.as_deref()) {
        (GateFor::Merge, Some(url)) => gate::check_merge(r, ctx, url, &pin),
        _ => gate::check(r, ctx, work.as_deref(), pr.as_deref(), before),
    })?;
    // A merge about to go ahead on local proof: kept, so the merge is recorded on the proof that authorized it.
    if let (true, Some(ready)) = (g.ok, &g.ready)
        && let Some(proof) = &ready.local_proof
    {
        app.write(Source::Cli, |tx, ctx| {
            let p = tx.pr(&ready.pr)?.ok_or_else(|| crate::error::Error::not_found("PR", &ready.pr))?;
            ops::local_proof::authorize(tx, ctx, &p, proof)
        })?;
    }
    let text = match (g.ok, &g.ready) {
        (true, Some(r)) => format!("{} is ready to merge.", r.label),
        (true, None) => format!("No open {before} gate."),
        (false, _) => closed_by(&g),
    };
    let exit = if g.ok { 0 } else { 5 };
    Ok(Out::new(&g, text)?.exit(exit))
}

/// Why the transition is refused, with what clears each part.
pub fn closed_by(g: &GateCheck) -> String {
    let mut t = Vec::new();
    if let Some(why) = &g.refused {
        t.push(format!("Not yours to merge: {why}"));
    }
    if let Some(o) = &g.claimed_by {
        t.push(format!("Claimed by session {}", o.claim.session_id));
    }
    if let Some(r) = g.ready.as_ref().filter(|r| !r.ready) {
        t.push(format!("{} is not ready to merge yet:", r.label));
        t.extend(r.missing.iter().map(|m| format!("  {m}")));
    }
    if !g.open.is_empty() {
        t.push(format!("Open {} gates:", g.before));
    }
    for d in &g.open {
        t.push(text::decision_line(d));
        if let Some(a) = d.answer.as_deref().filter(|_| d.state != DecisionState::Open) {
            t.push(format!(
                "  answered \"{a}\", not a yes; if the owner approves: `loom decide supersede {} --answer Approve \
                 --reason \"...\"`",
                d.id
            ));
        }
    }
    t.join("\n")
}
