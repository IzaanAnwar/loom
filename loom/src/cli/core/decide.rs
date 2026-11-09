use std::time::{Duration, Instant};

use clap::Subcommand;

use super::text;
use crate::cli::app::{App, Out};
use crate::clock::parse_duration;
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::domain::ops::{artefact, decide, run};
use crate::error::{Error, ErrorCode, Result};
use crate::store::DecisionQuery;

const POLL: Duration = Duration::from_millis(250);
const HEARTBEAT: Duration = Duration::from_secs(60);

#[derive(Debug, Subcommand)]
pub enum DecideCmd {
    /// Ask the owner; the answer reaches this session's inbox. A task (`--kind task`) is text the owner sends or
    /// reads: its body shows in full on the board with a Copy button, and it is answered Sent, Done or Not now.
    /// With `--body-file` (any kind) the ask comes from the file: give <WHAT> <UNBLOCKS>, or <WHAT> <ASK> <UNBLOCKS>
    /// and the file follows the ask.
    Ask {
        what: String,
        ask: String,
        unblocks: Option<String>,
        #[arg(long = "option")]
        options: Vec<String>,
        #[arg(long)]
        gate: Option<GateFor>,
        #[arg(long, default_value = "decision")]
        kind: DecisionKind,
        #[arg(long)]
        work: Option<String>,
        /// The body (Markdown), read from this file.
        #[arg(long)]
        body_file: Option<std::path::PathBuf>,
        /// A file shown inside the task on the board (Markdown rendered, images inline); kept as an artefact.
        #[arg(long = "attach")]
        attach: Vec<std::path::PathBuf>,
    },
    /// Block until the decision is answered, done or dropped (exit 3 on timeout).
    Wait {
        id: String,
        #[arg(long, default_value = "30m")]
        timeout: String,
    },
    /// Answer it. From an agent, `--relayed` says the owner gave this answer in the session, `--context` where
    /// (an `M-n`, a URL). An answer that disagrees with a standing one is recorded as a conflict and refused.
    Answer {
        id: String,
        answer: String,
        #[arg(long)]
        relayed: bool,
        #[arg(long)]
        context: Option<String>,
    },
    /// Replace the standing answer (answered by mistake, or the owner changed their mind); the old one stays in the log.
    Supersede {
        id: String,
        #[arg(long)]
        answer: String,
        #[arg(long)]
        reason: String,
        #[arg(long)]
        relayed: bool,
        #[arg(long)]
        context: Option<String>,
    },
    /// Answers that disagree: a later answer refused against the standing one, or one question answered two ways.
    Conflicts,
    /// Mark a gate the sync opened as reviewed at its PR's current head; it reaches the owner once the
    /// head's checks are green.
    Ready {
        id: String,
        #[arg(long)]
        note: Option<String>,
    },
    Done {
        id: String,
    },
    Drop {
        id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    List {
        /// Include answered, done and dropped.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        work: Option<String>,
    },
    Show {
        id: String,
    },
}

/// The ask and what it unblocks from the positionals and `--body-file` (CER-308: the same arity with or without it).
fn ask_text(ask: String, unblocks: Option<String>, body_file: Option<&std::path::Path>) -> Result<(String, String)> {
    let body = body_file
        .map(|p| std::fs::read_to_string(p).map_err(|e| Error::usage(format!("cannot read {}: {e}", p.display()))))
        .transpose()?;
    Ok(match (body, unblocks) {
        (Some(body), None) => (body, ask),
        (Some(body), Some(unblocks)) => (format!("{}\n\n{}", ask.trim_end(), body.trim_end()), unblocks),
        (None, Some(unblocks)) => (ask, unblocks),
        (None, None) => {
            return Err(Error::usage(
                "a decision needs <WHAT> <ASK> <UNBLOCKS> (with --body-file, <WHAT> <UNBLOCKS> also works: the file is \
                 the ask)",
            ));
        }
    })
}

fn one(d: Decision) -> Result<Out> {
    let line = text::decision_line(&d);
    Out::new(&d, line)
}

pub fn run(app: &mut App, cmd: DecideCmd) -> Result<Out> {
    match cmd {
        DecideCmd::Ask { what, ask, unblocks, options, gate, kind, work, body_file, attach } => {
            if kind != DecisionKind::Task && !attach.is_empty() {
                return Err(Error::usage(
                    "--attach is for a task (add --kind task); a decision carries a file's text with --body-file",
                ));
            }
            let (ask, unblocks) = ask_text(ask, unblocks, body_file.as_deref())?;
            let files = attach
                .iter()
                .map(|p| {
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                    Ok((name, super::room::store_file(app, p)?))
                })
                .collect::<Result<Vec<_>>>()?;
            let input = DecisionAsk { kind, what, ask, unblocks, options, gate_for: gate, work_id: work };
            one(app.write(Source::Cli, |tx, ctx| {
                let d = decide::ask(tx, ctx, &input)?;
                for (name, stored) in &files {
                    let on = artefact::On { work: d.work_id.as_deref(), msg: None, decision: Some(&d.id) };
                    artefact::record(tx, ctx, name, stored, &on, None)?;
                }
                Ok(d)
            })?)
        }
        DecideCmd::Wait { id, timeout } => one(wait(app, &id, parse_duration(&timeout)?)?),
        DecideCmd::Answer { id, answer, relayed, context } => {
            let how = decide::How { relayed, context };
            one(app.write(Source::Cli, |tx, ctx| decide::answer_with(tx, ctx, &id, &answer, &how))??)
        }
        DecideCmd::Supersede { id, answer, reason, relayed, context } => {
            let how = decide::How { relayed, context };
            one(app.write(Source::Cli, |tx, ctx| decide::supersede(tx, ctx, &id, &answer, &reason, &how))?)
        }
        DecideCmd::Conflicts => {
            let cs = app.read(|r, ctx| decide::conflicts(r, ctx.now))?;
            let lines: Vec<String> = cs
                .iter()
                .map(|c| {
                    let other = c.other.as_deref().map(|o| format!(" and {o}")).unwrap_or_default();
                    let from = |f: &Option<AnswerFrom>| f.as_ref().map(decide::describe).unwrap_or_default();
                    format!(
                        "{}{other}: \"{}\" ({}) vs \"{}\" ({}) · {}",
                        c.decision,
                        c.standing,
                        from(&c.standing_from),
                        c.other_answer,
                        from(&c.other_from),
                        c.what
                    )
                })
                .collect();
            Out::new(&cs, if lines.is_empty() { "No conflicting answers.".to_string() } else { lines.join("\n") })
        }
        DecideCmd::Ready { id, note } => {
            if let Some(url) = app.read(|r, _| Ok(decide::get(r, &id)?.gate_pr()))?
                && let Err(e) = crate::cli::sync::sync_pr(app, &url)
            {
                eprintln!("loom: could not sync {url} ({}); using the head loom has", e.message);
            }
            let d = app.write(Source::Cli, |tx, ctx| decide::ready(tx, ctx, &id, note.as_deref()))?;
            let mut line = text::decision_line(&d);
            if d.waits_on_review()
                && let Some(url) = d.gate_pr()
            {
                let ws =
                    app.read(|r, ctx| crate::domain::ops::gate::waiting_on(r, ctx, std::slice::from_ref(&d), &url))?;
                for w in ws {
                    line.push_str(&format!("\nstill waiting on review: {}", w.why.join("; ")));
                    for c in w.failing {
                        line.push_str(&format!("\n  to clear {}: {}", c.name, c.fix.unwrap_or_default()));
                    }
                }
            }
            Out::new(&d, line)
        }
        DecideCmd::Done { id } => one(app.write(Source::Cli, |tx, ctx| decide::done(tx, ctx, &id))?),
        DecideCmd::Drop { id, reason } => {
            one(app.write(Source::Cli, |tx, ctx| decide::drop(tx, ctx, &id, reason.as_deref()))?)
        }
        DecideCmd::List { all, work } => {
            let states = if all { vec![] } else { vec![DecisionState::Open] };
            let q = DecisionQuery { states, work_id: work, ..Default::default() };
            let ds = app.read(|r, _| decide::list(r, &q))?;
            Out::new(&ds, text::lines(&ds, text::decision_line, "No open decisions."))
        }
        DecideCmd::Show { id } => {
            let (d, steps, files) =
                app.read(|r, _| Ok((decide::get(r, &id)?, decide::history(r, &id)?, artefact::of_decision(r, &id)?)))?;
            let mut t = vec![text::decision_line(&d)];
            if d.kind == DecisionKind::Task {
                t.push(d.ask.clone());
            } else {
                t.push(format!("  ask: {}", d.ask));
                t.push(format!("  unblocks: {}", d.unblocks));
                if !d.options.is_empty() {
                    t.push(format!("  options: {}", d.options.join(" · ")));
                }
            }
            if d.kind == DecisionKind::Task {
                t.extend(
                    files.iter().map(|a| format!("  attached {} {} (`loom room artefact {}`)", a.id, a.name, a.id)),
                );
            }
            for s in steps.iter().filter(|s| s.kind != "answered" || steps.len() > 1) {
                t.push(format!("  {} {} \"{}\" by {}", s.at, s.kind, s.answer, decide::describe(&s.from)));
            }
            Out::new(&d, t.join("\n"))
        }
    }
}

/// Polls until the decision leaves `open`; the caller's run keeps its heartbeat meanwhile.
fn wait(app: &mut App, id: &str, timeout: Duration) -> Result<Decision> {
    let started = Instant::now();
    let mut beat = Instant::now();
    loop {
        let d = app.read(|r, _| decide::get(r, id))?;
        if d.state != DecisionState::Open {
            return Ok(d);
        }
        if started.elapsed() >= timeout {
            return Err(Error::new(ErrorCode::Timeout, format!("{id} is still open after {}s", timeout.as_secs())));
        }
        if beat.elapsed() >= HEARTBEAT {
            beat = Instant::now();
            app.write(Source::Cli, |tx, ctx| match ctx.run_id.clone() {
                Some(run_id) => run::heartbeat(tx, ctx, &run_id),
                None => Ok(()),
            })?;
        }
        std::thread::sleep(POLL);
    }
}
