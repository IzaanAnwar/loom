use clap::Args;

use super::text;
use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::council::{self, When};
use crate::domain::ops::train::{self, Train, TrainState};
use crate::error::{Error, Result};
use crate::store::PrQuery;

#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct TrainArgs {
    #[command(subcommand)]
    pub cmd: Option<TrainCmd>,
    /// One service (a `[gh.repos]` key or repo name); every service when left out.
    pub repo: Option<String>,
}

#[derive(Debug, clap::Subcommand)]
pub enum TrainCmd {
    /// The owner: a merged PR that names no item ships as it is, so it stops blocking the train.
    Ack {
        pr: String,
        #[arg(long)]
        reason: String,
    },
}

#[derive(Debug, Args)]
pub struct CouncilArgs {
    /// One PR (URL or `repo#N`).
    #[arg(long, conflicts_with = "work")]
    pub pr: Option<String>,
    /// Every PR on an item.
    #[arg(long)]
    pub work: Option<String>,
}

pub fn train(app: &mut App, a: TrainArgs) -> Result<Out> {
    if let Some(TrainCmd::Ack { pr, reason }) = a.cmd {
        let url = app.write(crate::domain::model::Source::Cli, |tx, ctx| train::ack(tx, ctx, &pr, &reason))?;
        return Out::new(
            &serde_json::json!({"acked": url, "reason": reason}),
            format!("{url}: ships as is ({reason})"),
        );
    }
    let t = app.read(|r, ctx| train::train(r, ctx.cfg, ctx.now, a.repo.as_deref()))?;
    let text = train_text(&t);
    Out::new(&t, text)
}

fn state_word(s: TrainState) -> &'static str {
    match s {
        TrainState::Ready => "ready to tag",
        TrainState::ReadyAfter => "ready after",
        TrainState::Blocked => "blocked",
        TrainState::Empty => "nothing to ship",
    }
}

fn train_text(t: &Train) -> String {
    let mut out = Vec::new();
    if t.services.iter().any(|s| !s.after.is_empty()) {
        out.push(format!("Tag in this order: {}", t.order.join(" → ")));
    } else if !t.order.is_empty() {
        out.push(format!("Any order (no service waits on another): {}", t.order.join(", ")));
    }
    if !t.cycle.is_empty() {
        out.push(format!("No order: {} wait on each other", t.cycle.join(", ")));
    }
    for s in &t.services {
        let since = s.tag.as_deref().unwrap_or("no prod tag yet");
        let after = if s.state == TrainState::ReadyAfter { format!(" {}", s.after.join(", ")) } else { String::new() };
        out.push(format!("{:<10} since {since}: {}{after}", s.key, state_word(s.state)));
        for i in &s.items {
            let marks: Vec<String> =
                i.matrix.cells.iter().map(|c| format!("{} {}", short_key(c.key), c.mark.symbol())).collect();
            let prs: Vec<&str> = i.prs.iter().map(|p| p.label.as_str()).collect();
            out.push(format!("  {:<8} {}  [{}]  {}", i.id, marks.join(" · "), prs.join(", "), i.title));
            out.push(format!("           {}", i.next.line()));
        }
        for p in &s.untracked {
            let acked = p.acked.as_deref().map(|r| format!("  (acked: {r})")).unwrap_or_default();
            out.push(format!("  {:<8} {}  {}{acked}", "-", p.label, p.title.as_deref().unwrap_or("")));
        }
        for r in s.reasons.iter().take(8) {
            out.push(format!("    ✗ {r}"));
        }
        if s.reasons.len() > 8 {
            out.push(format!("    … {} more (--json)", s.reasons.len() - 8));
        }
        if s.state != TrainState::Empty {
            out.push(format!("    {}", rollback_line(s)));
        }
    }
    if out.is_empty() { "No services ship by a prod tag.".into() } else { out.join("\n") }
}

/// One line: how many steps undo the next tag, and the items a plain revert can't undo.
pub fn rollback_line(s: &train::ServiceTrain) -> String {
    let r = &s.rollback;
    let mut line = match r.steps.len() {
        0 => format!("rollback: no steps; add [rollback] {} to loom.toml", s.key),
        n => format!(
            "rollback: {n} step{} back to {}",
            if n == 1 { "" } else { "s" },
            r.to.as_deref().unwrap_or("the tag in prod")
        ),
    };
    let missing: Vec<String> =
        r.notes.iter().filter(|n| !n.noted).map(|n| format!("{} ({})", n.work_id, n.pr)).collect();
    let noted = r.notes.len() - missing.len();
    if !missing.is_empty() {
        line.push_str(&format!(
            "; a revert can't undo {}: add a note with `loom evidence add --flag rollback_note`",
            missing.join(", ")
        ));
    } else if noted > 0 {
        line.push_str(&format!("; {noted} change{} with a rollback note", if noted == 1 { "" } else { "s" }));
    }
    line
}

fn short_key(k: crate::domain::ops::proof::CellKey) -> &'static str {
    use crate::domain::ops::proof::CellKey as K;
    match k {
        K::Review => "review",
        K::Ci => "ci",
        K::QaDeploy => "qa",
        K::QaVerified => "verified",
        K::DeployAudit => "audit",
        K::Rollout => "order",
    }
}

pub fn council(app: &mut App, a: CouncilArgs) -> Result<Out> {
    let verdicts = app.read(|r, ctx| {
        let prs: Vec<Pr> = match (&a.pr, &a.work) {
            (Some(p), _) => {
                let url = crate::domain::ops::proof::pr_url(ctx.cfg, p)
                    .ok_or_else(|| Error::usage(format!("not a PR: {p}")))?;
                vec![r.pr(&url)?.ok_or_else(|| Error::not_found("PR", &url))?]
            }
            (None, Some(w)) => {
                crate::domain::ops::need_work(r, w)?;
                r.prs(&PrQuery { work_id: Some(w.clone()), ..Default::default() })?
            }
            (None, None) => return Err(Error::usage("council needs --pr or --work")),
        };
        let mut out = Vec::new();
        for p in prs.into_iter().filter(|p| p.state != PrState::Closed) {
            let Some(w) = a.work.clone().or_else(|| p.work_id.clone()).map(|w| r.work(&w)).transpose()?.flatten()
            else {
                continue;
            };
            let when = if p.state == PrState::Merged { When::Release } else { When::Merge };
            out.push(council::evaluate(r, ctx.cfg, &p, &w, when)?);
        }
        Ok(out)
    })?;
    let lines: Vec<String> = verdicts.iter().flat_map(text::council_lines).collect();
    let text = if verdicts.iter().all(|v| v.checks.is_empty()) {
        "No council check applies.".to_string()
    } else {
        lines.join("\n")
    };
    Out::new(&verdicts, text)
}
