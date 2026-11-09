//! One read of what sessions share (CER-200): file overlaps, topics, reservations, processes and the builder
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
    pub processes: Vec<ProcessView>,
    pub queue: Vec<Waiting>,
    /// Builders live against the limit.
    /// Builders live in the shared pool against its limit; `pools` are the other accounts'.
    pub builders: u32,
    pub builders_limit: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<PoolLoad>,
    pub typical_builder_secs: Option<u64>,
    /// CER-232: who holds the shared QA slot, and for which PR when it is lent.
    pub qa: Option<super::lock::QaSlot>,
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
    Ok(Coord {
        pools,
        at: ctx.now,
        overlaps: super::overlap::find(r, ctx)?,
        topics: holds(r, ctx, &[HoldKind::Topic])?,
        reservations: holds(r, ctx, &[HoldKind::Migration, HoldKind::Port])?,
        processes,
        queue: super::queue::view(r, ctx)?,
        builders: live.len() as u32,
        builders_limit: super::capacity::builders_limit(r, ctx.cfg)?,
        typical_builder_secs: super::queue::typical(r, ctx.now)?,
        qa: super::lock::qa_slot(r, ctx.cfg, ctx.now)?,
    })
}
