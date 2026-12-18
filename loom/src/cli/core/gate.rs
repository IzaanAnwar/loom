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
        /// Before a merge: the owner said "Merge now" before CI finished (refused for an agent); checks still
        /// running don't hold it, failed ones only unless named with --accept-failed.
        #[arg(long, requires = "pr")]
        early: bool,
        /// A failed check the owner's early-merge question named (repeatable).
        #[arg(long, requires = "early")]
        accept_failed: Vec<String>,
    },
    /// Ask the owner once per PR head whether to merge before CI finishes ("Merge now" / "Wait for CI").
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
    let (work, pr, before, pin) = match cmd {
        GateCmd::Check { work, pr, before, head, base, no_ci, early, accept_failed } => {
            (work, pr, before, ops::merge::Pin { head, base, no_ci, early, accepted_failed: accept_failed })
        }
        GateCmd::SkipCi { pr, head, pending, failed, merged } => {
            return skip_ci(app, &pr, &head, &pending, &failed, merged);
        }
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
