use clap::{Args, Subcommand};

use crate::cli::app::{App, Out, read_text};
use crate::cli::core::mistake::{ClassFlags, observed_call};
use crate::domain::model::*;
use crate::domain::ops::finding::{self, NewFinding, Rerun};
use crate::error::Result;

/// Review findings: a blocker or should needs a repro (else it is a nit), and a rerun on the reviewed head settles it.
#[derive(Debug, Subcommand)]
pub enum FindingCmd {
    /// Record a finding on a PR. Without --repro-file it is stored as a nit, whatever --severity says.
    Add(AddArgs),
    /// Findings, oldest first: a PR's, or all.
    List {
        #[arg(long)]
        pr: Option<String>,
        /// Only those still open.
        #[arg(long)]
        open: bool,
    },
    /// Settle F-n. Fixed or unproven needs --tool-use: the Bash call that reran the repro on the reviewed head.
    Resolve(ResolveArgs),
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// What is wrong, in one line.
    pub title: String,
    /// The PR: repo#N or its URL.
    #[arg(long)]
    pub pr: String,
    #[arg(long)]
    pub severity: FindingSeverity,
    /// A file with the exact command, the output it printed and the output the intent requires.
    #[arg(long)]
    pub repro_file: Option<std::path::PathBuf>,
    /// The head reviewed; default the PR's synced head.
    #[arg(long)]
    pub head: Option<String>,
    /// A file the finding is in (repeat for each).
    #[arg(long = "file")]
    pub files: Vec<String>,
    /// The reviewer's model when no run of yours knows it.
    #[arg(long)]
    pub reviewer: Option<String>,
    /// The bug class it is an instance of (MC-n or a short name); the fix covers every instance in the diff.
    /// `agents_md`, `claude_md`, `design_md`, `review_md` or `skill` (optionally `:<section>`) name a repo rule the
    /// change broke: the finding is also recorded as a mistake in that rule's class.
    #[arg(long)]
    pub bug_class: Option<String>,
    /// For --severity pre_existing: the item (CER-n) or mistake class (MC-n) it goes to.
    #[arg(long)]
    pub link: Option<String>,
    /// The review's tokens, when the reviewer reported them.
    #[arg(long)]
    pub tokens: Option<i64>,
}

#[derive(Debug, Args)]
pub struct ResolveArgs {
    pub id: String,
    /// fixed, declined, unproven, dup, intentional or didnt_matter.
    #[arg(long)]
    pub outcome: FindingOutcome,
    /// The Bash call (`toolu_…`) that reran the repro.
    #[arg(long)]
    pub tool_use: Option<String>,
    #[arg(long, requires = "tool_use")]
    pub transcript: Option<String>,
    #[command(flatten)]
    pub class: ClassFlags,
}

fn line(f: &Finding) -> String {
    let asked = if f.asked != f.severity { format!(" (asked {}, no repro)", f.asked) } else { String::new() };
    let pr = f.pr_url.trim_start_matches("https://github.com/");
    let class = f.bug_class.as_deref().map(|c| format!(" [{c}]")).unwrap_or_default();
    let link = f.link.as_deref().map(|l| format!(" → {l}")).unwrap_or_default();
    format!("{:<6} {:<12} {:<12}{asked} {pr}  {}{class}{link}", f.id, f.severity.as_str(), f.outcome.as_str(), f.title)
}

pub fn run(app: &mut App, cmd: FindingCmd) -> Result<Out> {
    match cmd {
        FindingCmd::Add(a) => {
            let n = NewFinding {
                pr: a.pr,
                head: a.head,
                severity: Some(a.severity),
                title: a.title,
                repro: a.repro_file.as_deref().map(read_text).transpose()?,
                files: a.files,
                reviewer: a.reviewer,
                bug_class: a.bug_class,
                link: a.link,
                tokens: a.tokens,
            };
            let f = app.write(Source::Cli, |tx, ctx| finding::add(tx, ctx, &n))?;
            let mut text = format!("Recorded {}.", line(&f));
            if let Some(m) = f.mistake_id.as_deref() {
                let class = app.read(|r, _| Ok(r.mistake(m)?.and_then(|m| m.class_id)))?;
                let class = class.map(|c| format!(" in {c}")).unwrap_or_default();
                text.push_str(&format!(
                    "\nIt broke a repo rule: {m}{class}; a repeat opens the item that makes it impossible (`correct` skill)."
                ));
            }
            if f.asked != f.severity {
                text.push_str("\nNo repro: it is a nit, which the author may decline in one line.");
            }
            Out::new(&f, text)
        }
        FindingCmd::List { pr, open } => {
            let url = match pr {
                Some(p) => Some(crate::domain::ops::proof::pr_url(&app.cfg, &p).ok_or_else(|| {
                    crate::error::Error::usage(format!("--pr must be a PR (repo#N or its URL): {p:?}"))
                })?),
                None => None,
            };
            let mut fs = app.read(|r, _| r.findings(url.as_deref()))?;
            if open {
                fs.retain(|f| f.outcome == FindingOutcome::Open);
            }
            let text =
                if fs.is_empty() { "No findings.".into() } else { fs.iter().map(line).collect::<Vec<_>>().join("\n") };
            Out::new(&fs, text)
        }
        FindingCmd::Resolve(a) => {
            let rerun = match a.tool_use.as_deref() {
                Some(id) => {
                    Some(Rerun { call: observed_call(app, id, a.transcript.clone(), None, MistakeKind::CodeDefect)? })
                }
                None => None,
            };
            let class = a.class.choice();
            let r = app.write(Source::Cli, |tx, ctx| finding::resolve(tx, ctx, &a.id, a.outcome, rerun, &class))?;
            let mut text = format!("Settled {}.", line(&r.finding));
            if let Some(m) = &r.mistake {
                text.push_str(&format!("\nRecorded {} (code_defect, {}).", m.mistake.id, m.mistake.outcome));
            }
            Out::new(&r, text)
        }
    }
}
