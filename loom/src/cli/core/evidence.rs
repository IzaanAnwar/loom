use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::cli::app::{App, Out, read_text};
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::domain::ops::evidence;
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum EvidenceCmd {
    /// Record evidence; a qa_verified file must be a filled-in templates/verification.md, a deploy_audit file a
    /// filled-in templates/deploy-audit.md, a pre_merge_e2e file a filled-in templates/pre-merge-e2e.md.
    Add(AddArgs),
    List {
        #[arg(long)]
        work: String,
    },
}

#[derive(Debug, Args)]
pub struct AddArgs {
    #[arg(long)]
    pub work: String,
    #[arg(long)]
    pub kind: EvidenceKind,
    /// The proof number (1-based) this evidence covers.
    #[arg(long)]
    pub proof: Option<u32>,
    /// Markdown body, e.g. a filled-in templates/verification.md ("-" reads stdin).
    #[arg(long)]
    pub file: Option<PathBuf>,
    #[arg(long)]
    pub revision: Option<String>,
    #[arg(long = "ref")]
    pub reference: Option<String>,
    /// This replaces a wrong entry (its id): the old one stays in the history, marked superseded, and stops counting.
    #[arg(long)]
    pub supersedes: Option<String>,
    /// The evidence shows a failure.
    #[arg(long, conflicts_with = "pass")]
    pub fail: bool,
    /// The evidence shows a pass (the default; for scripts that say so).
    #[arg(long)]
    pub pass: bool,
    /// What it also attests, for the council: fails_without_fix, old_client_compat, ui_rubric, rollback_note
    /// (repeatable).
    #[arg(long = "flag")]
    pub flags: Vec<String>,
}

pub fn run(app: &mut App, cmd: EvidenceCmd) -> Result<Out> {
    match cmd {
        EvidenceCmd::Add(a) => {
            let input = EvidenceAdd {
                work_id: a.work,
                kind: a.kind,
                proof_n: a.proof,
                revision: a.revision,
                reference: a.reference,
                body_md: a.file.as_deref().map(read_text).transpose()?.unwrap_or_default(),
                ok: !a.fail,
                flags: a.flags,
            };
            let supersedes = a.supersedes.clone();
            let e = app.write(Source::Cli, |tx, ctx| match &supersedes {
                Some(old) => evidence::supersede(tx, ctx, old, &input),
                None => evidence::add(tx, ctx, &input),
            })?;
            let verdict = if e.ok { "passing" } else { "failing" };
            Out::new(&e, format!("Recorded {verdict} {} evidence {} on {}", e.kind, e.id, e.work_id))
        }
        EvidenceCmd::List { work } => {
            let items = app.read(|r, _| {
                crate::domain::ops::need_work(r, &work)?;
                r.evidence(&work)
            })?;
            let text: Vec<String> = items
                .iter()
                .map(|e| {
                    format!("{} {:<11} {} {}", e.created_at, e.kind.as_str(), if e.ok { "ok  " } else { "FAIL" }, e.id)
                })
                .collect();
            Out::new(&items, if text.is_empty() { "No evidence.".to_string() } else { text.join("\n") })
        }
    }
}
