//! `loom yard`: the workshop yard, where agents try their own ideas on local-only `yard/<name>/<slug>` branches;
//! `loom law`: the owner's standing grants over one kind of ask.

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::{law, yard};
use crate::error::{Error, Result};

mod plot;
mod ruleset;

use plot::fence;

#[derive(Debug, Subcommand)]
pub enum YardCmd {
    /// Open a plot for this agent's idea: a clone with no remote, on a `yard/<your name>/<slug>` branch.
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
    /// A GitHub ruleset refusing `yard/**` branches, where the repo's plan offers rulesets: printed, or applied
    /// with `--apply` (owner).
    Setup {
        /// The repo (a `[gh.repos]` name or owner/name).
        repo: String,
        #[arg(long)]
        apply: bool,
    },
}

pub fn run(app: &mut App, cmd: Option<YardCmd>) -> Result<Out> {
    let plot = match cmd.unwrap_or(YardCmd::List) {
        YardCmd::Open { slug, why, repo } => return open(app, &slug, &why, repo),
        YardCmd::Close { plot } => app.write(Source::Cli, |tx, ctx| yard::close(tx, ctx, &plot))?,
        YardCmd::Promote { plot, work } => app.write(Source::Cli, |tx, ctx| yard::promote(tx, ctx, &plot, &work))?,
        YardCmd::List => return list(app),
        YardCmd::Setup { repo, apply } => return setup(app, &repo, apply),
    };
    let text = match plot.state {
        yard::PlotState::Open => format!("{}: plot open on {} in {}.", plot.id, plot.branch, plot.repo),
        state => format!("{}: {} ({})", plot.id, state.as_str(), plot.branch),
    };
    Out::new(&plot_json(&plot), text)
}

/// Opens a plot and makes its clone; a plot whose clone can't be made is closed at once.
fn open(app: &mut App, slug: &str, why: &str, repo: Option<String>) -> Result<Out> {
    let here = std::env::current_dir().ok().map(|d| d.to_string_lossy().to_string());
    let repo = repo
        .or_else(|| here.as_deref().and_then(|h| app.cfg.gh.repo_for_path(h)))
        .ok_or_else(|| Error::usage("which repo? `--repo <name>` (a [gh.repos] name)"))?;
    // The plot is cloned from this checkout when it is the repo's, else from the repo's clone.
    let in_here = here.as_deref().and_then(|h| app.cfg.gh.repo_for_path(h)).is_some_and(|r| same(app, &r, &repo));
    let checkout = match here.filter(|_| in_here) {
        Some(h) => std::path::PathBuf::from(h),
        None => app.cfg.gh.clone_dir(&repo)?,
    };
    let src = plot::Source::of(&checkout).map_err(|why| Error::refused(format!("no plot: {why}")))?;
    let plot = app.write(Source::Cli, |tx, ctx| yard::open(tx, ctx, &repo, slug, why))?;
    let dir = src.plot_dir(&plot.branch);
    if let Err(why) = plot::make(&src, &dir, &plot.branch) {
        app.write(Source::Cli, |tx, ctx| yard::close(tx, ctx, &plot.id))?;
        return Err(Error::refused(format!("{}'s clone couldn't be made ({why}), so it is closed", plot.id)));
    }
    let hook = match fence(&dir) {
        Ok(_) => "A pre-push hook refuses yard refs too.".to_string(),
        Err(why) => format!("No pre-push hook was added ({why})."),
    };
    let text = format!(
        "{}: plot open on {} at {}. Work there: it is a clone with no remote, so its work stays on this machine; it \
         closes after 72h. {hook}",
        plot.id,
        plot.branch,
        dir.display()
    );
    let mut out = plot_json(&plot);
    out["dir"] = json!(dir);
    Out::new(&out, text)
}

/// Whether two names (a `[gh.repos]` key, a repo name) are the same repo.
fn same(app: &App, a: &str, b: &str) -> bool {
    let name = |n: &str| app.cfg.gh.resolve(n).map_or_else(|| n.to_string(), |(_, name)| name);
    a == b || name(a) == name(b)
}

fn list(app: &mut App) -> Result<Out> {
    let (plots, spend) = app.read(|r, ctx| Ok((yard::plots(r, ctx.now)?, yard::spent(r, ctx.now)?)))?;
    let mut lines = vec![format!(
        "The yard: {} of {} builder slot, {} of {} builder-minutes counted for the last day; plots close after 72h.",
        plots.values().filter(|p| p.state == yard::PlotState::Open).count(),
        yard::SLOTS,
        spend.minutes,
        yard::BUDGET_MINUTES
    )];
    for p in plots.values() {
        lines.push(format!("{}  {}  {}  {}  {}", p.id, p.state.as_str(), p.branch, p.by, p.why));
    }
    let rows: Vec<_> = plots.values().map(plot_json).collect();
    let body = json!({"plots": rows, "spent": spend.minutes, "budget": yard::BUDGET_MINUTES,
        "next_drop_at": spend.next_drop_at});
    Out::new(&body, lines.join("\n"))
}

/// Prints the ruleset; with `apply`, the owner's proof and then GitHub.
fn setup(app: &mut App, repo: &str, apply: bool) -> Result<Out> {
    let gh = &app.cfg.gh;
    let full = match gh.resolve(repo) {
        Some((key, _)) => gh.repo_full(&gh.repos[&key])?,
        None => gh.repo_full(repo)?,
    };
    let body = ruleset::body();
    if !apply {
        let text = format!(
            "A GitHub ruleset for {full} that refuses creating or updating any yard/** branch, for everyone. It is a \
             backstop where GitHub offers rulesets (a public repo or a paid plan); the yard is fenced by its plots' \
             own config and loom's merge and release guards either way.\n{}\nThe owner applies it with `loom yard \
             setup {repo} --apply`.",
            serde_json::to_string_pretty(&body).unwrap_or_default()
        );
        return Out::new(&json!({"repo": full, "ruleset": body, "applied": false}), text);
    }
    let words = format!("add a GitHub ruleset to {full} that refuses yard/** branches");
    let refusal = "only the owner changes a repo's rulesets";
    app.read(|_, ctx| ctx.as_owner_for(crate::owner::Act::Merge, &words, refusal).map(|_| ()))?;
    let host = crate::gh::api::Endpoints::for_host(&app.cfg.gh.host).map_err(Error::usage)?.host;
    let id = ruleset::apply(&host, &full).map_err(Error::refused)?;
    let text = format!("{full}: ruleset {id} refuses creating or updating yard/** branches.");
    Out::new(&json!({"repo": full, "ruleset": body, "applied": true, "id": id}), text)
}

fn plot_json(p: &yard::Plot) -> serde_json::Value {
    json!({"id": p.id, "repo": p.repo, "branch": p.branch, "by": p.by, "why": p.why, "state": p.state.as_str(),
        "opened_at": p.opened_at, "expires_at": p.expires_at, "work": p.work})
}

#[derive(Debug, Subcommand)]
pub enum LawCmd {
    /// The laws, their uses and the revoked ones.
    List,
    /// Make a kind of ask a law (`config:gh.repos@<owner>` or `config:guard.min_disk_gb`): a critical act, so your system check every time. Prod, money,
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
