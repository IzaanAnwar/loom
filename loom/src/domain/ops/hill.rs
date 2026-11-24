//! A hill per epic (CER-493), from facts, never typed (Shape Up's hill chart). Each child sits on the hill by its
//! stage: planned 0, building without a PR 25, in a PR 50 (the top: what it is is known), merged 75, shipped 100;
//! an open decision on it holds it at most at 40 (still figuring it out). The epic sits at the mean of its children,
//! so an epic with 25 of 26 children shipped is far downhill. An epic that has begun and is on now, whose dot hasn't
//! moved for `hill.stuck_after`, is stuck; one that hasn't started is never stuck. The truth check keeps each epic's
//! last position and since when in meta `hill.<epic>`.

use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, PrQuery, Reader, Tx, WorkQuery};

const KEY: &str = "hill.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hill {
    pub work_id: String,
    pub title: String,
    /// 0 (nothing known) to 50 (the top: everything known) to 100 (done).
    pub x: f64,
    pub unknowns: u32,
    pub resolved: u32,
    pub children: u32,
    pub merged: u32,
    pub shipped: u32,
    pub since: Option<Ts>,
    pub stuck: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Last {
    x: f64,
    since: Ts,
}

/// Where a child sits by its stage, held at 40 while a decision on it is open.
fn child_x(r: &dyn Reader, w: &Work) -> Result<f64> {
    let has_pr = || -> Result<bool> { Ok(!r.prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })?.is_empty()) };
    let x: f64 = match w.stage {
        s if s.is_shipped() => 100.0,
        Stage::Merged | Stage::OnQa | Stage::QaVerified => 75.0,
        Stage::InPr => 50.0,
        Stage::Building if has_pr()? => 50.0,
        Stage::Building => 25.0,
        _ => 0.0,
    };
    let q = DecisionQuery { work_id: Some(w.id.clone()), states: vec![DecisionState::Open], ..Default::default() };
    let open = r.decisions(&q)?.iter().any(|d| !d.waits_on_review());
    Ok(if open { x.min(40.0) } else { x })
}

/// The position of one epic: the mean of its children's.
pub fn position(r: &dyn Reader, epic: &Work) -> Result<Hill> {
    let kids: Vec<Work> = r
        .works(&WorkQuery { parent_id: Some(epic.id.clone()), ..Default::default() })?
        .into_iter()
        .filter(|w| w.stage != Stage::Cancelled)
        .collect();
    let (mut sum, mut merged, mut shipped, mut resolved, mut unknowns) = (0.0, 0u32, 0u32, 0u32, 0u32);
    for w in &kids {
        let x = child_x(r, w)?;
        sum += x;
        unknowns += 1;
        resolved += u32::from(x >= 50.0);
        merged += u32::from(w.stage >= Stage::Merged && w.stage != Stage::Cancelled);
        shipped += u32::from(w.stage.is_shipped());
    }
    let children = kids.len() as u32;
    let x = if children == 0 { 0.0 } else { sum / f64::from(children) };
    let q = DecisionQuery { work_id: Some(epic.id.clone()), states: vec![DecisionState::Open], ..Default::default() };
    let x = if r.decisions(&q)?.iter().any(|d| !d.waits_on_review()) { x.min(49.0) } else { x };
    Ok(Hill {
        work_id: epic.id.clone(),
        title: epic.title.clone(),
        x: (x * 10.0).round() / 10.0,
        unknowns,
        resolved,
        children,
        merged,
        shipped,
        since: None,
        stuck: false,
    })
}

fn epics(r: &dyn Reader) -> Result<Vec<Work>> {
    let all = r.works(&WorkQuery::default())?;
    let parents: std::collections::BTreeSet<String> = all.iter().filter_map(|w| w.parent_id.clone()).collect();
    Ok(all.into_iter().filter(|w| parents.contains(&w.id) && !w.stage.is_terminal()).collect())
}

/// Every open epic's hill, with since when it sits where it is and whether that is stuck.
pub fn all(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Hill>> {
    let after = super::settings::duration(r, ctx.cfg, "hill.stuck_after")?;
    let mut out = Vec::new();
    for e in epics(r)? {
        let mut h = position(r, &e)?;
        let last: Option<Last> = r.meta(&format!("{KEY}{}", e.id))?.and_then(|v| serde_json::from_str(&v).ok());
        let begun = h.x > 0.0 && e.horizon == Horizon::Now;
        if let Some(l) = last.filter(|l| (l.x - h.x).abs() < 0.05) {
            h.since = Some(l.since);
            h.stuck = begun && h.x < 100.0 && ctx.now.secs_since(l.since) >= after.as_secs() as i64;
        }
        out.push(h);
    }
    out.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.work_id.cmp(&b.work_id)));
    Ok(out)
}

/// Keeps each epic's last position and since when (run by the truth check).
pub fn remember(tx: &mut dyn Tx, now: Ts) -> Result<()> {
    for e in epics(&*tx)? {
        let h = position(&*tx, &e)?;
        let key = format!("{KEY}{}", e.id);
        let last: Option<Last> = tx.meta(&key)?.and_then(|v| serde_json::from_str(&v).ok());
        if last.is_none_or(|l| (l.x - h.x).abs() >= 0.05) {
            tx.set_meta(&key, &serde_json::to_string(&Last { x: h.x, since: now })?)?;
        }
    }
    Ok(())
}
