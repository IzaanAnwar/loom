//! One read of what sessions share: file overlaps, topics, reservations, file holds, processes and the builder
//! queue, for `loom coord` and the board's Coordination page.

use serde::{Deserialize, Serialize};

use super::Ctx;
use super::overlap::Overlap;
use super::process::ProcessView;
use super::queue::Waiting;
use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{HoldQuery, Reader};

/// A live hold with who has it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HoldView {
    #[serde(flatten)]
    pub hold: Hold,
    pub holder: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Coord {
    pub at: Ts,
    pub overlaps: Vec<Overlap>,
    pub topics: Vec<HoldView>,
    pub reservations: Vec<HoldView>,
    /// Files reserved before edits (`file_claim`), every live session's, each droppable by its id.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<super::file_claim::held::FileHold>,
    pub processes: Vec<ProcessView>,
    pub queue: Vec<Waiting>,
    /// Builders live in the shared pool against its limit; `pools` are the other accounts'.
    pub builders: u32,
    /// None: no owner ceiling and no fresh measurement of the machine, so nothing limits them.
    pub builders_limit: Option<u32>,
    /// The pool holds no more: a new builder waits in the queue. loom decides; the apps show it.
    pub builders_full: bool,
    /// Heavy runs waiting for the machine (they hold no lock slot), each with the measurement that holds it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machine_waits: Vec<super::heavy::MachineWait>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<PoolLoad>,
    pub typical_builder_secs: Option<u64>,
    /// Who holds the shared QA slot, and for which PR when it is lent.
    pub qa: Option<super::lock::QaSlot>,
    /// Open Jira issues of teammates and other boards that touch a repo or area of work under way here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external: Vec<ExternalOverlap>,
}

/// An external Jira issue and the items under way here that share a repo or area with it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ExternalOverlap {
    pub issue: crate::jira::External,
    pub items: Vec<String>,
    /// The repos and areas in common.
    pub shared: Vec<String>,
}

/// Each open external issue whose repo or area labels match an item under way (building to on QA): teammates'
/// work shows here before either side opens a PR.
pub fn external(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<ExternalOverlap>> {
    let issues: Vec<crate::jira::External> = crate::jira::external(r)?.into_iter().filter(|e| e.open()).collect();
    if issues.is_empty() {
        return Ok(Vec::new());
    }
    let live: Vec<Work> = r
        .works(&crate::store::WorkQuery {
            states: vec![WorkState::InProgress, WorkState::InReview],
            ..Default::default()
        })?
        .into_iter()
        .filter(|w| !w.stage.is_terminal())
        .collect();
    let mut out = Vec::new();
    for e in issues {
        let labels: Vec<String> = e.labels.iter().map(|l| l.to_ascii_lowercase()).collect();
        let mut items = Vec::new();
        let mut shared = std::collections::BTreeSet::new();
        for w in &live {
            let repo = w.repo.as_deref().and_then(|n| ctx.cfg.gh.resolve(n)).map(|(k, _)| k);
            let mut hit = false;
            if let Some(k) = repo.filter(|k| e.repos.contains(k)) {
                shared.insert(k);
                hit = true;
            }
            for a in &w.areas {
                if labels.contains(&a.to_ascii_lowercase().replace(' ', "-")) {
                    shared.insert(a.clone());
                    hit = true;
                }
            }
            if hit {
                items.push(w.id.clone());
            }
        }
        if !items.is_empty() {
            out.push(ExternalOverlap { issue: e, items, shared: shared.into_iter().collect() });
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PoolLoad {
    pub name: String,
    pub builders: u32,
    pub limit: u32,
}

pub fn holds(r: &dyn Reader, ctx: &Ctx, kinds: &[HoldKind]) -> Result<Vec<HoldView>> {
    let q = HoldQuery { kinds: kinds.to_vec(), ..Default::default() };
    super::hold::live(r, ctx.now, &q)?
        .into_iter()
        .map(|h| Ok(HoldView { holder: super::hold::holder(r, &h)?, hold: h }))
        .collect()
}

pub fn view(r: &dyn Reader, ctx: &Ctx, processes: Vec<ProcessView>) -> Result<Coord> {
    use super::capacity::{Pool, live_in};
    let live = live_in(r, ctx.cfg, &Pool::Shared)?;
    let mut pools = Vec::new();
    for (name, p) in &super::capacity::settings(r)?.pools {
        let n = live_in(r, ctx.cfg, &Pool::Named(name.clone()))?.len() as u32;
        pools.push(PoolLoad { name: name.clone(), builders: n, limit: p.builders });
    }
    let builders_limit = Pool::Shared.limit(r, ctx)?;
    Ok(Coord {
        pools,
        at: ctx.now,
        overlaps: super::overlap::find(r, ctx)?,
        topics: holds(r, ctx, &[HoldKind::Topic])?,
        reservations: holds(r, ctx, &[HoldKind::Migration, HoldKind::Port])?,
        files: super::file_claim::held::live(r, ctx)?,
        processes,
        queue: super::queue::view(r, ctx)?,
        builders: live.len() as u32,
        builders_limit,
        builders_full: builders_limit.is_some_and(|max| super::capacity::at_limit(live.len() as u32, max)),
        machine_waits: super::heavy::machine_waiters(r, ctx.now)?,
        typical_builder_secs: super::queue::typical(r, ctx.now)?,
        qa: super::lock::qa_slot(r, ctx.cfg, ctx.now)?,
        external: external(r, ctx)?,
    })
}

/// A claim on a PR, an item or a branch, with the name of the session that holds it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HeldClaim {
    #[serde(flatten)]
    pub claim: Claim,
    pub session_name: String,
}

/// Every session's claims, each with who holds it, so the owner can free one a stopped session left.
pub fn held_claims(r: &dyn Reader) -> Result<Vec<HeldClaim>> {
    let mut out = Vec::new();
    for claim in r.claims(None)? {
        let session_name = super::msg::handle(r, &super::msg::Member::main(&claim.session_id))?;
        out.push(HeldClaim { claim, session_name });
    }
    Ok(out)
}
