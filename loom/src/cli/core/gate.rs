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
        /// Before a merge: before CI finishes, over the checks the caller's `gate early` at this head names.
        #[arg(long, requires = "pr")]
        early: bool,
    },
    /// Allow a merge of the PR at exactly HEAD before CI finishes, over each check not green on it as loom synced it.
    /// The owner's own is recorded as he runs it; an agent's only once the owner confirms loom's words, naming the
    /// session, the PR, the head and each check, with his system check. Exits 0 when allowed, 3 when refused.
    Early {
        #[arg(long)]
        pr: String,
        #[arg(long)]
        head: String,
    },
}

pub fn run(app: &mut App, cmd: GateCmd) -> Result<Out> {
    let (work, pr, before, pin) = match cmd {
        GateCmd::Check { work, pr, before, head, base, no_ci, early } => {
            (work, pr, before, ops::merge::Pin { head, base, no_ci, early })
        }
        GateCmd::Early { pr, head } => return early(app, &pr, &head),
    };
    let g = app.read(|r, ctx| match (before, pr.as_deref()) {
        (GateFor::Merge, Some(url)) => gate::check_merge(r, ctx, url, &pin),
        _ => gate::check(r, ctx, work.as_deref(), pr.as_deref(), before),
    })?;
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

/// `gate early`: the caller's early merge, confirmed by the owner with his system check when an agent asks.
fn early(app: &mut App, pr: &str, head: &str) -> Result<Out> {
    let url = app.cfg.gh.pr_url(pr)?;
    let (asked, agent) = app.read(|r, ctx| Ok((ops::merge::early_merge(r, ctx, &url, head)?, !ctx.is_human())))?;
    let Some(asked) = asked else {
        return Out::new(&serde_json::json!({"allowed": true}), format!("{url} may already merge early at {head}."));
    };
    let proven = match agent {
        true => Some(ops::proven::Proven::by(asked.confirmation.words.clone(), None, &crate::owner::prove_fresh)?),
        false => None,
    };
    let c = &asked.confirmation;
    app.write(Source::Cli, |tx, ctx| ops::merge::allow_early(tx, ctx, &url, head, Some(c), proven.as_ref()))?;
    Out::new(&serde_json::json!({"allowed": true, "words": c.words}), format!("Allowed: {}.", c.words))
}
