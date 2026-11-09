use clap::{Args, Subcommand};

use crate::cli::app::{App, Out};
use crate::clock::Ts;
use crate::domain::model::*;
use crate::domain::ops::flake::{self, Seen};
use crate::error::Result;

/// Flaky tests: failed, then passed on a rerun of the same commit. Sync records workflow-level ones on its own.
#[derive(Debug, Subcommand)]
pub enum FlakeCmd {
    /// Record a run of a test that failed and then passed on a rerun of the same commit.
    Add(AddArgs),
    /// Open and quarantined flakes, most hits first.
    List {
        #[arg(long)]
        repo: Option<String>,
        /// Fixed ones too.
        #[arg(long)]
        all: bool,
    },
    /// FL-n is kept out of the blocking run (by a commit, PR or file) while it is fixed, never just re-run.
    Quarantine {
        id: String,
        #[arg(long = "ref")]
        reference: String,
    },
    /// FL-n is fixed by a commit, PR or file.
    Fixed {
        id: String,
        #[arg(long)]
        fix: String,
    },
}

#[derive(Debug, Args)]
pub struct AddArgs {
    #[arg(long)]
    pub repo: String,
    /// The test's name (package and test), or the CI job when that is all that is known.
    #[arg(long)]
    pub test: String,
    /// The run that failed and then passed: its URL or id.
    #[arg(long)]
    pub run: String,
    #[arg(long)]
    pub sha: Option<String>,
    /// When it failed (RFC 3339); default now.
    #[arg(long)]
    pub at: Option<Ts>,
    #[arg(long)]
    pub work: Option<String>,
}

fn line(f: &Flake) -> String {
    let last = f.hits.last().map(|h| h.at.to_string().get(..10).unwrap_or("").to_string()).unwrap_or_default();
    let fix = match (&f.fix_ref, &f.quarantine_ref) {
        (Some(x), _) => format!(" · fixed by {x}"),
        (None, Some(q)) => format!(" · quarantined by {q}"),
        _ => String::new(),
    };
    format!("{:<6} {:<6} {:>2}× {:<26} {}  last {last}{fix}", f.id, f.status.as_str(), f.hits.len(), f.repo, f.test)
}

pub fn run(app: &mut App, cmd: FlakeCmd) -> Result<Out> {
    match cmd {
        FlakeCmd::Add(a) => {
            let s = Seen { repo: a.repo, test: a.test, run: a.run, sha: a.sha, at: a.at, work: a.work };
            let (f, new) = app.write(Source::Cli, |tx, ctx| flake::seen(tx, ctx, &s))?;
            let verb = if new { "Recorded" } else { "Already had that run:" };
            Out::new(&f, format!("{verb} {}", line(&f)))
        }
        FlakeCmd::List { repo, all } => {
            let fs = app.read(|r, _| flake::list(r, repo.as_deref(), all))?;
            let text = if fs.is_empty() {
                "No flaky tests.".into()
            } else {
                fs.iter().map(line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&fs, text)
        }
        FlakeCmd::Quarantine { id, reference } => {
            let f = app.write(Source::Cli, |tx, ctx| flake::quarantine(tx, ctx, &id, &reference))?;
            Out::new(&f, format!("Quarantined {}", line(&f)))
        }
        FlakeCmd::Fixed { id, fix } => {
            let f = app.write(Source::Cli, |tx, ctx| flake::fixed(tx, ctx, &id, &fix))?;
            Out::new(&f, format!("Fixed {}", line(&f)))
        }
    }
}
