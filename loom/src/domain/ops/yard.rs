//! The workshop yard: agents try their own ideas on `yard/<name>/<slug>` branches. A yard branch stays on this
//! machine: the push, merge and release guards refuse it everywhere else. The yard holds at most one builder at a
//! time and five percent of a day's run time, and a plot closes on its own after 72 hours.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Event, Run};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, RunQuery, Tx};

pub const PREFIX: &str = "yard/";
/// Builders the yard may hold at once.
pub const SLOTS: u32 = 1;
/// The yard's share of a day's run time, in percent.
pub const BUDGET_PCT: f64 = 5.0;
/// A plot's life before it is archived.
pub const LIFE: Duration = Duration::from_secs(72 * 3600);
const DAY: Duration = Duration::from_secs(24 * 3600);
/// Runs that started this long ago may still have run in the last day.
const WEEK: Duration = Duration::from_secs(7 * 24 * 3600);

/// Whether `branch` (a bare name or `refs/heads/…`) is a yard branch.
pub fn is_yard(branch: &str) -> bool {
    branch.trim_start_matches("refs/heads/").starts_with(PREFIX)
}

/// The words a guard refuses a yard branch with.
pub fn local_only(branch: &str, what: &str) -> String {
    format!(
        "{branch} is a yard branch: yard work stays on this machine, so loom never lets it {what}. To keep the idea, \
         an owner's item takes it on (`loom yard promote <plot> --work <item>`) on a normal branch."
    )
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plot {
    pub id: String,
    pub repo: String,
    pub branch: String,
    pub by: String,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub why: String,
    pub opened_at: Ts,
    pub expires_at: Ts,
    pub state: PlotState,
    pub work: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlotState {
    Open,
    Archived,
    Promoted,
}

impl PlotState {
    pub fn as_str(self) -> &'static str {
        match self {
            PlotState::Open => "open",
            PlotState::Archived => "archived",
            PlotState::Promoted => "promoted",
        }
    }
}

fn s(e: &Event, k: &str) -> Option<String> {
    e.data.get(k).and_then(Value::as_str).map(str::to_string)
}

/// Every plot, from its events; an open plot past its life reads as archived.
pub fn plots(r: &dyn Reader, now: Ts) -> Result<BTreeMap<String, Plot>> {
    let kinds = [ty::YARD_OPENED, ty::YARD_CLOSED, ty::YARD_PROMOTED].map(str::to_string).to_vec();
    let mut out: BTreeMap<String, Plot> = BTreeMap::new();
    for e in r.events(&EventQuery { kinds, ..Default::default() })? {
        let Some(id) = e.subject.clone() else { continue };
        match e.kind.as_str() {
            ty::YARD_OPENED => {
                let plot = Plot {
                    id: id.clone(),
                    repo: s(&e, "repo").unwrap_or_default(),
                    branch: s(&e, "branch").unwrap_or_default(),
                    by: s(&e, "by").unwrap_or_default(),
                    agent_id: s(&e, "agent_id"),
                    session_id: e.session_id.clone(),
                    why: s(&e, "why").unwrap_or_default(),
                    opened_at: e.ts,
                    expires_at: e.ts.plus(LIFE),
                    state: PlotState::Open,
                    work: None,
                };
                out.insert(id, plot);
            }
            ty::YARD_CLOSED => {
                if let Some(p) = out.get_mut(&id).filter(|p| p.state == PlotState::Open) {
                    p.state = PlotState::Archived;
                    p.expires_at = p.expires_at.min(e.ts);
                }
            }
            _ => {
                if let Some(p) = out.get_mut(&id).filter(|p| p.state == PlotState::Open) {
                    p.state = PlotState::Promoted;
                    p.work = e.work_id.clone();
                }
            }
        }
    }
    for p in out.values_mut().filter(|p| p.state == PlotState::Open && p.expires_at <= now) {
        p.state = PlotState::Archived;
    }
    Ok(out)
}

/// The yard's share of the last day's run time, in percent: minutes its agents ran over all runs' minutes.
pub fn spent_pct(r: &dyn Reader, now: Ts) -> Result<f64> {
    let since = now.minus(DAY);
    let plots = plots(r, now)?;
    let yard_agents: Vec<&str> = plots.values().filter_map(|p| p.agent_id.as_deref()).collect();
    let (mut all, mut yard) = (0i64, 0i64);
    for run in r.runs(&RunQuery { started_after: Some(since.minus(WEEK)), ..Default::default() })? {
        let mins = minutes(&run, since, now);
        all += mins;
        if run.agent_id.as_deref().is_some_and(|a| yard_agents.contains(&a)) {
            yard += mins;
        }
    }
    Ok(if all == 0 { 0.0 } else { (yard as f64 * 1000.0 / all as f64).round() / 10.0 })
}

fn minutes(run: &Run, since: Ts, now: Ts) -> i64 {
    let from = run.started_at.max(since);
    let to = run.ended_at.unwrap_or(now).min(now);
    ((to.unix_ms() - from.unix_ms()) / 60_000).max(0)
}

/// Opens a plot for the calling agent: `yard/<its given name>/<slug>`, under the yard's caps.
pub fn open(tx: &mut dyn Tx, ctx: &Ctx, repo: &str, slug: &str, why: &str) -> Result<Plot> {
    let slug = slug.trim().to_ascii_lowercase();
    if slug.is_empty() || slug.len() > 40 || !slug.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(Error::usage("a plot's slug is a few words joined by dashes, such as faster-replay"));
    }
    if why.trim().is_empty() {
        return Err(Error::usage("say in a line what the idea is (`--why`)"));
    }
    let run = match ctx.run_id.as_deref() {
        Some(id) => tx.run(id)?,
        None => None,
    };
    let Some(agent) = run.as_ref().and_then(|r| r.agent_id.clone()) else {
        return Err(Error::refused("the yard is for agents' own ideas: open a plot from a subagent"));
    };
    let name = tx.resident_by_agent(&agent)?.map(|r| r.name).ok_or_else(|| {
        Error::refused("this agent has no town name yet, so it has no plot name: open it from a subagent loom named")
    })?;
    let all = plots(&*tx, ctx.now)?;
    let open: Vec<&Plot> = all.values().filter(|p| p.state == PlotState::Open).collect();
    if open.len() as u32 >= SLOTS {
        return Err(Error::refused(format!(
            "the yard holds {SLOTS} builder at a time and {} works there now ({}): try again when it closes",
            open[0].by, open[0].branch
        )));
    }
    let spent = spent_pct(&*tx, ctx.now)?;
    if spent >= BUDGET_PCT {
        return Err(Error::refused(format!(
            "the yard used {spent}% of the last day's run time and may use {BUDGET_PCT}%: try again tomorrow"
        )));
    }
    let branch = format!("{PREFIX}{}/{slug}", name.to_ascii_lowercase());
    if all.values().any(|p| p.repo == repo && p.branch == branch) {
        return Err(Error::refused(format!("{branch} was a plot already: choose another slug")));
    }
    let id = format!("Y-{}", all.len() + 1);
    let data = json!({"repo": repo, "branch": branch, "by": name, "agent_id": agent, "why": why.trim()});
    emit(tx, ctx, ctx.event(ty::YARD_OPENED).subject(id.as_str()).run(ctx.run_id.as_deref()).data(data))?;
    plots(&*tx, ctx.now)?.remove(&id).ok_or_else(|| Error::internal("the plot was not recorded"))
}

/// Closes a plot: its agent or the owner; its branch is kept, archived, never pushed.
pub fn close(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Plot> {
    let p = plots(&*tx, ctx.now)?.remove(id).ok_or_else(|| Error::not_found("plot", id))?;
    if p.state == PlotState::Open {
        emit(tx, ctx, ctx.event(ty::YARD_CLOSED).subject(id).data(json!({"branch": p.branch})))?;
    }
    plots(&*tx, ctx.now)?.remove(id).ok_or_else(|| Error::not_found("plot", id))
}

/// The owner takes a plot's idea on as an item: the item's branch is a normal one, under the usual guards.
pub fn promote(tx: &mut dyn Tx, ctx: &Ctx, id: &str, work: &str) -> Result<Plot> {
    let owner = ctx.as_owner("only the owner takes a yard idea on as work")?;
    super::need_work(&*tx, work)?;
    let p = plots(&*tx, ctx.now)?.remove(id).ok_or_else(|| Error::not_found("plot", id))?;
    if p.state != PlotState::Open {
        return Err(Error::refused(format!("{id} is {}", p.state.as_str())));
    }
    emit(tx, &owner, owner.event(ty::YARD_PROMOTED).subject(id).work(Some(work)).data(json!({"branch": p.branch})))?;
    plots(&*tx, ctx.now)?.remove(id).ok_or_else(|| Error::not_found("plot", id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yard_branch_is_known_by_its_prefix() {
        assert!(is_yard("yard/mika/faster-replay"));
        assert!(is_yard("refs/heads/yard/mika/x"));
        assert!(!is_yard("loom-1-yard"));
        assert!(!is_yard("main"));
    }
}
