//! WI-4: the GitHub evidence plane.

use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::clock::parse_duration;
use crate::domain::model::Source;
use crate::error::Error;
use crate::error::Result;
use crate::gh::{self, SyncReport, client, pipeline, writeback};

#[derive(Debug, Subcommand)]
pub enum SyncCmd {
    /// One gh GraphQL call for every repo in loom.toml; skipped when the last sync is newer than --if-stale.
    Gh {
        #[arg(long)]
        if_stale: Option<String>,
        /// Sync this one PR: its URL, owner/name#N, or a [gh.repos] key or repo name with #N (app#522).
        /// merge-when-green.sh runs it before the gate check and after the merge.
        #[arg(long)]
        pr: Option<String>,
    },
}

pub fn run(app: &mut App, cmd: SyncCmd) -> Result<Out> {
    let SyncCmd::Gh { if_stale, pr } = cmd;
    let now = app.clock.now();
    if let Some(limit) = if_stale.as_deref().map(parse_duration).transpose()? {
        let last = app.read(|r, _| gh::sync::last_synced(r))?;
        if pr.is_none() && last.is_some_and(|t| now.secs_since(t) < limit.as_secs() as i64) {
            let report = SyncReport {
                at: now,
                skipped: true,
                repos: Vec::new(),
                prs_seen: 0,
                events: 0,
                gates_opened: Vec::new(),
                open_own: 0,
                open_team: 0,
                awaiting_owner: 0,
                awaiting_team: 0,
                stale: 0,
                pr: None,
                errors: Vec::new(),
            };
            return Out::new(&report, "skipped: synced recently");
        }
    }
    let pr = pr.map(|spec| app.cfg.gh.pr_url(&spec)).transpose()?;
    let report = match &pr {
        Some(url) => sync_pr(app, url)?,
        None => {
            let now = app.clock.now();
            let plan = match app.read(|r, ctx| pipeline::plan(r, ctx.cfg, now)) {
                Ok(p) => p,
                Err(e) => {
                    app.write(Source::Sync, |tx, ctx| pipeline::record_failure(tx, ctx, &e.message))?;
                    return Err(e);
                }
            };
            let fetched = pipeline::fetch(&plan, app.clock.now());
            let all = app.write(Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &plan, fetched))?;
            if app.read(|_, ctx| Ok(ctx.is_human()))? {
                write_back(app)?;
            }
            match all.prs {
                Some(r) => r,
                None => return Err(Error::internal(all.health.error.unwrap_or_else(|| "GitHub sync failed".into()))),
            }
        }
    };
    let mut text = format!(
        "{} PRs in {} repos, {} new events; open: {} own, {} team (read-only); awaiting owner {}, team {}; stale {}",
        report.prs_seen,
        report.repos.len(),
        report.events,
        report.open_own,
        report.open_team,
        report.awaiting_owner,
        report.awaiting_team,
        report.stale
    );
    if !report.gates_opened.is_empty() {
        text.push_str(&format!("\ngates opened: {}", report.gates_opened.join(", ")));
    }
    for e in &report.errors {
        text.push_str(&format!("\nGitHub: {e}"));
    }
    Out::new(&report, text)
}

/// Syncs the one PR at `url` (a full PR URL).
pub fn sync_pr(app: &mut App, url: &str) -> Result<SyncReport> {
    let (owner, name, number) = gh::parse_pr_url(url)?;
    let query = client::pr_query(&owner, &name, number);
    let fetched_at = app.clock.now();
    let t = app.read(|r, ctx| Ok(gh::cmd::timeout(r, ctx.cfg)))?;
    let resp = client::run(&query, t)?;
    app.write(Source::Sync, |tx, ctx| gh::sync::apply(tx, ctx, &resp, fetched_at, Some(url)))
}

/// The owner's sync closes the loop to linked GitHub issues; an agent's sync leaves that to `loom serve`.
fn write_back(app: &mut App) -> Result<()> {
    let (writes, t) = app.read(|r, ctx| Ok((writeback::plan(r)?, gh::cmd::timeout(r, ctx.cfg))))?;
    for w in writes {
        let result = writeback::perform(&w, t);
        app.write(Source::Sync, |tx, ctx| writeback::record(tx, ctx, &w, &result))?;
    }
    Ok(())
}
