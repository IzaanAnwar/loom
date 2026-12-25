//! The GitHub evidence plane.

use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::clock::parse_duration;
use crate::domain::model::Source;
use crate::error::Error;
use crate::error::Result;
use crate::gh::{self, SyncReport, pipeline, writeback};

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
    /// The team's high-level work to Jira (`[jira]`) through `acli`, and the project's other issues back
    /// as read-only external work. Writes only from the owner's sync and `loom serve`; --dry-run prints the plan.
    Jira {
        /// Read Jira and print what a sync would write; write nothing to Jira or loom.
        #[arg(long)]
        dry_run: bool,
        /// With --dry-run: plan against this project instead of `[jira] project` (and the site acli is signed in
        /// to when `[jira] site` is empty), to preview before configuring it.
        #[arg(long, requires = "dry_run")]
        project: Option<String>,
        /// With --dry-run: the issue type of new cards instead of `[jira] type`.
        #[arg(long = "type", requires = "dry_run")]
        issue_type: Option<String>,
        /// With --dry-run: plan as if `work jira link ITEM KEY` were done (`ITEM-12=ABC-3`, repeatable).
        #[arg(long, requires = "dry_run")]
        link: Vec<String>,
        /// With --dry-run: plan as if `[jira] skip_repos` also named this repo (repeatable).
        #[arg(long, requires = "dry_run")]
        skip_repo: Vec<String>,
    },
}

pub fn run(app: &mut App, cmd: SyncCmd) -> Result<Out> {
    let (if_stale, pr) = match cmd {
        SyncCmd::Gh { if_stale, pr } => (if_stale, pr),
        SyncCmd::Jira { dry_run, project, issue_type, link, skip_repo } => {
            return jira(app, dry_run, Preview { project, issue_type, link, skip_repo });
        }
    };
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
                open_own: 0,
                open_team: 0,
                awaiting_owner: 0,
                awaiting_team: 0,
                stale: 0,
                pr: None,
                merged_on_local_proof: None,
                errors: Vec::new(),
                read: None,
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
            let all = {
                // Held only through the writes: a base read by name must not outlive them.
                let _memo = gh::cmd::git_memo();
                if let Ok(got) = &fetched.prs {
                    // Only a speed-up: if this read fails, each write reads the clones itself.
                    let _ = app.read(|r, ctx| gh::sync::warm(r, ctx.cfg, &got.resp, ctx.now));
                }
                let mut write = |step: pipeline::Step| app.write(Source::Sync, |tx, ctx| step(tx, ctx));
                pipeline::apply_steps(&mut write, &plan, fetched)?
            };
            // What the writes asked of GitHub's commits and couldn't fetch under the lock, kept for the next read.
            gh::heads::answer_pending(&app.cfg);
            if gh::heads::unsaved() {
                app.write(Source::Sync, |tx, _| gh::heads::save(tx))?;
            }
            if app.read(|_, ctx| Ok(ctx.is_human()))? {
                write_back(app)?;
            }
            match all.prs {
                Some(r) => match r.read.as_ref().and_then(|read| read.stopped.clone()) {
                    Some(why) => return Err(Error::internal(format!("GitHub sync stopped part way: {why}"))),
                    None => r,
                },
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
    if let Some(read) = &report.read {
        text.push_str(&format!(
            "\nread: {} PRs listed, {} read in full, {} GitHub calls costing {} points",
            read.listed, read.detailed, read.calls, read.cost
        ));
        if let Some(left) = read.remaining {
            text.push_str(&format!(" ({left} left)"));
        }
        for n in &read.notes {
            text.push_str(&format!("\nGitHub: {n}"));
        }
    }
    for e in &report.errors {
        text.push_str(&format!("\nGitHub: {e}"));
    }
    Out::new(&report, text)
}

/// Syncs the one PR at `url` (a full PR URL).
pub fn sync_pr(app: &mut App, url: &str) -> Result<SyncReport> {
    let (timeout, have) = app.read(|r, ctx| Ok((gh::cmd::timeout(r, ctx.cfg), gh::required::Required::load(r)?)))?;
    let fetched = gh::sync::fetch_pr(&app.cfg, url, &have, timeout, app.clock.now())?;
    let _memo = gh::cmd::git_memo();
    // Only a speed-up: if this read fails, the write reads the clones itself.
    let _ = app.read(|r, ctx| gh::sync::warm(r, ctx.cfg, fetched.response(), ctx.now));
    app.write(Source::Sync, |tx, ctx| gh::sync::apply_pr(tx, ctx, &fetched))
}

/// The owner's sync closes the loop to linked GitHub issues and names Jira cards in open PRs; an agent's
/// sync leaves that to `loom serve`.
fn write_back(app: &mut App) -> Result<()> {
    let (writes, t) = app.read(|r, ctx| Ok((writeback::plan(r)?, gh::cmd::timeout(r, ctx.cfg))))?;
    for w in writes {
        let result = writeback::perform(&w, t);
        app.write(Source::Sync, |tx, ctx| writeback::record(tx, ctx, &w, &result))?;
    }
    for n in app.read(|r, _| gh::jira_note::plan(r))? {
        let result = gh::jira_note::perform(&n, t);
        app.write(Source::Sync, |tx, ctx| gh::jira_note::record(tx, ctx, &n, &result))?;
    }
    Ok(())
}

/// What a dry run plans as if it were configured or linked.
struct Preview {
    project: Option<String>,
    issue_type: Option<String>,
    link: Vec<String>,
    skip_repo: Vec<String>,
}

/// The site `acli` is signed in to, for a dry run with a project and no site: asked with the Jira sync's deadline,
/// so a slow answer is not cut off at `gh`'s minute and a timeout the user chose is kept.
fn preview_site(
    app: &mut App,
    lookup: impl FnOnce(std::time::Duration) -> std::result::Result<String, String>,
) -> Result<String> {
    let t = app.read(|r, ctx| crate::jira::sync::deadline(r, ctx.cfg))?;
    lookup(t).map_err(Error::internal)
}

fn jira(app: &mut App, dry_run: bool, preview: Preview) -> Result<Out> {
    use crate::jira::sync;
    let mut cfg = app.cfg.clone();
    cfg.jira.skip_repos.extend(preview.skip_repo.iter().cloned());
    if let Some(t) = preview.issue_type.clone() {
        cfg.jira.issue_type = t;
    }
    if let Some(p) = preview.project.clone() {
        cfg.jira.project = p.trim().to_ascii_uppercase();
        if cfg.jira.site.is_empty() {
            cfg.jira.site = preview_site(app, crate::jira::acli::signed_in_site)?;
        }
    }
    if !cfg.jira.enabled() {
        return Err(Error::usage(crate::jira::NOT_SET_UP));
    }
    let now = app.clock.now();
    let holder = sync::holder();
    if !dry_run && !app.write(Source::Sync, |tx, _| sync::begin(tx, now, &holder))? {
        return Err(Error::refused(
            "another Jira sync is running (loom serve's, or another `loom sync jira`): nothing was done; it records \
             what it wrote, so there is nothing to retry",
        ));
    }
    let out = jira_locked(app, &cfg, dry_run, &preview, now);
    if !dry_run {
        app.write(Source::Sync, |tx, _| sync::end(tx, &holder))?;
    }
    out
}

fn jira_locked(
    app: &mut App,
    cfg: &crate::config::Config,
    dry_run: bool,
    preview: &Preview,
    now: crate::clock::Ts,
) -> Result<Out> {
    use crate::jira::sync;
    let plan = match app.read(|r, ctx| sync::plan(r, &crate::domain::ops::Ctx { cfg, now, ..ctx.clone() })) {
        Ok(mut p) => {
            for spec in &preview.link {
                let (w, key) =
                    spec.split_once('=').ok_or_else(|| Error::usage(format!("--link takes ITEM=KEY, not {spec}")))?;
                let w = app.read(|r, _| Ok(r.resolve_work_id(w.trim())?.unwrap_or_else(|| w.trim().to_string())))?;
                p.preview_link(&w, &key.trim().to_ascii_uppercase())?;
            }
            p
        }
        Err(e) if dry_run => return Err(e),
        Err(e) => {
            app.write(Source::Sync, |tx, ctx| crate::jira::sync::record_failure(tx, ctx, &e.message))?;
            return Err(e);
        }
    };
    let fetched = sync::fetch(&plan, now);
    let board = cfg.jira.board(cfg);
    let report = if dry_run {
        sync::dry_run(&plan, &fetched, &board)
    } else {
        // Live writes to Jira are the owner's, proven at the terminal (D-648); serve's own loop writes as loom.
        let writes = app.read(|_, ctx| Ok(ctx.is_human() && ctx.prove_owner().is_ok()))?;
        let done = match (&fetched.ours, writes) {
            (Ok(ours), true) => sync::perform(&sync::decide(&plan, ours).0, plan.deadline),
            (Ok(ours), false) => {
                let adopt = sync::decide(&plan, ours).0.into_iter().filter(|a| !a.writes()).collect::<Vec<_>>();
                sync::perform(&adopt, plan.deadline)
            }
            (Err(_), _) => Vec::new(),
        };
        app.write(Source::Sync, |tx, ctx| sync::apply(tx, ctx, &plan, &fetched, &done, writes))?
    };
    let mut text = format!(
        "Jira {} (board {}){}: {} write(s){}, {} card(s) unchanged, {} external issue(s), {} mention(s)",
        report.project,
        report.board,
        if report.dry_run { ", dry run: nothing written" } else { "" },
        report.actions.len(),
        if report.dry_run || report.writes { "" } else { " (an agent's sync writes nothing; loom serve does)" },
        report.unchanged.len(),
        report.external,
        report.mentions
    );
    for a in &report.actions {
        text.push_str(&format!("\n  {a}"));
    }
    if !report.unchanged.is_empty() {
        text.push_str(&format!("\n  unchanged: {}", report.unchanged.join(", ")));
    }
    for w in &report.warnings {
        text.push_str(&format!("\n  warning: {w}"));
    }
    if let Some(e) = &report.error {
        if !report.dry_run {
            return Err(Error::internal(format!("Jira sync failed (recorded): {e}")));
        }
        return Err(Error::internal(format!("Jira dry run: {e}")));
    }
    Out::new(&report, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dry run's site lookup gets the Jira deadline, not `gh`'s minute; a user timeout is kept.
    #[test]
    fn a_dry_run_site_lookup_gets_the_jira_deadline() {
        let dir = std::env::temp_dir().join(format!("loom-jira-preview-site-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let now: crate::clock::Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        let mut app = App {
            db: crate::store::Db::open(&dir.join("loom.db")).unwrap(),
            cfg: crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new(now)),
            caller: crate::cli::app::Caller { check_ancestors: false, ..Default::default() },
            json: false,
        };
        let mut asked = Vec::new();
        let site = preview_site(&mut app, |t| {
            asked.push(t);
            Ok("acme.atlassian.net".into())
        });
        assert_eq!(site.unwrap(), "acme.atlassian.net");
        app.cfg.settings.insert(crate::gh::cmd::TIMEOUT_KEY.into(), "30s".into());
        let err = preview_site(&mut app, |t| {
            asked.push(t);
            Err("timed out".into())
        });
        assert!(err.is_err());
        assert_eq!(asked, [crate::jira::acli::MIN_DEADLINE, std::time::Duration::from_secs(30)]);
        drop(app);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
