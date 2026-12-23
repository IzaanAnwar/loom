use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::clock::parse_duration;
use crate::domain::model::{RunKind, Source};
use crate::domain::ops::principles::{self, Report};
use crate::error::Result;
use crate::store::{Reader, RunQuery};

/// Limits an agent proves real (`principles.no_self_limits`).
#[derive(Debug, Subcommand)]
pub enum LimitCmd {
    /// Record that a limit is real for this session and repo (24h): what you tried, and its exact output, copied from
    /// a tool result in this session's transcript.
    #[command(after_help = "Example:
  loom limit prove \"the iOS simulator tests need Xcode 17\" --tried \"ran xcodebuild test -scheme App\" \
--evidence \"xcodebuild: error: SDK iphonesimulator19.0 cannot be located\"")]
    Prove {
        claim: String,
        #[arg(long)]
        tried: String,
        #[arg(long)]
        evidence: String,
    },
    /// Every proved limit, newest first.
    List,
}

/// What the principle checks caught.
#[derive(Debug, Subcommand)]
pub enum PrinciplesCmd {
    /// Limit claims challenged, proved real, overturned (the agent then did it), left standing and dropped, per
    /// member, with recent examples.
    Report {
        /// How far back (`7d`, `24h`).
        #[arg(long, default_value = "7d")]
        since: String,
    },
}

pub fn limit(app: &mut App, cmd: LimitCmd) -> Result<Out> {
    match cmd {
        LimitCmd::Prove { claim, tried, evidence } => {
            let cwd = std::env::current_dir().ok().map(|d| d.display().to_string());
            let (repo, paths) = app.read(|r, ctx| {
                let repo = cwd.as_deref().and_then(|c| ctx.cfg.gh.repo_for_path(c));
                Ok((repo, transcripts(r, ctx.session_id.as_deref(), ctx.run_id.as_deref())?))
            })?;
            let seen = crate::cli::transcript::result_holds(&paths, &evidence);
            let p = app.write(Source::Cli, |tx, ctx| {
                principles::prove(tx, ctx, repo.as_deref(), &claim, &tried, &evidence, seen)
            })?;
            let text = format!("Proved for this session and repo for 24h: {}. It is not challenged again.", p.claim);
            Out::new(&p, text)
        }
        LimitCmd::List => {
            let all = app.read(|r, _| principles::proved(r))?;
            let lines: Vec<String> = all
                .iter()
                .map(|p| {
                    let how = if p.auto { "a failed call in its turn" } else { "loom limit prove" };
                    format!("{}  {} ({how})\n  tried: {}\n  evidence: {}", p.at, p.claim, p.tried, p.evidence)
                })
                .collect();
            let text = if lines.is_empty() { "No limit proved yet.".to_string() } else { lines.join("\n") };
            Out::new(&all, text)
        }
    }
}

/// The transcripts a proof's evidence may come from: the caller's run's, its session's, and the session's
/// subagents' written to within a proof's life.
fn transcripts(r: &dyn Reader, session: Option<&str>, run: Option<&str>) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    if let Some(run) = run.map(|id| r.run(id)).transpose()?.flatten() {
        out.extend(run.transcript_path);
    }
    if let Some(sid) = session {
        let q = RunQuery { session_id: Some(sid.into()), kind: Some(RunKind::Session), ..Default::default() };
        if let Some(path) = r.runs(&q)?.into_iter().rev().find_map(|s| s.transcript_path) {
            let dir = std::path::PathBuf::from(format!("{}/subagents", path.strip_suffix(".jsonl").unwrap_or(&path)));
            out.push(path);
            let fresh = |e: &std::fs::DirEntry| {
                e.metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t.elapsed().is_ok_and(|a| a < principles::PROOF_LIFE))
            };
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(fresh) {
                out.push(e.path().display().to_string());
            }
        }
    }
    out.dedup();
    Ok(out)
}

pub fn run(app: &mut App, cmd: PrinciplesCmd) -> Result<Out> {
    match cmd {
        PrinciplesCmd::Report { since } => {
            let span = parse_duration(&since)?;
            let rep = app.read(|r, ctx| principles::report(r, ctx.now, span))?;
            let text = report_text(&rep, &since);
            Out::new(&rep, text)
        }
    }
}

fn report_text(rep: &Report, since: &str) -> String {
    let mut lines = vec![format!(
        "Last {since}: {} limit claims challenged, {} proved real, {} overturned (the agent then did it), {} left \
         standing, {} dropped (reworded, not done).",
        rep.total.challenged, rep.total.proved, rep.total.overturned, rep.total.stood, rep.total.dropped
    )];
    for (member, c) in &rep.by_member {
        lines.push(format!(
            "  {member}: {} challenged, {} proved, {} overturned, {} standing, {} dropped",
            c.challenged, c.proved, c.overturned, c.stood, c.dropped
        ));
    }
    for e in &rep.examples {
        lines.push(format!("  {} {} {}: \"{}\"", e.at, e.member, e.outcome, e.claim));
    }
    lines.join("\n")
}
