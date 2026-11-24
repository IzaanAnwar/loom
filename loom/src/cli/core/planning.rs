//! `loom plan` (CER-489): the live view of an approved plan, and the planner's score on the eval set.

use std::path::PathBuf;

use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::domain::ops::proposal;
use crate::domain::planning::{self, EvalCase};
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum PlanCmd {
    /// The approved plan of an item as it stands: items and their stages, phases with their checkpoints, the
    /// forecast of what is left against the approved baseline, and the findings that hold today.
    Show { id: String },
    /// Score the planner on the eval set: each real past plan's must-flags found, and no block on good plans.
    Eval {
        #[arg(long, default_value = "fixtures/plans")]
        dir: PathBuf,
    },
}

pub fn run(app: &mut App, cmd: PlanCmd) -> Result<Out> {
    match cmd {
        PlanCmd::Show { id } => {
            let live = app
                .read(|r, ctx| proposal::live(r, ctx, &id))?
                .ok_or_else(|| Error::not_found("approved plan", &id))?;
            let mut lines = vec![format!("{id}: plan {} ({} items)", live.decision_id, live.items.len())];
            if let (Some(b), Some(slip)) = (&live.baseline, live.slip) {
                lines.push(format!("baseline P50 {} / P85 {}; slip {slip:+} working days", b.p50, b.p85));
            }
            for p in &live.phases {
                let cps: Vec<String> = p
                    .checkpoints
                    .iter()
                    .map(|(k, ok)| format!("{k} {}", if *ok { "proven" } else { "open" }))
                    .collect();
                lines.push(format!("phase {}: {} — exit: {} [{}]", p.key, p.title, p.exit, cps.join(", ")));
            }
            for i in &live.items {
                let stage = i.stage.map(|s| s.words()).unwrap_or_else(|| "not created".into());
                lines.push(format!(
                    "  {:<14} {:<10} {:<12} {} ({})",
                    i.key,
                    i.child.as_deref().unwrap_or("-"),
                    stage,
                    i.title,
                    i.accountable.as_deref().unwrap_or("no owner")
                ));
            }
            lines.push(proposal::report_text(&live.report));
            Out::new(&live, lines.join("\n"))
        }
        PlanCmd::Eval { dir } => {
            let mut scores = Vec::new();
            let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
                .map_err(|e| Error::usage(format!("{}: {e}", dir.display())))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect();
            files.sort();
            for f in files {
                let text = std::fs::read_to_string(&f)?;
                let case: EvalCase =
                    toml::from_str(&text).map_err(|e| Error::usage(format!("{}: {e}", f.display())))?;
                scores.push(planning::score(&case));
            }
            let lines: Vec<String> = scores
                .iter()
                .map(|s| {
                    let mut l = format!("{}/{} must-flags  {}", s.found, s.expected, s.name);
                    if !s.missed.is_empty() {
                        l.push_str(&format!("\n    missed: {}", s.missed.join(", ")));
                    }
                    if !s.false_blocks.is_empty() {
                        l.push_str(&format!("\n    blocks a good plan: {}", s.false_blocks.join(", ")));
                    }
                    l
                })
                .collect();
            Out::new(&scores, lines.join("\n"))
        }
    }
}

const BROWSERS: &[&str] =
    &["/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "google-chrome", "chromium", "chromium-browser"];

/// `loom report plan`: the report's Markdown on stdout or in `out`, and a PDF through a headless browser.
pub fn report(app: &mut App, id: &str, out: Option<PathBuf>, pdf: Option<PathBuf>, record: bool) -> Result<Out> {
    use crate::domain::ops::report;
    let r = if record {
        app.write(crate::domain::model::Source::Cli, |tx, ctx| report::record(tx, ctx, id))?
    } else {
        app.read(|r, ctx| report::plan_report(r, ctx, id))?
    };
    if let Some(p) = &out {
        std::fs::write(p, &r.markdown).map_err(|e| Error::usage(format!("{}: {e}", p.display())))?;
    }
    if let Some(p) = &pdf {
        let html = format!(
            "<!doctype html><meta charset=utf-8><style>body{{font:14px/1.5 sans-serif;max-width:46em;margin:2em auto}}\
             table{{border-collapse:collapse}}td,th{{border:1px solid #ccc;padding:4px 8px}}</style>{}",
            crate::server::markdown::render(&r.markdown)
        );
        let tmp = std::env::temp_dir().join(format!("loom-report-{}.html", std::process::id()));
        std::fs::write(&tmp, html)?;
        let printed = BROWSERS.iter().any(|b| {
            std::process::Command::new(b)
                .args(["--headless", "--disable-gpu", &format!("--print-to-pdf={}", p.display())])
                .arg(&tmp)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        });
        let _ = std::fs::remove_file(&tmp);
        if !printed {
            return Err(Error::usage("no headless Chrome or Chromium found to print the PDF; the Markdown is written"));
        }
    }
    let text = if out.is_some() || pdf.is_some() {
        format!("{}: {} report written", id, r.status)
    } else {
        r.markdown.clone()
    };
    Out::new(&r, text)
}
