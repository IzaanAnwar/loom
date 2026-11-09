use clap::{Args, Subcommand};

use super::text;
use crate::cli::app::{App, Out};
use crate::domain::input::RunStart;
use crate::domain::model::*;
use crate::domain::ops::{self, run};
use crate::error::Result;
use crate::store::RunQuery;

#[derive(Debug, Subcommand)]
pub enum RunCmd {
    /// Start a run on a work item; checks capacity, dependencies and the retry ceiling.
    Start(StartArgs),
    Stop {
        run: String,
        #[arg(long)]
        outcome: RunOutcome,
        #[arg(long)]
        summary: Option<String>,
    },
    List {
        /// Running, validating, awaiting the owner, stalled or queued.
        #[arg(long)]
        live: bool,
        #[arg(long)]
        lost: bool,
        #[arg(long)]
        work: Option<String>,
        #[arg(long)]
        session: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    Show {
        run: String,
    },
    /// Print a resume brief and start a child run that continues this one.
    Resume {
        run: String,
    },
    /// Link a run (run id or Claude agent id) to a work item.
    Bind {
        run_or_agent: String,
        #[arg(long)]
        work: String,
        #[arg(long)]
        parent: Option<String>,
        /// What an `other` run becomes (default builder).
        #[arg(long)]
        kind: Option<RunKind>,
    },
    /// Register a long-lived process (a dev server, OrbStack for a test run) to this session, so the board shows
    /// who runs it and hints to stop it once the session is idle or gone.
    RegisterProcess {
        /// What it is ("app dev server").
        #[arg(long)]
        name: String,
        #[arg(long)]
        pid: Option<u32>,
        /// The process listening on this port.
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        work: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct StartArgs {
    #[arg(long)]
    pub work: String,
    #[arg(long, default_value = "builder")]
    pub kind: RunKind,
    #[arg(long = "domain")]
    pub domains: Vec<String>,
    /// Queue instead of refusing when a limit is full.
    #[arg(long)]
    pub queue: bool,
    #[arg(long)]
    pub model: Option<String>,
    #[arg(long)]
    pub cwd: Option<String>,
    #[arg(long)]
    pub branch: Option<String>,
    #[arg(long)]
    pub transcript: Option<String>,
    #[arg(long)]
    pub agent_id: Option<String>,
    #[arg(long)]
    pub parent: Option<String>,
}

#[derive(Debug, Args)]
pub struct NextArgs {
    #[arg(long, default_value_t = 3)]
    pub n: usize,
    /// Claim the first item that can start now for this session, in the same transaction.
    #[arg(long)]
    pub claim: bool,
}

pub fn run(app: &mut App, cmd: RunCmd) -> Result<Out> {
    match cmd {
        RunCmd::Start(a) => {
            let input = RunStart {
                kind: a.kind,
                work_id: Some(a.work),
                domains: a.domains,
                queue: a.queue,
                enforce: true,
                session_id: None,
                agent_id: a.agent_id,
                parent_run_id: a.parent,
                model: a.model,
                cc_version: None,
                cwd: a.cwd,
                branch: a.branch,
                transcript_path: a.transcript,
                promote: None,
            };
            let r = app.write(Source::Cli, |tx, ctx| {
                run::sweep(tx, ctx)?;
                run::start(tx, ctx, &input)
            })??;
            let verb = if r.exec_state == ExecState::Queued { "queued" } else { "started" };
            Out::new(&r, format!("Run {} {verb} on {}", r.id, r.work_id.as_deref().unwrap_or("-")))
        }
        RunCmd::Stop { run: id, outcome, summary } => {
            let r = app.write(Source::Cli, |tx, ctx| run::stop(tx, ctx, &id, outcome, summary.as_deref()))?;
            Out::new(&r, text::run_line(&r))
        }
        RunCmd::List { live, lost, work, session, limit } => {
            let mut states = Vec::new();
            if live {
                states.extend(ops::live_states());
                states.push(ExecState::Queued);
            }
            if lost {
                states.push(ExecState::Lost);
            }
            let q = RunQuery { work_id: work, session_id: session, states, ..Default::default() };
            let mut runs = app.write(Source::Cli, |tx, ctx| {
                run::sweep(tx, ctx)?;
                run::list(&*tx, &q)
            })?;
            if runs.len() > limit {
                runs.drain(..runs.len() - limit);
            }
            Out::new(&runs, text::lines(&runs, text::run_line, "No runs."))
        }
        RunCmd::Show { run: id } => {
            let r = app.read(|r, _| ops::need_run(r, &id))?;
            Out::new(&r, text::run_line(&r))
        }
        RunCmd::Resume { run: id } => {
            let b = app.write(Source::Cli, |tx, ctx| run::resume(tx, ctx, &id))??;
            Out::new(&b, format!("{}\nNew run: {}", b.brief.trim_end(), b.run.id))
        }
        RunCmd::Bind { run_or_agent, work, parent, kind } => {
            let r =
                app.write(Source::Cli, |tx, ctx| run::bind(tx, ctx, &run_or_agent, &work, parent.as_deref(), kind))?;
            let text = match &r {
                Some(r) => format!("Run {} bound to {work}", r.id),
                None => format!("{run_or_agent} will bind to {work} when its run starts"),
            };
            Out::new(&r, text)
        }
        RunCmd::RegisterProcess { name, pid, port, work } => {
            super::coord::register_process(app, &name, pid, port, work.as_deref())
        }
    }
}

pub fn next(app: &mut App, args: NextArgs) -> Result<Out> {
    if args.claim {
        let c = app.write(Source::Cli, |tx, ctx| {
            run::sweep(tx, ctx)?;
            ops::next::claim_next(tx, ctx, args.n)
        })?;
        let text = match &c.claimed {
            Some(cl) => format!("Claimed {} for session {}", cl.target, cl.session_id),
            None => "Nothing to claim now.".to_string(),
        };
        return Out::new(&c, text);
    }
    let n = app.write(Source::Cli, |tx, ctx| {
        run::sweep(tx, ctx)?;
        ops::next::next(&*tx, ctx, args.n)
    })?;
    let mut t: Vec<String> = n
        .items
        .iter()
        .enumerate()
        .map(|(i, it)| {
            let now = if (i as u32) < n.free_slots { "now " } else { "wait" };
            format!("{now} {:<8} {:<7} {:<6} {}", it.work_id, it.reason, it.priority.as_str(), it.title)
        })
        .collect();
    if t.is_empty() {
        t.push("Nothing runnable.".to_string());
    }
    if let Some(h) = &n.held_by {
        t.push(format!("Held: {h}"));
    }
    Out::new(&n, t.join("\n"))
}
