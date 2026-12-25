use clap::{ArgGroup, Subcommand};

use super::text;
use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx, file_claim, gate};
use crate::error::Result;
use crate::store::{Reader, Tx};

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
    // The check right before a merge (pinned to the head it merges) asks GitHub about the PR's commits again rather
    // than trusting an answer kept from before.
    let fresh = (before == GateFor::Merge && pin.head.is_some()).then(crate::gh::heads::fresh);
    let mut g = app.read(|r, ctx| match (before, pr.as_deref()) {
        (GateFor::Merge, Some(url)) => gate::check_merge(r, ctx, url, &pin),
        _ => gate::check(r, ctx, work.as_deref(), pr.as_deref(), before),
    })?;
    drop(fresh);
    if crate::gh::heads::unsaved() {
        app.write(Source::Cli, |tx, _| crate::gh::heads::save(tx))?;
    }
    // The claims part: the PR's net change at the pinned head, judged against the other live reservations and open
    // PRs on its files (a conflict won't clear by waiting, so `merge-when-green.sh` stops at once on it).
    if let (GateFor::Merge, Some(url)) = (before, pr.as_deref()) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let b = file_claim::Budget::new(CLAIMS_TIME, file_claim::BUDGET_BYTES * 4);
        let head = pin.head.clone();
        let base = pin.base.clone();
        g.claims = file_claim::late::gate(&mut Cli(app), url, head.as_deref(), base.as_deref(), &cwd, &b)?;
        g.ok &= g.claims.is_none();
    }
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

/// What the claims part of the gate may spend judging a PR.
const CLAIMS_TIME: std::time::Duration = std::time::Duration::from_secs(60);

/// The store as the gate's claims part reads and writes it.
struct Cli<'a>(&'a mut App);

impl file_claim::Ledger for Cli<'_> {
    fn read<T>(&mut self, f: impl FnOnce(&dyn Reader, &Ctx) -> Result<T>) -> Result<T> {
        self.0.read(f)
    }

    fn write<T>(&mut self, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> Result<T> {
        self.0.write(Source::Cli, f)
    }
}

/// Why the transition is refused, with what clears each part.
pub fn closed_by(g: &GateCheck) -> String {
    let mut t = Vec::new();
    if let Some(c) = &g.claims {
        t.push(c.text.clone());
    }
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
