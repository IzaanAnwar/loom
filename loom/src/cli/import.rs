//! WI-5: one-time migration and the read-only GitHub issues sync.

pub(crate) mod gh_issues;
mod linear;
mod owner_needs;

use std::path::PathBuf;

use clap::Subcommand;
use serde::{Deserialize, Serialize};

use crate::cli::app::{App, Out};
use crate::clock::Ts;
use crate::domain::model::{Actor, Source};
use crate::domain::ops::Ctx;
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum ImportCmd {
    /// Open Linear issues from the export JSONL (docs/linear-export.md). Idempotent on ext_ref.
    Linear {
        #[arg(long)]
        file: PathBuf,
    },
    /// Issues of repos not in Linear, read with `gh issue list`. Safe to rerun as a periodic sync.
    GhIssues {
        /// OWNER/REPO, repeatable.
        #[arg(long = "repo", required = true)]
        repos: Vec<String>,
    },
    /// The old owner-needs queues: each --file, plus <dir>/*/.claude/owner-needs.json for each --scan.
    OwnerNeeds {
        #[arg(long = "file")]
        files: Vec<PathBuf>,
        #[arg(long = "scan")]
        scan: Vec<PathBuf>,
    },
}

/// `import ... --json` (fixtures/import/report.json).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImportReport {
    pub source: String,
    /// New work ids (CER-n) or decision ids (D-n).
    pub created: Vec<String>,
    /// Already imported (matched on ext_ref, or on what and since for owner-needs); left as they are.
    pub unchanged: Vec<String>,
    /// gh-issues only: imported items closed on GitHub since the last run.
    pub changed: Vec<String>,
    /// Source records not imported, with the reason.
    pub skipped: Vec<String>,
    pub comments: u32,
    pub warnings: Vec<String>,
}

impl ImportReport {
    fn new(source: &str) -> ImportReport {
        ImportReport { source: source.to_string(), ..Default::default() }
    }

    fn text(&self) -> String {
        let mut t = format!(
            "{}: {} created, {} unchanged, {} changed, {} skipped, {} comments",
            self.source,
            self.created.len(),
            self.unchanged.len(),
            self.changed.len(),
            self.skipped.len(),
            self.comments
        );
        for s in &self.skipped {
            t.push_str(&format!("\n  skipped {s}"));
        }
        for w in &self.warnings {
            t.push_str(&format!("\n  warning: {w}"));
        }
        t
    }
}

pub fn run(app: &mut App, cmd: ImportCmd) -> Result<Out> {
    let report = match cmd {
        ImportCmd::Linear { file } => {
            let export = linear::parse(&std::fs::read_to_string(&file)?)?;
            app.write(Source::Import, |tx, ctx| linear::apply(tx, &owner_only(ctx, "import linear")?, &export))?
        }
        ImportCmd::GhIssues { repos } => {
            let mut snaps = Vec::new();
            for repo in &repos {
                gh_issues::check_repo(repo)?;
                let open = gh_issues::fetch_open(repo)?;
                let numbers = app.read(|r, _| gh_issues::to_look_up(r, repo, &open))?;
                let others = numbers.iter().map(|&n| gh_issues::fetch_one(repo, n)).collect::<Result<Vec<_>>>()?;
                snaps.push(gh_issues::Snapshot { repo: repo.clone(), open, others });
            }
            app.write(Source::Sync, |tx, ctx| gh_issues::apply(tx, ctx, &snaps))?
        }
        ImportCmd::OwnerNeeds { files, scan } => {
            let queues = owner_needs::load(&files, &scan)?;
            app.write(Source::Import, |tx, ctx| {
                owner_needs::apply(tx, &owner_only(ctx, "import owner-needs")?, &queues)
            })?
        }
    };
    let text = report.text();
    Out::new(&report, text)
}

/// The caller's context re-stamped: imported history keeps its own author and time.
fn at<'a>(base: &Ctx<'a>, actor: &Actor, now: Ts) -> Ctx<'a> {
    at_as(base, actor, now, Source::Import)
}

/// The importer's own records keep its grant; history written as its original author doesn't.
fn at_as<'a>(base: &Ctx<'a>, actor: &Actor, now: Ts, source: Source) -> Ctx<'a> {
    let importer = actor.id == base.actor.id;
    Ctx {
        cfg: base.cfg,
        now,
        actor: actor.clone(),
        session_id: None,
        run_id: None,
        source,
        grant: base.grant.clone().filter(|_| importer),
        on_behalf_of: base.on_behalf_of.clone().filter(|_| importer),
    }
}

/// The migration writes owner history (states, answers, gates), so only the owner runs it, from a terminal,
/// or an agent under full access.
fn owner_only<'a>(ctx: &Ctx<'a>, what: &str) -> Result<Ctx<'a>> {
    ctx.as_owner(&format!(
        "`loom {what}` writes the owner's history, so the owner runs it from a terminal outside Claude Code \
         (this caller is {})",
        ctx.actor.id
    ))
}

/// Whoever runs the migration: the owner, or an agent under full access (`owner_only` has checked).
fn importer(ctx: &Ctx) -> Actor {
    ctx.actor.clone()
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn slugs() {
        assert_eq!(slug("Ada Lovelace"), "ada-lovelace");
        assert_eq!(slug("  GitHub "), "github");
        assert_eq!(slug("Cy_Gh!"), "cy-gh");
    }
}
