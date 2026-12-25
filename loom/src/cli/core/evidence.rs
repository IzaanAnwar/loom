use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::cli::app::{App, Out, read_text};
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::domain::ops::evidence;
use crate::error::{Error, Result};
use crate::store::PrQuery;

macro_rules! examples {
    () => {
        "Examples:
  loom evidence add --work ITEM-12 --kind review --ref app#41 --revision 3f2a1c9e --note \"reviewed: no blockers\"
  loom evidence add --work ITEM-12 --kind qa_verified --file verification.md --dry-run
  loom evidence add --work ITEM-12 --kind test --revision 3f2a1c9e --fail --note \"2 of 90 failed: path.rs\""
    };
}

#[derive(Debug, Subcommand)]
pub enum EvidenceCmd {
    /// Record evidence; a qa_verified file must be a filled-in templates/verification.md, a deploy_audit file a
    /// filled-in templates/deploy-audit.md, a pre_merge_e2e file a filled-in templates/pre-merge-e2e.md.
    #[command(after_help = examples!(), after_long_help = concat!(
        examples!(),
        "\n\nqa_verified --file (templates/verification.md; check it first with --dry-run):\n\n",
        include_str!("../../../../templates/verification.md"),
        "\ndeploy_audit --file: templates/deploy-audit.md; pre_merge_e2e --file: templates/pre-merge-e2e.md."
    ))]
    Add(AddArgs),
    /// Show an evidence record, including its author and revision.
    Show { id: String },
    List {
        #[arg(long)]
        work: String,
    },
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The work item it is for (ITEM-n).
    #[arg(long)]
    pub work: String,
    /// What the evidence is.
    #[arg(long)]
    pub kind: EvidenceKind,
    /// The proof number (1-based) this evidence covers.
    #[arg(long)]
    pub proof: Option<u32>,
    /// Markdown body, e.g. a filled-in templates/verification.md ("-" reads stdin).
    #[arg(long, short = 'f')]
    pub file: Option<PathBuf>,
    /// The commit it is for: a full or short SHA. One loom doesn't know yet syncs the item's open PRs first.
    #[arg(long)]
    pub revision: Option<String>,
    /// Free text: the whole body, or a note after the --file body.
    #[arg(long)]
    pub note: Option<String>,
    /// Where it can be checked: a PR (repo#n or its URL), a CI run's URL, a file or a link.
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
    /// Check the body against its template and print each field with its line; record nothing.
    #[arg(long)]
    pub dry_run: bool,
}

/// A revision loom doesn't know on the item is usually a head pushed since the last sync: the PR `--ref` names, else
/// the item's open PRs, are synced once before the evidence is checked.
fn sync_unknown_head(app: &mut App, work_id: &str, reference: Option<&str>, rev: &str) -> Result<()> {
    let urls = app.read(|r, ctx| {
        if !evidence::is_sha(&rev.trim().to_lowercase()) || evidence::revision_known(r, work_id, rev)? {
            return Ok(vec![]);
        }
        if let Some(url) = reference.and_then(|x| crate::domain::ops::proof::pr_url(ctx.cfg, x)) {
            return Ok(vec![url]);
        }
        let q = PrQuery {
            work_id: Some(work_id.into()),
            states: vec![PrState::Open, PrState::Draft],
            ..Default::default()
        };
        Ok(r.prs(&q)?.into_iter().map(|p| p.url).collect())
    })?;
    for url in urls {
        if let Err(e) = crate::cli::sync::sync_pr(app, &url) {
            crate::errln!("loom: could not sync {url} ({}); checking the revision against what loom has", e.message);
        }
    }
    Ok(())
}

pub fn run(app: &mut App, cmd: EvidenceCmd) -> Result<Out> {
    match cmd {
        EvidenceCmd::Add(a) => {
            let file = a.file.as_deref().map(read_text).transpose()?.unwrap_or_default();
            let body_md = match a.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                Some(note) if file.trim().is_empty() => note.to_string(),
                Some(note) => format!("{}\n\n{note}\n", file.trim_end()),
                None => file,
            };
            if a.dry_run {
                return dry_run(a.kind, &body_md);
            }
            let input = EvidenceAdd {
                work_id: a.work,
                kind: a.kind,
                proof_n: a.proof,
                revision: a.revision,
                reference: a.reference,
                body_md,
                ok: !a.fail,
                flags: a.flags,
            };
            if let Some(rev) = input.revision.as_deref() {
                sync_unknown_head(app, &input.work_id, input.reference.as_deref(), rev)?;
            }
            app.read(|r, ctx| {
                evidence::warm(r, ctx, &input);
                Ok(())
            })?;
            if crate::gh::heads::unsaved() {
                app.write(Source::Cli, |tx, _| crate::gh::heads::save(tx))?;
            }
            let supersedes = a.supersedes.clone();
            let e = app.write(Source::Cli, |tx, ctx| match &supersedes {
                Some(old) => evidence::supersede(tx, ctx, old, &input),
                None => evidence::add(tx, ctx, &input),
            })?;
            let verdict = if e.ok { "passing" } else { "failing" };
            Out::new(&e, format!("Recorded {verdict} {} evidence {} on {}", e.kind, e.id, e.work_id))
        }
        EvidenceCmd::Show { id } => {
            let e = app.read(|r, _| r.evidence_item(&id)?.ok_or_else(|| Error::not_found("evidence", &id)))?;
            let text = format!(
                "{} {} on {} ({})\nRecorded by: {} at {}\nRevision: {}\nReference: {}\n\n{}",
                e.id,
                e.kind,
                e.work_id,
                if e.ok { "passing" } else { "failing" },
                e.created_by,
                e.created_at,
                e.revision.as_deref().unwrap_or("-"),
                e.reference.as_deref().unwrap_or("-"),
                e.body_md
            );
            Out::new(&e, text)
        }
        EvidenceCmd::List { work } => {
            let items = app.read(|r, _| {
                crate::domain::ops::need_work(r, &work)?;
                r.evidence(&work)
            })?;
            let text: Vec<String> = items
                .iter()
                .map(|e| {
                    format!(
                        "{} {:<11} {} {:<40} {}",
                        e.created_at,
                        e.kind.as_str(),
                        if e.ok { "ok  " } else { "FAIL" },
                        e.revision.as_deref().unwrap_or("-"),
                        e.id
                    )
                })
                .collect();
            Out::new(&items, if text.is_empty() { "No evidence.".to_string() } else { text.join("\n") })
        }
    }
}

/// `evidence add --dry-run`: each template field with the line it is on, and what would be refused (exit 3).
fn dry_run(kind: EvidenceKind, body: &str) -> Result<Out> {
    let fields = evidence::field_lines(kind, body);
    let problems = evidence::template_problems(kind, body);
    let mut lines = Vec::new();
    for (name, line, value) in &fields {
        let at = line.map(|l| format!("line {l}")).unwrap_or_else(|| "missing".into());
        let v = value.as_deref().unwrap_or("").lines().next().unwrap_or("");
        lines.push(format!("{at:>8}  {name}: {v}"));
    }
    let report = serde_json::json!({
        "ok": problems.is_empty(),
        "problems": problems,
        "fields": fields.iter().map(|(n, l, v)| serde_json::json!({"field": n, "line": l, "value": v})).collect::<Vec<_>>(),
    });
    if problems.is_empty() {
        lines.push(format!("{} would be accepted (nothing recorded: --dry-run)", kind.as_str()));
        return Out::new(&report, lines.join("\n"));
    }
    Err(Error::refused(format!("{}\nwould be refused: {}", lines.join("\n"), problems.join("; "))).with_details(report))
}
