//! The flow metrics, each defined once. The Overview, Progress, Insights and Home's Today count with these, so
//! "shipped" and "merged" are one number for one window wherever they are shown.
//!
//! - **Shipped**: items that first reached prod (stage `in_prod`).
//! - **Verified**: items that first reached QA verified.
//! - **Done**: items that first reached QA verified or prod, whichever came first.
//! - **Started**: items that first started building.
//! - **Merged**: merged PRs by GitHub's merge time, promotions (one shared branch into another) left out.
//!
//! An item counts at its first arrival, and not at all when that arrival came straight from planned: a move
//! from the backlog to done is a clean-up (an imported item closed long after), not delivered work.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::insights::is_promotion;
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{PrQuery, Reader};

/// Each item's stage changes, oldest first: (when, from, to).
pub type Changes = BTreeMap<String, Vec<(Ts, Stage, Stage)>>;

pub fn stage_changes<'a>(events: impl IntoIterator<Item = &'a Event>) -> Changes {
    let mut out: Changes = BTreeMap::new();
    for e in events.into_iter().filter(|e| e.kind == ty::WORK_STAGE_CHANGED) {
        let stage = |k: &str| e.data.get(k).and_then(Value::as_str).and_then(|s| s.parse::<Stage>().ok());
        if let (Some(w), Some(from), Some(to)) = (e.work_id.clone(), stage("from"), stage("to")) {
            out.entry(w).or_default().push((e.ts, from, to));
        }
    }
    for v in out.values_mut() {
        v.sort_by_key(|(t, _, _)| *t);
    }
    out
}

/// The first time each item reached one of `to`, unless it came straight from planned.
pub fn first_reached(changes: &Changes, to: &[Stage]) -> BTreeMap<String, Ts> {
    changes
        .iter()
        .filter_map(|(w, v)| {
            let (t, from, _) = v.iter().find(|(_, _, s)| to.contains(s))?;
            (*from != Stage::Planned || to.contains(&Stage::Building)).then(|| (w.clone(), *t))
        })
        .collect()
}

pub fn shipped(changes: &Changes) -> BTreeMap<String, Ts> {
    first_reached(changes, &[Stage::InProd])
}

pub fn verified(changes: &Changes) -> BTreeMap<String, Ts> {
    first_reached(changes, &[Stage::QaVerified])
}

pub fn done(changes: &Changes) -> BTreeMap<String, Ts> {
    first_reached(changes, &[Stage::QaVerified, Stage::InProd])
}

pub fn started(changes: &Changes) -> BTreeMap<String, Ts> {
    first_reached(changes, &[Stage::Building])
}

/// Merged PRs that count, with their merge time.
pub fn merged<'a>(prs: impl IntoIterator<Item = &'a Pr>) -> impl Iterator<Item = (&'a Pr, Ts)> {
    prs.into_iter().filter(|p| p.state == PrState::Merged && !is_promotion(p)).filter_map(|p| Some((p, p.merged_at?)))
}

/// How many of the times fall in `[since, until)`.
pub fn count_in<'a>(times: impl IntoIterator<Item = &'a Ts>, since: Ts, until: Ts) -> u32 {
    times.into_iter().filter(|t| **t >= since && **t < until).count() as u32
}

/// Every metric over one window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counts {
    pub shipped: u32,
    pub verified: u32,
    /// Verified or shipped.
    pub done: u32,
    pub started: u32,
    pub merged: u32,
    /// Prod releases recorded.
    pub released: u32,
}

/// Every item's stage changes, read as four columns (CER-574) instead of whole events: the same `Changes` as
/// `stage_changes` over the events.
pub fn read_changes(r: &dyn Reader) -> Result<Changes> {
    changes_of(r.stage_changes(None)?)
}

/// The given items' stage changes only: each item's own history through its index, not the whole log's.
pub fn read_changes_for(r: &dyn Reader, ids: &[String]) -> Result<Changes> {
    let mut rows = Vec::new();
    for id in ids {
        rows.extend(r.stage_changes(Some(id))?);
    }
    changes_of(rows)
}

fn changes_of(rows: Vec<(String, Ts, String, String)>) -> Result<Changes> {
    let mut out: Changes = BTreeMap::new();
    for (w, t, from, to) in rows {
        if let (Ok(from), Ok(to)) = (from.parse::<Stage>(), to.parse::<Stage>()) {
            out.entry(w).or_default().push((t, from, to));
        }
    }
    for v in out.values_mut() {
        v.sort_by_key(|(t, _, _)| *t);
    }
    Ok(out)
}

/// The counts in `[since, until)`, from every record (an item's first arrival may be long before the window).
pub fn counts(r: &dyn Reader, changes: &Changes, since: Ts, until: Ts) -> Result<Counts> {
    let prs = r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?;
    let releases = r.releases()?;
    Ok(Counts {
        shipped: count_in(shipped(changes).values(), since, until),
        verified: count_in(verified(changes).values(), since, until),
        done: count_in(done(changes).values(), since, until),
        started: count_in(started(changes).values(), since, until),
        merged: count_in(merged(&prs).map(|(_, m)| m).collect::<Vec<_>>().iter(), since, until),
        released: count_in(releases.iter().map(|r| &r.recorded_at), since, until),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(seq: i64, work: &str, at: &str, from: &str, to: &str) -> Event {
        Event {
            seq,
            id: format!("e{seq}"),
            ts: at.parse().unwrap(),
            kind: ty::WORK_STAGE_CHANGED.into(),
            actor_id: "a".into(),
            session_id: None,
            run_id: None,
            work_id: Some(work.into()),
            decision_id: None,
            subject: None,
            outcome: None,
            data: serde_json::json!({"from": from, "to": to}),
            source: Source::Cli,
            notify: false,
            to_session: None,
            delivered_at: None,
            dedupe: None,
        }
    }

    #[test]
    fn an_item_ships_once_however_often_it_moves() {
        let events = [
            change(1, "CER-1", "2026-11-02T10:00:00Z", "merged", "in_prod"),
            change(2, "CER-1", "2026-11-03T10:00:00Z", "in_prod", "in_pr"),
            change(3, "CER-1", "2026-11-04T10:00:00Z", "merged", "in_prod"),
            change(4, "CER-2", "2026-11-05T10:00:00Z", "qa_verified", "in_prod"),
            change(5, "CER-3", "2026-11-05T10:00:00Z", "planned", "in_prod"),
        ];
        let c = stage_changes(&events);
        let s = shipped(&c);
        assert_eq!(s.len(), 2, "CER-3 went straight from planned: a clean-up");
        assert_eq!(s["CER-1"].to_string(), "2026-11-02T10:00:00.000Z");
        let since: Ts = "2026-11-03T00:00:00Z".parse().unwrap();
        assert_eq!(count_in(s.values(), since, "2026-11-09T00:00:00Z".parse().unwrap()), 1);
    }
}
