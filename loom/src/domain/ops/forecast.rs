//! CER-589: planning from measured flow. Weekly throughput, cycle times and aging work come from the stage rollups
//! (`stage_fact`, `stage_change`); "when will N items be done" is a Monte Carlo over the measured daily throughput,
//! with a warning when the recent work no longer looks like the history it samples. DORA's five come from the same
//! facts and the release record. Nothing here is typed in; every number links back to the items behind it.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;

use super::Ctx;
use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{PrQuery, Reader, StageFact};

const DAY: i64 = 86_400;
const WEEK: Duration = Duration::from_secs(7 * 86_400);
/// Simulated futures per forecast: enough for steady 50th and 85th percentiles.
pub const RUNS: usize = 2_000;

/// splitmix64: deterministic, so a forecast is the same on every read of the same facts.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn pct(sorted: &[u64], q: f64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let i = ((sorted.len() as f64 * q).ceil() as usize).saturating_sub(1).min(sorted.len() - 1);
    Some(sorted[i])
}

/// Days until `remaining` items are done, at the 50th and 85th percentile, drawing each future day's throughput from
/// `daily` (items finished per past day, zeros included). None without history or with nothing ever finished.
pub fn monte_carlo(daily: &[u32], remaining: u32, runs: usize, seed: u64) -> Option<(u64, u64)> {
    if daily.is_empty() || daily.iter().all(|d| *d == 0) || remaining == 0 {
        return (remaining == 0).then_some((0, 0));
    }
    let mut rng = Rng(seed);
    let mut days: Vec<u64> = Vec::with_capacity(runs);
    for _ in 0..runs {
        let (mut done, mut d) = (0u32, 0u64);
        while done < remaining && d < 3650 {
            done += daily[(rng.next() % daily.len() as u64) as usize];
            d += 1;
        }
        days.push(d);
    }
    days.sort_unstable();
    Some((pct(&days, 0.5)?, pct(&days, 0.85)?))
}

/// Items that reached `stage` per day over the `days` days before `now`, oldest first (zeros included).
pub fn daily_throughput(facts: &[StageFact], stage: &str, now: Ts, days: u32) -> Vec<u32> {
    let mut out = vec![0u32; days as usize];
    for f in facts.iter().filter(|f| f.stage == stage) {
        let age = now.secs_since(f.first_at);
        if age >= 0 && age < days as i64 * DAY {
            let i = days as usize - 1 - (age / DAY) as usize;
            out[i] += 1;
        }
    }
    out
}

/// One week's counts: items that first merged, were QA verified and reached prod in it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WeekFlow {
    pub start: Ts,
    pub merged: Vec<String>,
    pub verified: Vec<String>,
    pub prod: Vec<String>,
}

/// One finished item: when it reached prod and how long from its first build to prod.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CyclePoint {
    pub id: String,
    pub title: String,
    pub at: Ts,
    pub hours: f64,
}

/// One open item, how long it has been on its way and in which stage.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Aging {
    pub id: String,
    pub title: String,
    pub stage: Stage,
    pub hours: f64,
    /// Older than the 85th percentile of how long finished items took.
    pub old: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Dora {
    /// Prod releases per week, over the window.
    pub deploys_per_week: f64,
    /// Median hours from merge to prod.
    pub lead_time_hours: Option<f64>,
    /// Share of prod releases followed by a revert PR of something they shipped.
    pub change_failure_rate: Option<f64>,
    /// Median hours from a failed prod deploy to the next passing one; none recorded yet.
    pub recovery_hours: Option<f64>,
    /// Share of merged PRs that are reverts or fix a revert.
    pub rework_rate: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Forecast {
    pub remaining: u32,
    pub p50_days: Option<u64>,
    pub p85_days: Option<u64>,
    pub p50_date: Option<Ts>,
    pub p85_date: Option<Ts>,
    /// The recent work no longer looks like the history the forecast samples.
    pub mix_shift: Option<String>,
}

/// Tokens an item cost over every run on it: those that finished it and those that failed or were abandoned.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemCost {
    pub id: String,
    pub title: String,
    pub tokens: u64,
    pub failed_tokens: u64,
    pub runs: u32,
    pub failed_runs: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Flow {
    pub weeks: Vec<WeekFlow>,
    pub cycle: Vec<CyclePoint>,
    pub cycle_p50_hours: Option<f64>,
    pub cycle_p85_hours: Option<f64>,
    pub aging: Vec<Aging>,
    pub forecast: Forecast,
    pub dora: Dora,
    /// The costliest items of the window, failed attempts counted apart.
    pub cost: Vec<ItemCost>,
}

/// How long each finished item took, first build (or PR, or merge) to prod, for items that reached prod after `since`.
pub fn cycle_points(facts: &[StageFact], titles: &BTreeMap<String, String>, since: Ts) -> Vec<CyclePoint> {
    let mut by: BTreeMap<&str, BTreeMap<&str, Ts>> = BTreeMap::new();
    for f in facts {
        by.entry(f.work_id.as_str()).or_default().insert(f.stage.as_str(), f.first_at);
    }
    let mut out = Vec::new();
    for (id, stages) in by {
        let Some(prod) = stages.get("in_prod").copied().filter(|t| *t >= since) else { continue };
        let Some(start) = ["building", "in_pr", "merged"].iter().find_map(|s| stages.get(s).copied()) else { continue };
        let hours = prod.secs_since(start).max(0) as f64 / 3600.0;
        out.push(CyclePoint {
            id: id.to_string(),
            title: titles.get(id).cloned().unwrap_or_default(),
            at: prod,
            hours,
        });
    }
    out.sort_by_key(|p| p.at);
    out
}

fn percentile_hours(points: &[CyclePoint], q: f64) -> Option<f64> {
    let mut h: Vec<u64> = points.iter().map(|p| (p.hours * 60.0) as u64).collect();
    h.sort_unstable();
    pct(&h, q).map(|m| m as f64 / 60.0)
}

/// The open items in flight and their age since their first build; old past the 85th percentile of cycle time.
pub fn aging(works: &[Work], facts: &[StageFact], now: Ts, p85: Option<f64>) -> Vec<Aging> {
    let started: BTreeMap<&str, Ts> =
        facts.iter().filter(|f| matches!(f.stage.as_str(), "building" | "in_pr")).fold(BTreeMap::new(), |mut m, f| {
            let e = m.entry(f.work_id.as_str()).or_insert(f.first_at);
            if f.first_at < *e {
                *e = f.first_at;
            }
            m
        });
    // The stage each item reached last, by the stage facts (the work row's stage where none is recorded).
    let mut last: BTreeMap<&str, (Ts, &str)> = BTreeMap::new();
    for f in facts {
        let e = last.entry(f.work_id.as_str()).or_insert((f.last_at, f.stage.as_str()));
        if f.last_at > e.0 {
            *e = (f.last_at, f.stage.as_str());
        }
    }
    let mut out: Vec<Aging> = works
        .iter()
        .filter_map(|w| {
            let stage = last.get(w.id.as_str()).and_then(|(_, s)| s.parse::<Stage>().ok()).unwrap_or(w.stage);
            if !matches!(stage, Stage::Building | Stage::InPr | Stage::Merged | Stage::OnQa | Stage::QaVerified) {
                return None;
            }
            let since = started.get(w.id.as_str()).copied().or(w.stage_since)?;
            let hours = now.secs_since(since).max(0) as f64 / 3600.0;
            Some(Aging { id: w.id.clone(), title: w.title.clone(), stage, hours, old: p85.is_some_and(|p| hours > p) })
        })
        .collect();
    out.sort_by(|a, b| b.hours.total_cmp(&a.hours));
    out
}

/// A warning when the last four weeks' cycle times sit far from the eight weeks before them: the forecast samples a
/// past that no longer describes the work (agents change the mix of work).
pub fn mix_shift(points: &[CyclePoint], now: Ts) -> Option<String> {
    let recent: Vec<CyclePoint> = points.iter().filter(|p| p.at >= now.minus(WEEK * 4)).cloned().collect();
    let before: Vec<CyclePoint> =
        points.iter().filter(|p| p.at < now.minus(WEEK * 4) && p.at >= now.minus(WEEK * 12)).cloned().collect();
    if recent.len() < 3 || before.len() < 3 {
        return None;
    }
    let (r, b) = (percentile_hours(&recent, 0.5)?, percentile_hours(&before, 0.5)?);
    let ratio = if b > 0.0 { r / b } else { return None };
    (!(0.5..=2.0).contains(&ratio)).then(|| {
        format!(
            "the last 4 weeks' items took {:.0}% {} than the 8 weeks before: the forecast's history may not fit this work",
            ((ratio - 1.0).abs() * 100.0).round(),
            if ratio > 1.0 { "longer" } else { "less time" }
        )
    })
}

/// Flow over the last `weeks` weeks, and a forecast for the open items on now.
pub fn flow(r: &dyn Reader, ctx: &Ctx, weeks: u32) -> Result<Flow> {
    let now = ctx.now;
    let since = now.minus(WEEK * weeks);
    let facts = r.stage_facts(None)?;
    let works = r.works(&crate::store::WorkQuery::default())?;
    let titles: BTreeMap<String, String> = works.iter().map(|w| (w.id.clone(), w.title.clone())).collect();
    let starts: Vec<Ts> = super::progress::week_starts(now, weeks);
    let mut out_weeks: Vec<WeekFlow> =
        starts.iter().map(|s| WeekFlow { start: *s, merged: vec![], verified: vec![], prod: vec![] }).collect();
    for f in &facts {
        let Some(i) = starts.iter().rposition(|s| f.first_at >= *s) else { continue };
        let w = &mut out_weeks[i];
        match f.stage.as_str() {
            "merged" => w.merged.push(f.work_id.clone()),
            "qa_verified" => w.verified.push(f.work_id.clone()),
            "in_prod" => w.prod.push(f.work_id.clone()),
            _ => {}
        }
    }
    let cycle = cycle_points(&facts, &titles, since);
    let (p50, p85) = (percentile_hours(&cycle, 0.5), percentile_hours(&cycle, 0.85));
    let aging = aging(&works, &facts, now, p85);
    let remaining = works
        .iter()
        .filter(|w| w.horizon == Horizon::Now && !matches!(w.stage, Stage::InProd | Stage::Cancelled))
        .count() as u32;
    let daily = daily_throughput(&facts, "in_prod", now, (weeks * 7).max(14));
    let sim = monte_carlo(&daily, remaining, RUNS, 0x5eed);
    let date = |d: u64| now.plus(Duration::from_secs(d * DAY as u64));
    let forecast = Forecast {
        remaining,
        p50_days: sim.map(|s| s.0),
        p85_days: sim.map(|s| s.1),
        p50_date: sim.map(|s| date(s.0)),
        p85_date: sim.map(|s| date(s.1)),
        mix_shift: mix_shift(&cycle, now),
    };
    let dora = dora(r, &facts, since, now, weeks)?;
    let cost = cost(r, &titles, since)?;
    Ok(Flow { weeks: out_weeks, cycle, cycle_p50_hours: p50, cycle_p85_hours: p85, aging, forecast, dora, cost })
}

/// CER-589: cost per outcome, failed attempts included: each item's tokens over its runs started in the window.
fn cost(r: &dyn Reader, titles: &BTreeMap<String, String>, since: Ts) -> Result<Vec<ItemCost>> {
    let runs = r.runs(&crate::store::RunQuery {
        started_after: Some(since),
        states: ExecState::ALL.to_vec(),
        ..Default::default()
    })?;
    let mut by: BTreeMap<String, ItemCost> = BTreeMap::new();
    for run in runs {
        let Some(w) = run.work_id.clone() else { continue };
        let tokens = (run.tokens_in + run.tokens_out) as u64;
        let failed = matches!(
            run.exec_state,
            ExecState::Failed | ExecState::Lost | ExecState::Killed | ExecState::Interrupted | ExecState::Stalled
        );
        let c = by.entry(w.clone()).or_insert_with(|| ItemCost {
            title: titles.get(&w).cloned().unwrap_or_default(),
            id: w,
            tokens: 0,
            failed_tokens: 0,
            runs: 0,
            failed_runs: 0,
        });
        c.tokens += tokens;
        c.runs += 1;
        if failed {
            c.failed_tokens += tokens;
            c.failed_runs += 1;
        }
    }
    let mut out: Vec<ItemCost> = by.into_values().filter(|c| c.tokens > 0).collect();
    out.sort_by(|a, b| b.tokens.cmp(&a.tokens));
    out.truncate(20);
    Ok(out)
}

fn dora(r: &dyn Reader, facts: &[StageFact], since: Ts, now: Ts, weeks: u32) -> Result<Dora> {
    let releases: Vec<Release> =
        r.releases()?.into_iter().filter(|x| x.recorded_at >= since && x.merged_into.is_none()).collect();
    let mut leads: Vec<u64> = Vec::new();
    let mut by: BTreeMap<&str, (Option<Ts>, Option<Ts>)> = BTreeMap::new();
    for f in facts {
        let e = by.entry(f.work_id.as_str()).or_default();
        match f.stage.as_str() {
            "merged" => e.0 = Some(f.first_at),
            "in_prod" => e.1 = Some(f.first_at),
            _ => {}
        }
    }
    for (m, p) in by.values().filter_map(|(m, p)| m.zip(*p)) {
        if p >= since && p <= now {
            leads.push(p.secs_since(m).max(0) as u64 / 60);
        }
    }
    leads.sort_unstable();
    let merged = r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?;
    let recent: Vec<&Pr> = merged.iter().filter(|p| p.merged_at.is_some_and(|t| t >= since)).collect();
    let revert = |p: &Pr| {
        p.title.as_deref().is_some_and(|t| t.to_lowercase().starts_with("revert"))
            || p.branch.as_deref().is_some_and(|b| b.starts_with("revert-"))
    };
    let reverts = recent.iter().filter(|p| revert(p)).count();
    let shipped_reverts = releases
        .iter()
        .filter(|rel| {
            rel.work_ids.iter().any(|w| recent.iter().any(|p| revert(p) && p.work_id.as_deref() == Some(w.as_str())))
        })
        .count();
    Ok(Dora {
        deploys_per_week: releases.len() as f64 / weeks.max(1) as f64,
        lead_time_hours: pct(&leads, 0.5).map(|m| m as f64 / 60.0),
        change_failure_rate: (!releases.is_empty()).then(|| shipped_reverts as f64 / releases.len() as f64),
        recovery_hours: None,
        rework_rate: (!recent.is_empty()).then(|| reverts as f64 / recent.len() as f64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_throughput_forecasts_exactly_and_nothing_finished_forecasts_nothing() {
        assert_eq!(monte_carlo(&[1, 1, 1], 10, 500, 1), Some((10, 10)));
        assert_eq!(monte_carlo(&[0, 0], 5, 500, 1), None);
        assert_eq!(monte_carlo(&[2], 0, 500, 1), Some((0, 0)));
    }

    // CER-589: against a reference simulation written apart from it (another generator, exact sums), the 50th and
    // 85th percentile days agree within a day.
    #[test]
    fn the_forecast_matches_a_reference_simulation_within_a_day() {
        let daily = [0, 0, 1, 2, 0, 3, 1, 0, 1, 2, 0, 0, 4, 1];
        let (p50, p85) = monte_carlo(&daily, 25, RUNS, 42).unwrap();
        // Reference: a linear congruential generator and 20,000 runs.
        let mut x: u64 = 12345;
        let mut days = Vec::new();
        for _ in 0..20_000 {
            let (mut done, mut d) = (0, 0u64);
            while done < 25 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                done += daily[((x >> 33) % daily.len() as u64) as usize];
                d += 1;
            }
            days.push(d);
        }
        days.sort_unstable();
        let (r50, r85) = (days[days.len() / 2], days[(days.len() as f64 * 0.85) as usize]);
        assert!(p50.abs_diff(r50) <= 1, "p50 {p50} vs reference {r50}");
        assert!(p85.abs_diff(r85) <= 1, "p85 {p85} vs reference {r85}");
    }
}
