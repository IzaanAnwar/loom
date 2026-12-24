//! Memory lane: a plaque for each retired resident, from its real record only (its runs, the PRs merged on the item
//! it worked on while and after it ran, the items done, its dates). A plaque never says more than the record.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::view::{LetterView, PlaqueView};
use crate::clock::Ts;
use crate::domain::model::{PrState, Resident, Run, WorkState};
use crate::domain::ops::resident::{self, Life};
use crate::domain::ops::{Ctx, msg};
use crate::error::Result;
use crate::store::{PrQuery, Reader};

/// Residents looked at for new plaques, newest first.
const LOOK_BACK: usize = 400;
/// Plaques the lane shows.
pub const SHOWN: usize = 200;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunLine {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    pub started: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Merged {
    pub url: String,
    pub title: String,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub id: String,
    pub title: String,
    pub at: Ts,
}

/// `town.plaque`: the plaque and the record behind it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaqueDetail {
    #[serde(flatten)]
    pub plaque: PlaqueView,
    pub runs: Vec<RunLine>,
    pub merged: Vec<Merged>,
    pub done: Vec<Done>,
    pub letters: Vec<LetterView>,
}

/// The record of a resident's runs.
fn record(r: &dyn Reader, res: &Resident) -> Result<(Vec<RunLine>, Vec<Merged>, Vec<Done>)> {
    let runs: Vec<Run> = match &res.agent_id {
        Some(a) => r.run_by_agent(a)?.into_iter().collect(),
        None => Vec::new(),
    };
    let (mut merged, mut done) = (Vec::new(), Vec::new());
    for run in &runs {
        let Some(work) = run.work_id.as_deref() else { continue };
        let q = PrQuery { states: vec![PrState::Merged], work_id: Some(work.to_string()), ..Default::default() };
        for pr in r.prs(&q)? {
            if let Some(at) = pr.merged_at.filter(|at| *at >= run.started_at) {
                merged.push(Merged { url: pr.url.clone(), title: pr.title.clone().unwrap_or_default(), at });
            }
        }
        if let Some(w) = r.work(work)?.filter(|w| w.state == WorkState::Done) {
            done.push(Done { id: w.id.clone(), title: w.title.clone(), at: w.state_since.unwrap_or(w.created_at) });
        }
    }
    let lines = runs
        .iter()
        .map(|run| RunLine {
            id: run.id.clone(),
            work: run.work_id.clone(),
            started: run.started_at,
            ended: run.ended_at,
            outcome: run.end_reason.clone(),
        })
        .collect();
    Ok((lines, merged, done))
}

/// loom's line for a plaque: the item worked on and what merged, from the record.
fn built(r: &dyn Reader, runs: &[RunLine], merged: usize, done: usize) -> Result<String> {
    let mut parts = Vec::new();
    if let Some(w) = runs.iter().find_map(|x| x.work.as_deref()).map(|w| r.work(w)).transpose()?.flatten() {
        parts.push(format!("{} {}", w.id, w.title));
    }
    match merged {
        0 => {}
        1 => parts.push("1 PR merged".into()),
        n => parts.push(format!("{n} PRs merged")),
    }
    if done > 0 {
        parts.push(format!("{done} done"));
    }
    if parts.is_empty() {
        parts.push("worked here".into());
    }
    Ok(parts.join(" · "))
}

fn plaque_of(r: &dyn Reader, res: &Resident, retired: Ts) -> Result<PlaqueView> {
    let (runs, merged, done) = record(r, res)?;
    let of = msg::handle(r, &msg::Member::main(&res.session_id))?;
    Ok(PlaqueView {
        id: res.id.clone(),
        name: res.name.clone(),
        full_name: res.full_name.clone(),
        role: res.role.clone(),
        of: Some(of),
        from: res.born_at,
        to: retired,
        prs: merged.len() as u32,
        items: done.len() as u32,
        built: built(r, &runs, merged.len(), done.len())?,
    })
}

/// The newest plaques; a resident's plaque is read once, when it retires.
pub fn recent(
    r: &dyn Reader,
    ctx: &Ctx,
    cache: &mut BTreeMap<String, PlaqueView>,
) -> Result<BTreeMap<String, PlaqueView>> {
    let mut out = BTreeMap::new();
    for res in r.residents_newest(LOOK_BACK)? {
        if out.len() >= SHOWN {
            break;
        }
        if let Some(p) = cache.get(&res.id) {
            out.insert(res.id.clone(), p.clone());
            continue;
        }
        if let Life::Retired { at } = resident::life(r, &res, ctx.now)? {
            let p = plaque_of(r, &res, at)?;
            cache.insert(res.id.clone(), p.clone());
            out.insert(res.id.clone(), p);
        }
    }
    Ok(out)
}

/// `town.plaque {resident}`.
pub fn detail(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<PlaqueDetail> {
    let res = r.resident(id)?.ok_or_else(|| crate::error::Error::not_found("resident", id))?;
    let retired = match resident::life(r, &res, ctx.now)? {
        Life::Retired { at } => at,
        _ => return Err(crate::error::Error::usage(format!("{} has not retired: it has no plaque yet", res.name))),
    };
    let plaque = plaque_of(r, &res, retired)?;
    let (runs, merged, done) = record(r, &res)?;
    let mut probe = super::letters::Transcripts::default();
    let letters = super::letters::open(r, ctx, &mut probe)?.into_values().filter(|l| l.to == res.id).collect();
    Ok(PlaqueDetail { plaque, runs, merged, done, letters })
}
