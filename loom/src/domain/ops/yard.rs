//! The workshop yard: agents try their own ideas on `yard/<name>/<slug>` branches. A yard branch stays on this
//! machine: a plot is a clone with no remote, and the merge and release guards refuse it everywhere else. The yard
//! holds at most one working builder at a time and 72 builder-minutes a day, and a plot closes after 72 hours.

use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, RunQuery, Tx};

pub const PREFIX: &str = "yard/";
/// Builders the yard may hold at once.
pub const SLOTS: u32 = 1;
/// The builder-minutes the yard may spend in a day: five percent of one builder's day.
pub const BUDGET_MINUTES: i64 = 72;
/// A plot's life before it is archived.
pub const LIFE: Duration = Duration::from_secs(72 * 3600);
const DAY: Duration = Duration::from_secs(24 * 3600);
/// A plot whose agent ran this recently holds the yard's slot.
const ACTIVE: Duration = Duration::from_secs(2 * 3600);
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
                    p.expires_at = p.expires_at.min(e.ts);
                }
            }
        }
    }
    for p in out.values_mut().filter(|p| p.state == PlotState::Open && p.expires_at <= now) {
        p.state = PlotState::Archived;
    }
    Ok(out)
}

/// What the yard spent in the last day, as facts that move only when a plot agent runs or a spend ages out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spend {
    /// Plot agents' minutes while their plot was open, for runs last seen in the last day.
    pub minutes: i64,
    /// When the oldest of those runs leaves the day, and `minutes` drops.
    pub next_drop_at: Option<Ts>,
}

impl Spend {
    pub fn over(&self) -> bool {
        self.minutes >= BUDGET_MINUTES
    }
}

/// The yard's spend over the last day. Each plot run counts whole at the moment it last ran, so the figure never
/// slides with the clock: it changes when a plot agent runs, and at `next_drop_at`.
pub fn spent(r: &dyn Reader, now: Ts) -> Result<Spend> {
    spent_of(r, &plots(r, now)?, now)
}

fn spent_of(r: &dyn Reader, plots: &BTreeMap<String, Plot>, now: Ts) -> Result<Spend> {
    let since = now.minus(DAY);
    let mut out = Spend::default();
    for run in r.runs(&RunQuery { started_after: Some(since.minus(WEEK)), ..Default::default() })? {
        for p in plots.values().filter(|p| p.agent_id.is_some() && p.agent_id == run.agent_id) {
            let from = run.started_at.max(p.opened_at);
            let to = run.ended_at.unwrap_or(run.last_seen_at).min(p.expires_at);
            let minutes = (to.unix_ms() - from.unix_ms()) / 60_000;
            if minutes > 0 && to > since {
                out.minutes += minutes;
                let drop = to.plus(DAY);
                out.next_drop_at = Some(out.next_drop_at.map_or(drop, |d| d.min(drop)));
            }
        }
    }
    Ok(out)
}

/// The open plots holding the yard's slot: opened, or their agent seen, in the last two hours.
pub fn active(r: &dyn Reader, plots: &BTreeMap<String, Plot>, now: Ts) -> Result<Vec<Plot>> {
    let mut out = Vec::new();
    for p in plots.values().filter(|p| p.state == PlotState::Open) {
        let seen = match &p.agent_id {
            Some(a) => r.run_by_agent(a)?.map(|run| run.last_seen_at),
            None => None,
        };
        if p.opened_at.max(seen.unwrap_or(p.opened_at)) >= now.minus(ACTIVE) {
            out.push(p.clone());
        }
    }
    Ok(out)
}

/// Refused when the yard spent its share of the day: checked at every heavy run on a yard branch, not only at open.
pub fn within_budget(r: &dyn Reader, now: Ts) -> Result<()> {
    refuse_over(&spent(r, now)?)
}

fn refuse_over(spend: &Spend) -> Result<()> {
    if !spend.over() {
        return Ok(());
    }
    let again = spend.next_drop_at.map(|t| format!(" after {t}")).unwrap_or_default();
    Err(Error::refused(format!(
        "the yard used {} of its {BUDGET_MINUTES} builder-minutes in the last day: try again{again}",
        spend.minutes
    )))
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
    let busy = active(&*tx, &all, ctx.now)?;
    if busy.len() as u32 >= SLOTS {
        return Err(Error::refused(format!(
            "the yard holds {SLOTS} working builder at a time and {} works there now ({}): try again when it closes \
             or rests for two hours",
            busy[0].by, busy[0].branch
        )));
    }
    refuse_over(&spent_of(&*tx, &all, ctx.now)?)?;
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
    let caller = super::names::caller_agent(&*tx, ctx)?.and_then(|run| run.agent_id);
    let its_agent = caller.is_some() && caller == p.agent_id;
    if !its_agent && !ctx.is_human() {
        return Err(Error::refused(format!("only {} (its agent) or the owner closes {id}", p.by)));
    }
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
