//! `loom yard`: the workshop yard, where agents try their own ideas on local-only `yard/<name>/<slug>` branches;
//! `loom law`: the owner's standing grants over one kind of ask.

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::{law, yard};
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum YardCmd {
    /// Open a plot for this agent's idea: a `yard/<your name>/<slug>` branch that never leaves this machine.
    Open {
        slug: String,
        /// What the idea is, in a line.
        #[arg(long)]
        why: String,
        /// The repo (a `[gh.repos]` name); this checkout's by default.
        #[arg(long)]
        repo: Option<String>,
    },
    /// Close a plot: its branch is kept locally, never pushed.
    Close { plot: String },
    /// The owner takes a plot's idea on as an item, built on a normal branch.
    Promote {
        plot: String,
        #[arg(long)]
        work: String,
    },
    /// The yard's plots and what it may still spend.
    List,
}

pub fn run(app: &mut App, cmd: Option<YardCmd>) -> Result<Out> {
    let plot = match cmd.unwrap_or(YardCmd::List) {
        YardCmd::Open { slug, why, repo } => {
            let here = std::env::current_dir().ok().map(|d| d.to_string_lossy().to_string());
            let repo = repo
                .or_else(|| here.as_deref().and_then(|h| app.cfg.gh.repo_for_path(h)))
                .ok_or_else(|| Error::usage("which repo? `--repo <name>` (a [gh.repos] name)"))?;
            app.write(Source::Cli, |tx, ctx| yard::open(tx, ctx, &repo, &slug, &why))?
        }
        YardCmd::Close { plot } => app.write(Source::Cli, |tx, ctx| yard::close(tx, ctx, &plot))?,
        YardCmd::Promote { plot, work } => app.write(Source::Cli, |tx, ctx| yard::promote(tx, ctx, &plot, &work))?,
        YardCmd::List => {
            let (plots, spent) = app.read(|r, ctx| Ok((yard::plots(r, ctx.now)?, yard::spent_pct(r, ctx.now)?)))?;
            let mut lines = vec![format!(
                "The yard: {} of {} builder slot, {spent}% of {}% of the day's run time; plots close after 72h.",
                plots.values().filter(|p| p.state == yard::PlotState::Open).count(),
                yard::SLOTS,
                yard::BUDGET_PCT
            )];
            for p in plots.values() {
                lines.push(format!("{}  {}  {}  {}  {}", p.id, p.state.as_str(), p.branch, p.by, p.why));
            }
            let rows: Vec<_> = plots.values().map(plot_json).collect();
            return Out::new(&json!({"plots": rows, "spent_pct": spent}), lines.join("\n"));
        }
    };
    let text = match plot.state {
        yard::PlotState::Open => format!(
            "{}: plot open on {} in {}. `git switch -c {}` there; it stays on this machine and closes after 72h.",
            plot.id, plot.branch, plot.repo, plot.branch
        ),
        state => format!("{}: {} ({})", plot.id, state.as_str(), plot.branch),
    };
    Out::new(&plot_json(&plot), text)
}

fn plot_json(p: &yard::Plot) -> serde_json::Value {
    json!({"id": p.id, "repo": p.repo, "branch": p.branch, "by": p.by, "why": p.why, "state": p.state.as_str(),
        "opened_at": p.opened_at, "expires_at": p.expires_at, "work": p.work})
}

#[derive(Debug, Subcommand)]
pub enum LawCmd {
    /// The laws, their uses and the revoked ones.
    List,
    /// Make a kind of ask a law (`config:gh.repos`): a critical act, so your system check every time. Prod, money,
    /// secrets, deletes and legal matters never become laws.
    Make {
        kind: String,
        /// Open asks of that kind the law answers now.
        #[arg(long = "answers")]
        answers: Vec<String>,
    },
    /// Revoke a law: the next ask of its kind asks you again.
    Revoke { law: String },
}

pub fn law(app: &mut App, cmd: Option<LawCmd>) -> Result<Out> {
    let one = match cmd.unwrap_or(LawCmd::List) {
        LawCmd::Make { kind, answers } => app.write(Source::Cli, |tx, ctx| law::make(tx, ctx, &kind, &answers))?,
        LawCmd::Revoke { law: id } => app.write(Source::Cli, |tx, ctx| law::revoke(tx, ctx, &id))?,
        LawCmd::List => {
            let laws = app.read(|r, _| law::all(r))?;
            let lines: Vec<String> = laws.iter().map(line).collect();
            let text = if lines.is_empty() { "No laws: every ask asks you.".to_string() } else { lines.join("\n") };
            return Out::new(&laws.iter().map(law_json).collect::<Vec<_>>(), text);
        }
    };
    Out::new(&law_json(&one), line(&one))
}

fn line(l: &law::Law) -> String {
    let state = match l.revoked_at {
        Some(_) => "revoked".to_string(),
        None => format!("{} use{}", l.uses, if l.uses == 1 { "" } else { "s" }),
    };
    format!("{}  {}  {} ({state})", l.id, l.kind.as_string(), l.label)
}

fn law_json(l: &law::Law) -> serde_json::Value {
    json!({"id": l.id, "kind": l.kind.as_string(), "label": l.label, "made_at": l.made_at, "uses": l.uses,
        "last_used": l.last_used, "revoked_at": l.revoked_at})
}
