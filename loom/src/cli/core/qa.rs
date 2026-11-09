//! CER-232: a PR borrows the shared QA slot for its pre-merge E2E, and gives it back.

use std::time::{Duration, Instant};

use clap::Subcommand;

use super::lock::{holder_alive, hostname};
use crate::cli::app::{App, Out};
use crate::clock::parse_duration;
use crate::domain::model::Source;
use crate::domain::ops::lock::{self, Acquire};
use crate::domain::ops::proof;
use crate::error::{Error, ErrorCode, Result};

#[derive(Debug, Subcommand)]
pub enum QaCmd {
    /// Take the QA slot for one PR (deploy its image, run its area's E2E), held until `--for` runs out or `qa return`.
    Borrow {
        /// The PR: URL, owner/name#N or <repo key>#N.
        pr: String,
        #[arg(long = "for", default_value = "45m")]
        ttl: String,
        /// Wait this long for the slot (default: exit 3 at once while someone holds it).
        #[arg(long)]
        wait: Option<String>,
    },
    /// Give the borrowed slot back (only for this PR when given).
    Return { pr: Option<String> },
    /// Who holds QA now, and for which PR.
    Status,
    /// Run the repo's dispatchable E2E workflow (`[qa.e2e]`) on the PR's branch, while you hold the slot for it.
    E2e { pr: String },
}

pub fn run(app: &mut App, cmd: QaCmd) -> Result<Out> {
    match cmd {
        QaCmd::Borrow { pr, ttl, wait } => borrow(app, &pr, &ttl, wait.as_deref()),
        QaCmd::Return { pr } => {
            let url = pr.as_deref().map(|p| pr_url(app, p)).transpose()?;
            let l = app.write(Source::Cli, |tx, ctx| lock::give_back(tx, ctx, url.as_deref()))?;
            let what = l.command.as_deref().unwrap_or("qa").trim_start_matches("qa borrow ").to_string();
            Out::new(&l, format!("QA returned: {what} no longer holds it."))
        }
        QaCmd::Status => {
            let slot = app.read(|r, ctx| lock::qa_slot(r, ctx.cfg, ctx.now))?;
            let text = match &slot {
                None => "QA is free: `loom qa borrow <pr>` takes it for a pre-merge E2E.".to_string(),
                Some(s) => holder_text(s),
            };
            Out::new(&slot, text)
        }
        QaCmd::E2e { pr } => e2e(app, &pr),
    }
}

fn pr_url(app: &App, spec: &str) -> Result<String> {
    proof::pr_url(&app.cfg, spec)
        .ok_or_else(|| Error::usage(format!("not a PR: {spec:?} (a URL, owner/name#N or <repo key>#N)")))
}

fn holder_text(s: &lock::QaSlot) -> String {
    let who = s.session_name.clone().or_else(|| s.session_id.clone()).unwrap_or_else(|| "the owner".to_string());
    match &s.pr_label {
        Some(pr) => format!("QA is lent to {pr} by {who} until {}.", s.lock.lease_until),
        None => format!(
            "QA is held by {who} for `{}` until {} (a lock run).",
            s.lock.command.as_deref().unwrap_or("?"),
            s.lock.lease_until
        ),
    }
}

fn borrow(app: &mut App, spec: &str, ttl: &str, wait: Option<&str>) -> Result<Out> {
    let url = pr_url(app, spec)?;
    let ttl = parse_duration(ttl)?;
    let wait = wait.map(parse_duration).transpose()?.unwrap_or(Duration::ZERO);
    let pid = std::process::id() as i64;
    let host = hostname();
    let started = Instant::now();
    loop {
        match app.write(Source::Cli, |tx, ctx| lock::borrow(tx, ctx, &url, ttl, pid, &host, &holder_alive))? {
            Acquire::Got(l) => {
                let label = l.command.as_deref().unwrap_or("").trim_start_matches("qa borrow ").to_string();
                let text = format!(
                    "QA is yours for {label} until {}. Deploy its image, run the E2E for its area (`loom qa e2e {label}` \
                     where the repo has a dispatchable workflow), record `loom evidence add --kind pre_merge_e2e -f \
                     <filled templates/pre-merge-e2e.md>`, then `loom qa return`.",
                    l.lease_until
                );
                return Out::new(&l, text);
            }
            Acquire::Held(_) if started.elapsed() < wait => std::thread::sleep(Duration::from_secs(5)),
            Acquire::Held(_) => {
                let slot = app.read(|r, ctx| lock::qa_slot(r, ctx.cfg, ctx.now))?;
                let why = slot.as_ref().map(holder_text).unwrap_or_else(|| "QA is held.".to_string());
                return Err(Error::refused(format!("{why} Try again then, or wait in line with --wait 30m."))
                    .with_details(serde_json::to_value(&slot)?));
            }
        }
    }
}

fn safe_word(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.contains("..")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

fn e2e(app: &mut App, spec: &str) -> Result<Out> {
    let url = pr_url(app, spec)?;
    let (pr, slot, t) =
        app.read(|r, ctx| Ok((r.pr(&url)?, lock::qa_slot(r, ctx.cfg, ctx.now)?, crate::gh::cmd::timeout(r, ctx.cfg))))?;
    let pr = pr.ok_or_else(|| {
        Error::new(ErrorCode::NotFound, format!("{url} is not synced; run `loom sync gh --pr {url}`"))
    })?;
    if slot.as_ref().and_then(|s| s.lock.pr.as_deref()) != Some(url.as_str()) {
        return Err(Error::refused(format!(
            "QA is not lent to {}: `loom qa borrow {}` first, so no one deploys over the run",
            proof::label(&app.cfg, &pr),
            proof::label(&app.cfg, &pr)
        )));
    }
    let (owner, name, _) = crate::gh::parse_pr_url(&url)?;
    let key = app.cfg.gh.resolve(&name).map(|(k, _)| k);
    let flow = key.as_deref().and_then(|k| app.cfg.qa.e2e.get(k)).ok_or_else(|| {
        Error::usage(format!(
            "{name} has no dispatchable E2E workflow in loom.toml [qa.e2e]; run its E2E by hand while you hold QA"
        ))
    })?;
    let branch = pr.branch.clone().filter(|b| safe_word(b)).ok_or_else(|| {
        Error::usage(format!("{} has no branch loom can pass to a workflow", proof::label(&app.cfg, &pr)))
    })?;
    let mut args = vec![
        "workflow".to_string(),
        "run".to_string(),
        flow.workflow.clone(),
        "--repo".to_string(),
        format!("{owner}/{name}"),
        "--ref".to_string(),
        branch.clone(),
    ];
    for (k, v) in &flow.inputs {
        args.extend(["-f".to_string(), format!("{k}={v}")]);
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = crate::gh::cmd::run(&argv, None, t)
        .map_err(|f| Error::internal(f.text(&format!("gh workflow run {}", flow.workflow))))?;
    if !out.success {
        return Err(Error::internal(format!("gh workflow run {}: {}", flow.workflow, out.stderr)));
    }
    let label = proof::label(&app.cfg, &pr);
    let json = serde_json::json!({"pr": url, "workflow": flow.workflow, "ref": branch, "inputs": flow.inputs});
    Out::new(
        &json,
        format!(
            "Dispatched {} on {branch} for {label}. `gh run list --workflow {} --repo {owner}/{name}` shows it; record \
             the result as pre_merge_e2e evidence, then `loom qa return`.",
            flow.workflow, flow.workflow
        ),
    )
}
