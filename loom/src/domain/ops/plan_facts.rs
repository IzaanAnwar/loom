//! The facts a plan is checked and forecast against, read from loom: who the people are, the parent's
//! children, the work already running that a plan must not collide with (teammates' open PRs and their Jira
//! issues), what each person shipped where (decayed), what each carries now, and the builder slots. A PR counts as a
//! person's own work only when no loom run did it: the owner's login also carries agents' PRs.

use std::collections::{BTreeMap, BTreeSet};

use crate::clock::Ts;
use crate::config::Config;
use crate::domain::input::PlanFile;
use crate::domain::model::*;
use crate::domain::planning::{Facts, Running};
use crate::error::Result;
use crate::store::{PrQuery, Reader, RunQuery, WorkQuery};

/// History this old counts half, and half again per period (the LOOM-489 design review, Q1).
const HALF_LIFE_DAYS: f64 = 30.0;
/// An open PR with no activity for this long is parked, not queued work.
const QUEUED_WITHIN_DAYS: i64 = 14;

/// An open PR that is someone's queued work (14 of 17 counted PRs linked no item, some open since June):
/// not a draft, touched in the last two weeks, and linking an item still open and not yet verified or shipped.
fn queued_work(r: &dyn Reader, p: &Pr, now: Ts) -> Result<bool> {
    let touched = p.detail.updated_at.or(p.opened_at).unwrap_or(p.synced_at);
    if p.state != PrState::Open || now.secs_since(touched) > QUEUED_WITHIN_DAYS * 86_400 {
        return Ok(false);
    }
    for id in p.work_id.iter().chain(&p.also_work) {
        if r.work(id)?
            .is_some_and(|w| !w.stage.is_terminal() && !matches!(w.state, WorkState::Done | WorkState::Cancelled))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn facts(r: &dyn Reader, cfg: &Config, parent: &str, plan: &PlanFile, now: Ts) -> Result<Facts> {
    let people: Vec<String> =
        std::iter::once(cfg.me.id.clone()).chain(cfg.team.members.iter().map(|m| m.id.clone())).collect();
    let children: Vec<String> = r
        .works(&WorkQuery { parent_id: Some(parent.to_string()), ..Default::default() })?
        .into_iter()
        .filter(|w| w.stage != Stage::Cancelled)
        .map(|w| w.id)
        .collect();
    let agent_items: BTreeSet<String> = r
        .runs(&RunQuery::default())?
        .into_iter()
        .filter(|x| x.kind != RunKind::Session)
        .filter_map(|x| x.work_id)
        .collect();
    let mut history: BTreeMap<String, BTreeMap<String, f64>> = BTreeMap::new();
    let mut load: BTreeMap<String, f64> = BTreeMap::new();
    let mut running = Vec::new();
    let mut cycles: BTreeMap<String, Vec<f64>> = BTreeMap::new();
    for p in r.prs(&PrQuery::default())? {
        let Some(person) = super::people::pr_author(cfg, &p) else { continue };
        let by_agent = p.work_id.iter().chain(&p.also_work).any(|w| agent_items.contains(w));
        let open = matches!(p.state, PrState::Open | PrState::Draft);
        // A PR for one of the plan's own items is the plan being built, not a collision with it.
        let the_plans_own = p.work_id.iter().chain(&p.also_work).any(|w| children.contains(w) || w == parent);
        if open && queued_work(r, &p, now)? {
            *load.entry(person.clone()).or_default() += 1.0;
            if person != cfg.me.id && !the_plans_own {
                running.push(Running {
                    who: person.clone(),
                    what: super::proof::label(cfg, &p),
                    paths: p.detail.files.clone(),
                    areas: Vec::new(),
                });
            }
        }
        if p.state != PrState::Merged || by_agent {
            continue;
        }
        let Some(at) = p.merged_at else { continue };
        if let Some(opened) = p.opened_at {
            let days = (at.secs_since(opened) as f64 / 86_400.0 * 5.0 / 7.0).max(0.05);
            cycles.entry(person.clone()).or_default().push(days);
        }
        let age = (now.secs_since(at) as f64 / 86_400.0).max(0.0);
        let weight = 0.5f64.powf(age / HALF_LIFE_DAYS);
        let repo = cfg.gh.resolve(&p.repo).map(|(k, _)| k).unwrap_or_default();
        let h = history.entry(person).or_default();
        if !repo.is_empty() {
            *h.entry(repo.to_lowercase()).or_default() += weight;
        }
        for w in p.work_id.iter().chain(&p.also_work) {
            if let Some(item) = r.work(w)? {
                for a in item.areas {
                    *h.entry(a.to_lowercase()).or_default() += weight;
                }
            }
        }
    }
    for e in crate::jira::external(r)?.into_iter().filter(|e| e.open()) {
        if let Some(p) = &e.person {
            *load.entry(p.clone()).or_default() += 1.0;
        }
        running.push(Running {
            who: e.assignee.clone().unwrap_or_else(|| "unassigned".into()),
            what: e.key.clone(),
            paths: Vec::new(),
            areas: e.labels.clone(),
        });
    }
    let days_to_deadline = plan.plan.deadline.as_deref().and_then(|d| working_days_until(now, d));
    let repo = r.work(parent)?.and_then(|w| w.repo);
    let first_principles = super::principles::on(r, cfg, super::principles::FIRST_PRINCIPLES, repo.as_deref())?;
    let (pace, cycle_days) = measured_pace(&cycles);
    Ok(Facts {
        people,
        children,
        running,
        pace,
        cycle_days,
        history,
        load,
        review: None,
        builders: super::capacity::builders_at_once(r, cfg, now)?,
        days_to_deadline,
        first_principles,
        ..Default::default()
    })
}

/// Measurements a person needs before their own pace outweighs the team's (partial pooling).
const POOL_SAMPLES: f64 = 5.0;

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Each person's pace from their merged PRs' cycle times (opened to merged, working days) against the team's
/// median, pooled toward the team by how many they have: `(n·mine/team + k) / (n + k)`. Agents' PRs don't count.
fn measured_pace(cycles: &BTreeMap<String, Vec<f64>>) -> (BTreeMap<String, f64>, BTreeMap<String, f64>) {
    let mut all: Vec<f64> = cycles.values().flatten().copied().collect();
    if all.is_empty() {
        return (BTreeMap::new(), BTreeMap::new());
    }
    let team = median(&mut all).max(0.05);
    let mut pace = BTreeMap::new();
    let mut days = BTreeMap::new();
    for (who, v) in cycles {
        let mut v = v.clone();
        let n = v.len() as f64;
        let mine = median(&mut v);
        pace.insert(who.clone(), ((n * mine / team + POOL_SAMPLES) / (n + POOL_SAMPLES)).clamp(0.5, 3.0));
        days.insert(who.clone(), mine);
    }
    (pace, days)
}

/// Weekdays from `now` to the date `YYYY-MM-DD`.
fn working_days_until(now: Ts, date: &str) -> Option<f64> {
    let end: Ts = format!("{date}T00:00:00Z").parse().ok()?;
    let days = end.secs_since(now) / 86_400;
    let weekday0 = (now.unix_ms() / 86_400_000 + 3).rem_euclid(7);
    Some((0..days.max(0)).filter(|d| (weekday0 + d) % 7 < 5).count() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_days_skip_weekends() {
        let mon: Ts = "2026-11-23T09:00:00Z".parse().unwrap();
        assert_eq!(working_days_until(mon, "2026-11-30"), Some(5.0));
        assert_eq!(working_days_until(mon, "2026-11-20"), Some(0.0));
    }
}
