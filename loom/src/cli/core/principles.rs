use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::clock::parse_duration;
use crate::domain::model::Source;
use crate::domain::ops::principles::{self, Report};
use crate::error::Result;

/// Limits an agent proves real (`principles.no_self_limits`).
#[derive(Debug, Subcommand)]
pub enum LimitCmd {
    /// Record that a limit is real: what you tried, and the exact error, doc or command output that rules it out.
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
    /// Limit claims challenged, proved real, overturned (the agent then did it) and left standing, per member, with
    /// recent examples.
    Report {
        /// How far back (`7d`, `24h`).
        #[arg(long, default_value = "7d")]
        since: String,
    },
}

pub fn limit(app: &mut App, cmd: LimitCmd) -> Result<Out> {
    match cmd {
        LimitCmd::Prove { claim, tried, evidence } => {
            let p = app.write(Source::Cli, |tx, ctx| principles::prove(tx, ctx, &claim, &tried, &evidence))?;
            let text = format!("Proved: {}. It is not challenged again.", p.claim);
            Out::new(&p, text)
        }
        LimitCmd::List => {
            let all = app.read(|r, _| principles::proved(r))?;
            let lines: Vec<String> = all
                .iter()
                .map(|p| format!("{}  {}\n  tried: {}\n  evidence: {}", p.at, p.claim, p.tried, p.evidence))
                .collect();
            let text = if lines.is_empty() { "No limit proved yet.".to_string() } else { lines.join("\n") };
            Out::new(&all, text)
        }
    }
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
        "Last {since}: {} limit claims challenged, {} proved real, {} overturned (the agent did it), {} left standing.",
        rep.challenged, rep.proved, rep.overturned, rep.stood
    )];
    for (member, c) in &rep.by_member {
        lines.push(format!(
            "  {member}: {} challenged, {} proved, {} overturned, {} standing",
            c.challenged, c.proved, c.overturned, c.stood
        ));
    }
    for e in &rep.examples {
        lines.push(format!("  {} {} {}: \"{}\"", e.at, e.member, e.outcome, e.claim));
    }
    lines.join("\n")
}
