use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::cli::transcript;
use crate::clock::Ts;
use crate::domain::model::{ExecState, Run, RunKind, Source, TokenUsage, UsageCount, UsageSkipped};
use crate::domain::ops::{run, usage};
use crate::error::{Error, Result};
use crate::store::RunQuery;

#[derive(Debug, Subcommand)]
pub enum UsageCmd {
    /// Record a rate-limit window sample.
    Sample {
        #[arg(long, default_value = "seven_day")]
        window: String,
        #[arg(long)]
        pct: f64,
        #[arg(long)]
        resets_at: Option<String>,
        /// The Claude account (config dir name) the sample is of; default the calling session's.
        #[arg(long)]
        account: Option<String>,
    },
    /// Add one turn's tokens to a run, as the API reported them.
    Add {
        #[arg(long)]
        run: String,
        /// Uncached input tokens.
        #[arg(long = "in")]
        tokens_in: i64,
        #[arg(long = "out")]
        tokens_out: i64,
        #[arg(long, default_value_t = 0)]
        cache_read: i64,
        #[arg(long, default_value_t = 0)]
        cache_write: i64,
        /// The model that answered.
        #[arg(long)]
        model: Option<String>,
    },
    /// Count ended runs' tokens from their transcripts, each API response once; the count replaces the live one.
    Count {
        /// Runs to count; default every ended run not counted yet.
        runs: Vec<String>,
    },
}

pub fn run(app: &mut App, cmd: UsageCmd) -> Result<Out> {
    match cmd {
        UsageCmd::Sample { window, pct, resets_at, account } => {
            let resets: Option<Ts> = resets_at.as_deref().map(str::parse).transpose()?;
            let s = app.write(Source::Cli, |tx, ctx| usage::sample(tx, ctx, &window, pct, resets, account.as_deref()))?;
            let of = if s.account.is_empty() { String::new() } else { format!(" ({})", s.account) };
            Out::new(&s, format!("{} {}%{of}", s.window, s.pct))
        }
        UsageCmd::Add { run: id, tokens_in, tokens_out, cache_read, cache_write, model } => {
            let u = TokenUsage { tokens_in, tokens_out, cache_read, cache_write, model };
            let t = app.write(Source::Cli, |tx, ctx| run::add_tokens(tx, ctx, &id, &u, false))?;
            Out::new(
                &t,
                format!(
                    "{}: {} in, {} out, {} cache read, {} cache write",
                    t.run_id, t.tokens_in, t.tokens_out, t.cache_read, t.cache_write
                ),
            )
        }
        UsageCmd::Count { runs } => {
            let all = app.read(|r, _| r.runs(&RunQuery { states: ExecState::ALL.to_vec(), ..Default::default() }))?;
            let picked: Vec<&Run> = if runs.is_empty() {
                all.iter().filter(|r| r.exec_state.is_ended() && !r.tokens_exact).collect()
            } else {
                runs.iter()
                    .map(|id| all.iter().find(|r| &r.id == id).ok_or_else(|| Error::not_found("run", id)))
                    .collect::<Result<_>>()?
            };
            let done = count(app, &picked, &all, Source::Cli)?;
            let mut text = format!("{} counted, {} skipped", done.counted.len(), done.skipped.len());
            for s in &done.skipped {
                text.push_str(&format!("\n  {}: {}", s.run_id, s.why));
            }
            Out::new(&done, text)
        }
    }
}

/// A session run shares the session's transcript; runs from before loom kept its path find it through a subagent's
/// (`<dir>/<session>/subagents/agent-<id>.jsonl` sits beside `<dir>/<session>.jsonl`).
fn transcript_of(r: &Run, all: &[Run]) -> Option<String> {
    if let Some(p) = &r.transcript_path {
        return Some(p.clone());
    }
    let sid = r.session_id.as_deref().filter(|_| r.kind == RunKind::Session)?;
    let own = format!("/{sid}.jsonl");
    let under = format!("/{sid}/subagents/");
    all.iter().filter(|o| o.session_id.as_deref() == Some(sid)).filter_map(|o| o.transcript_path.as_deref()).find_map(
        |p| {
            if p.ends_with(&own) {
                Some(p.to_string())
            } else {
                p.find(&under).map(|at| format!("{}/{sid}.jsonl", &p[..at]))
            }
        },
    )
}

/// Counts each ended run from its transcript. A session run takes the part of the session's transcript written
/// while it ran; a subagent's transcript is its own.
pub fn count(app: &mut App, picked: &[&Run], all: &[Run], source: Source) -> Result<UsageCount> {
    let mut out = UsageCount::default();
    let mut counts: Vec<(String, TokenUsage)> = Vec::new();
    for r in picked {
        let skip = |why: &str| UsageSkipped { run_id: r.id.clone(), why: why.to_string() };
        if !r.exec_state.is_ended() {
            out.skipped.push(skip("still running"));
            continue;
        }
        let Some(path) = transcript_of(r, all) else {
            out.skipped.push(skip("no transcript recorded"));
            continue;
        };
        let (from, to) = if r.kind == RunKind::Session { (Some(r.started_at), r.ended_at) } else { (None, None) };
        match transcript::usage_between(&path, from, to) {
            Ok(u) => counts.push((r.id.clone(), u)),
            Err(e) => out.skipped.push(skip(&format!("cannot read {path}: {e}"))),
        }
    }
    if !counts.is_empty() {
        out.counted = app.write(source, |tx, ctx| {
            counts.iter().map(|(id, u)| run::add_tokens(tx, ctx, id, u, true)).collect::<Result<Vec<_>>>()
        })?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(id: &str, kind: RunKind, session: &str, path: Option<&str>) -> Run {
        Run {
            id: id.into(),
            work_id: None,
            parent_run_id: None,
            resumes_run_id: None,
            session_id: Some(session.into()),
            agent_id: None,
            actor_id: "agent:main".into(),
            kind,
            model: None,
            cc_version: None,
            cwd: None,
            branch: None,
            transcript_path: path.map(str::to_string),
            started_at: Ts::from_unix_ms(0),
            last_seen_at: Ts::from_unix_ms(0),
            exec_state: ExecState::Completed,
            ended_at: None,
            end_reason: None,
            summary: None,
            resumed_by: None,
            tokens_in: 0,
            tokens_out: 0,
            cache_read: 0,
            cache_write: 0,
            tokens_exact: false,
            domains: vec![],
        }
    }

    #[test]
    fn a_session_run_finds_its_transcript_beside_a_subagents() {
        let main = run("R1", RunKind::Session, "sid", None);
        let sub = run("R2", RunKind::Builder, "sid", Some("/p/x/sid/subagents/agent-a1.jsonl"));
        let other = run("R3", RunKind::Session, "sid2", None);
        let all = [main.clone(), sub.clone(), other.clone()];
        assert_eq!(transcript_of(&main, &all).as_deref(), Some("/p/x/sid.jsonl"));
        assert_eq!(transcript_of(&sub, &all).as_deref(), Some("/p/x/sid/subagents/agent-a1.jsonl"));
        assert_eq!(transcript_of(&other, &all), None);
        let with_own = run("R4", RunKind::Session, "sid2", Some("/p/x/sid2.jsonl"));
        assert_eq!(transcript_of(&other, &[other.clone(), with_own]).as_deref(), Some("/p/x/sid2.jsonl"));
    }
}
