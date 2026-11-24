//! A hill per epic (CER-493), from facts, never typed (Shape Up's hill chart). Uphill is figuring it out: the share
//! of the epic's unknowns resolved, where each child is an unknown until it has a PR or has shipped, and each
//! decision on the epic or a child until it is answered. Downhill is making it happen: the share of the children
//! merged (half) and shipped (whole). A dot that hasn't moved for `hill.stuck_after` is stuck; the truth check keeps
//! each epic's last position and since when in meta `hill.<epic>`.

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

/// The position of one epic from its children and decisions.
pub fn position(r: &dyn Reader, epic: &Work) -> Result<Hill> {
    let kids: Vec<Work> = r
        .works(&WorkQuery { parent_id: Some(epic.id.clone()), ..Default::default() })?
        .into_iter()
        .filter(|w| w.stage != Stage::Cancelled)
        .collect();
    let (mut unknowns, mut resolved, mut merged, mut shipped) = (0u32, 0u32, 0u32, 0u32);
    for w in &kids {
        unknowns += 1;
        let has_pr = !r.prs(&PrQuery { work_id: Some(w.id.clone()), ..Default::default() })?.is_empty();
        if has_pr || w.stage >= Stage::InPr {
            resolved += 1;
        }
        if w.stage >= Stage::Merged {
            merged += 1;
        }
        if w.stage.is_shipped() {
            shipped += 1;
        }
    }
    for id in kids.iter().map(|w| w.id.clone()).chain([epic.id.clone()]) {
        let q = DecisionQuery { work_id: Some(id), ..Default::default() };
        for d in r.decisions(&q)? {
            unknowns += 1;
            if d.state != DecisionState::Open {
                resolved += 1;
            }
        }
    }
    let children = kids.len() as u32;
    let x = if unknowns > 0 && resolved < unknowns {
        50.0 * f64::from(resolved) / f64::from(unknowns)
    } else if children == 0 {
        50.0
    } else {
        50.0 + 50.0 * (f64::from(merged) + f64::from(shipped)) / (2.0 * f64::from(children))
    };
    let x = (x * 10.0).round() / 10.0;
    Ok(Hill {
        work_id: epic.id.clone(),
        title: epic.title.clone(),
        x,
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
        if let Some(l) = last.filter(|l| (l.x - h.x).abs() < 0.05) {
            h.since = Some(l.since);
            h.stuck = h.x < 100.0 && ctx.now.secs_since(l.since) >= after.as_secs() as i64;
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
