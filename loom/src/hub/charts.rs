//! CER-640: the hub's Insights by week, from the facts laptops send: what reached QA verified and prod (per person,
//! alphabetical), how long from first build to each, what waits on people and how long agents waited, stability next
//! to throughput, rework, and cost per card and per merged change before tokens per person. Never story points,
//! velocity or lines of code; people are listed alphabetically, never ranked. Shapes match `HubInsights` in
//! `web/src/lib/hub-types.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;

use super::board::{DECISION_ANSWERED, DECISION_ASKED, ITEM_STAGE};
use super::cards::{self, RED_AFTER_MERGE, SNAP_PERSON, SNAP_USAGE};
use super::insights::{FLAKE, MISTAKE, PR_MERGED, USAGE};
use super::model::Fact;
use crate::clock::Ts;
use crate::domain::model::Stage;
use crate::error::Result;
use crate::kpi::insights::week_of;
use crate::store::hub::HubStore;

const WEEK: Duration = Duration::from_secs(7 * 86_400);
const REASONS_MAX: usize = 50;
const CARDS_MAX: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PersonSeries {
    pub person: String,
    pub values: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Flow {
    pub verified: Vec<PersonSeries>,
    pub shipped: Vec<PersonSeries>,
    pub start_to_verified_h: Vec<Option<f64>>,
    pub start_to_prod_h: Vec<Option<f64>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Queue {
    pub person: String,
    pub decisions: u32,
    pub reviews: u32,
    pub oldest_secs: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Waits {
    pub queue: Vec<Queue>,
    pub agent_wait_h: Vec<f64>,
    pub agent_wait_h_by_person: Vec<PersonSeries>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Stability {
    pub merged: Vec<f64>,
    pub reverts: Vec<f64>,
    pub mistakes_escaped: Vec<f64>,
    pub flaky_tests: Vec<f64>,
    pub red_after_merge: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Reason {
    pub at: Ts,
    pub person: String,
    pub card: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Rework {
    pub review_rounds: Vec<Option<f64>>,
    pub reopened: Vec<f64>,
    pub rejected_rounds: Vec<f64>,
    pub reasons: Vec<Reason>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CardCost {
    pub card: String,
    pub title: String,
    pub tokens: i64,
    pub cost_usd: f64,
    pub merged: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelCost {
    pub model: String,
    pub tokens: i64,
    pub cost_usd: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Cost {
    pub per_card: Vec<CardCost>,
    pub per_merged_change_usd: Vec<Option<f64>>,
    pub tokens_by_person: Vec<PersonSeries>,
    pub cost_usd_by_person: Vec<PersonSeries>,
    pub models: Vec<ModelCost>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct HubInsights {
    pub at: Ts,
    pub weeks: Vec<Ts>,
    pub flow: Flow,
    pub waits: Waits,
    pub stability: Stability,
    pub rework: Rework,
    pub cost: Cost,
}

fn round(v: f64, places: i32) -> f64 {
    let m = 10f64.powi(places);
    (v * m).round() / m
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(round(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }, 1))
}

/// Weekly counts per person, every person on the hub (and in the facts) alphabetical, zeros included.
struct ByPerson<'a> {
    people: &'a BTreeSet<String>,
    weeks: usize,
    rows: BTreeMap<String, Vec<f64>>,
}

impl<'a> ByPerson<'a> {
    fn new(people: &'a BTreeSet<String>, weeks: usize) -> ByPerson<'a> {
        ByPerson { people, weeks, rows: BTreeMap::new() }
    }

    fn add(&mut self, person: &str, week: usize, v: f64) {
        self.rows.entry(person.to_string()).or_insert_with(|| vec![0.0; self.weeks])[week] += v;
    }

    fn series(self, places: i32) -> Vec<PersonSeries> {
        let mut all: BTreeSet<String> = self.people.clone();
        all.extend(self.rows.keys().cloned());
        all.into_iter()
            .map(|p| {
                let values = self.rows.get(&p).cloned().unwrap_or_else(|| vec![0.0; self.weeks]);
                PersonSeries { person: p, values: values.into_iter().map(|v| round(v, places)).collect() }
            })
            .collect()
    }
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// The hub's Insights for the `weeks` weeks up to `now` (this week last).
pub fn charts(db: &dyn HubStore, now: Ts, weeks: u32) -> Result<HubInsights> {
    let n = weeks.clamp(2, 52) as usize;
    let first = week_of(now).minus(WEEK * (n as u32 - 1));
    let starts: Vec<Ts> = (0..n).map(|i| first.plus(WEEK * i as u32)).collect();
    let week =
        |t: Ts| -> Option<usize> { (t >= first && t <= now).then(|| starts.iter().rposition(|s| t >= *s)).flatten() };
    let people: BTreeSet<String> = db.people()?.into_iter().map(|p| p.id).collect();
    let kinds = [ITEM_STAGE, PR_MERGED, MISTAKE, FLAKE, RED_AFTER_MERGE, DECISION_ASKED, DECISION_ANSWERED, USAGE];
    // Facts from before the window too: an item's first build or a question's ask may come before its week.
    let facts: Vec<Fact> =
        db.facts_since(&kinds, first.minus(WEEK * 26))?.into_iter().filter(|f| f.at <= now).collect();

    // Flow: when each item first got to each stage.
    let mut first_at: BTreeMap<(String, String), BTreeMap<Stage, Ts>> = BTreeMap::new();
    let mut best: BTreeMap<(String, String), Stage> = BTreeMap::new();
    let mut reopened = vec![0.0; n];
    for f in facts.iter().filter(|f| f.kind == ITEM_STAGE) {
        let (Some(w), Some(st)) = (&f.work_id, s(&f.data, "stage").and_then(|x| x.parse::<Stage>().ok())) else {
            continue;
        };
        if st == Stage::Cancelled {
            continue;
        }
        let key = (f.person_id.clone(), w.clone());
        let at = s(&f.data, "since").and_then(|x| x.parse().ok()).unwrap_or(f.at);
        let e = first_at.entry(key.clone()).or_default().entry(st).or_insert(at);
        *e = (*e).min(at);
        match best.get(&key) {
            Some(b) if st < *b => {
                if let Some(i) = week(f.at) {
                    reopened[i] += 1.0;
                }
            }
            Some(b) if *b >= st => {}
            _ => {
                best.insert(key, st);
            }
        }
    }
    let mut verified = ByPerson::new(&people, n);
    let mut shipped = ByPerson::new(&people, n);
    let mut to_verified: Vec<Vec<f64>> = vec![vec![]; n];
    let mut to_prod: Vec<Vec<f64>> = vec![vec![]; n];
    for ((person, _), stages) in &first_at {
        let start = stages.iter().filter(|(st, _)| **st >= Stage::Building).map(|(_, t)| *t).min();
        // Reaching prod counts as having passed QA verified, when no verified fact came first.
        let ver = stages.iter().filter(|(st, _)| **st >= Stage::QaVerified).map(|(_, t)| *t).min();
        let prod = stages.get(&Stage::InProd).copied();
        if let Some((i, t)) = ver.and_then(|t| week(t).map(|i| (i, t))) {
            verified.add(person, i, 1.0);
            if let Some(s0) = start.filter(|s0| *s0 <= t) {
                to_verified[i].push(t.secs_since(s0) as f64 / 3600.0);
            }
        }
        if let Some((i, t)) = prod.and_then(|t| week(t).map(|i| (i, t))) {
            shipped.add(person, i, 1.0);
            if let Some(s0) = start.filter(|s0| *s0 <= t) {
                to_prod[i].push(t.secs_since(s0) as f64 / 3600.0);
            }
        }
    }

    // Stability, rework and agents' waits on answers.
    let zeros = || vec![0.0; n];
    let (mut merged, mut reverts, mut escaped, mut flaky, mut red, mut rejected) =
        (zeros(), zeros(), zeros(), zeros(), zeros(), zeros());
    let mut rounds: Vec<Vec<f64>> = vec![vec![]; n];
    let mut reasons = Vec::new();
    let mut asked: BTreeMap<(String, String), Ts> = BTreeMap::new();
    let mut wait_h = zeros();
    let mut wait_by = ByPerson::new(&people, n);
    let mut merged_by_card: BTreeMap<String, u32> = BTreeMap::new();
    let mut usage_by_card: BTreeMap<String, (i64, f64)> = BTreeMap::new();
    let parent: BTreeMap<String, String> =
        db.cards()?.into_iter().filter_map(|c| c.parent_id.clone().map(|p| (c.id, p))).collect();
    let feature = |o: &str| parent.get(o).cloned().unwrap_or_else(|| o.to_string());
    for f in &facts {
        let i = week(f.at);
        match f.kind.as_str() {
            PR_MERGED => {
                if let Some(i) = i {
                    merged[i] += 1.0;
                    reverts[i] += f64::from(u8::from(f.data.get("revert").and_then(Value::as_bool) == Some(true)));
                    rounds[i].push(f.data.get("review_rounds").and_then(Value::as_f64).unwrap_or(0.0));
                    if let Some(o) = &f.outcome_id {
                        *merged_by_card.entry(feature(o)).or_default() += 1;
                    }
                }
            }
            MISTAKE if s(&f.data, "outcome") == Some("escaped") => i.into_iter().for_each(|i| escaped[i] += 1.0),
            FLAKE => i.into_iter().for_each(|i| flaky[i] += 1.0),
            RED_AFTER_MERGE => i.into_iter().for_each(|i| red[i] += 1.0),
            USAGE => {
                if let (Some(_), Some(o)) = (i, &f.outcome_id) {
                    let e = usage_by_card.entry(feature(o)).or_default();
                    e.0 += f.data.get("tokens").and_then(Value::as_i64).unwrap_or(0);
                    e.1 += f.data.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
                }
            }
            DECISION_ASKED => {
                if let Some(d) = s(&f.data, "decision") {
                    asked.insert((f.person_id.clone(), d.to_string()), f.at);
                }
            }
            DECISION_ANSWERED => {
                let Some(d) = s(&f.data, "decision") else { continue };
                if let (Some(i), Some(t)) = (i, asked.remove(&(f.person_id.clone(), d.to_string()))) {
                    let h = f.at.secs_since(t).max(0) as f64 / 3600.0;
                    wait_h[i] += h;
                    wait_by.add(&f.person_id, i, h);
                }
                if f.data.get("rejected").and_then(Value::as_bool) == Some(true)
                    && let Some(i) = i
                {
                    rejected[i] += 1.0;
                    reasons.push(Reason {
                        at: f.at,
                        person: f.person_id.clone(),
                        card: f.outcome_id.clone(),
                        text: s(&f.data, "reason").unwrap_or_default().to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    reasons.sort_by(|a, b| b.at.cmp(&a.at));
    reasons.truncate(REASONS_MAX);

    // Who has questions and reviews waiting on them now.
    let decisions = cards::owner_decisions(db, now)?;
    let fresh = now.minus(Duration::from_secs(2 * 86_400));
    let mut queue: BTreeMap<String, Queue> = people
        .iter()
        .map(|p| (p.clone(), Queue { person: p.clone(), decisions: 0, reviews: 0, oldest_secs: None }))
        .collect();
    let older = |q: &mut Queue, secs: i64| q.oldest_secs = Some(q.oldest_secs.map_or(secs, |o| o.max(secs)));
    for d in &decisions {
        let q = queue.entry(d.person.clone()).or_insert_with(|| Queue {
            person: d.person.clone(),
            decisions: 0,
            reviews: 0,
            oldest_secs: None,
        });
        q.decisions += 1;
        older(q, d.age_secs);
    }
    for sn in db.snapshots(SNAP_PERSON)?.into_iter().filter(|x| x.at >= fresh) {
        let q = queue.entry(sn.person_id.clone()).or_insert_with(|| Queue {
            person: sn.person_id.clone(),
            decisions: 0,
            reviews: 0,
            oldest_secs: None,
        });
        q.reviews += sn.data.get("reviews").and_then(Value::as_u64).unwrap_or(0) as u32;
        if let Some(t) = s(&sn.data, "oldest_review").and_then(|x| x.parse::<Ts>().ok()) {
            older(q, now.secs_since(t).max(0));
        }
    }

    // Cost: tokens and estimated dollars per person and model by day, from each laptop's usage.
    let mut tokens_by = ByPerson::new(&people, n);
    let mut cost_by = ByPerson::new(&people, n);
    let mut week_cost = zeros();
    let mut models: BTreeMap<String, (i64, f64)> = BTreeMap::new();
    for sn in db.snapshots(SNAP_USAGE)? {
        let Some(day) = s(&sn.data, "day").and_then(|d| format!("{d}T12:00:00Z").parse::<Ts>().ok()) else { continue };
        let Some(i) = week(day.min(now)) else { continue };
        let tokens = sn.data.get("tokens").and_then(Value::as_i64).unwrap_or(0);
        let cost = sn.data.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0);
        tokens_by.add(&sn.person_id, i, tokens as f64);
        cost_by.add(&sn.person_id, i, cost);
        week_cost[i] += cost;
        let m = models.entry(s(&sn.data, "model").unwrap_or("unknown").to_string()).or_default();
        m.0 += tokens;
        m.1 += cost;
    }
    let titles: BTreeMap<String, String> =
        db.outcomes(first.minus(WEEK * 26))?.into_iter().map(|o| (o.id, o.title)).collect();
    let mut per_card: Vec<CardCost> = usage_by_card
        .into_iter()
        .map(|(card, (tokens, cost))| CardCost {
            title: titles.get(&card).cloned().unwrap_or_default(),
            merged: merged_by_card.get(&card).copied().unwrap_or(0),
            cost_usd: round(cost, 2),
            tokens,
            card,
        })
        .collect();
    per_card.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd).then(a.card.cmp(&b.card)));
    per_card.truncate(CARDS_MAX);
    let mut models: Vec<ModelCost> = models
        .into_iter()
        .map(|(model, (tokens, cost))| ModelCost { model, tokens, cost_usd: round(cost, 2) })
        .collect();
    models.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));

    Ok(HubInsights {
        at: now,
        weeks: starts,
        flow: Flow {
            verified: verified.series(0),
            shipped: shipped.series(0),
            start_to_verified_h: to_verified.into_iter().map(median).collect(),
            start_to_prod_h: to_prod.into_iter().map(median).collect(),
        },
        waits: Waits {
            queue: queue.into_values().collect(),
            agent_wait_h: wait_h.into_iter().map(|h| round(h, 1)).collect(),
            agent_wait_h_by_person: wait_by.series(1),
        },
        stability: Stability {
            merged: merged.clone(),
            reverts,
            mistakes_escaped: escaped,
            flaky_tests: flaky,
            red_after_merge: red,
        },
        rework: Rework {
            review_rounds: rounds
                .into_iter()
                .map(|r| (!r.is_empty()).then(|| round(r.iter().sum::<f64>() / r.len() as f64, 1)))
                .collect(),
            reopened,
            rejected_rounds: rejected,
            reasons,
        },
        cost: Cost {
            per_card,
            per_merged_change_usd: week_cost
                .iter()
                .zip(&merged)
                .map(|(c, m)| (*m > 0.0).then(|| round(c / m, 2)))
                .collect(),
            tokens_by_person: tokens_by.series(0),
            cost_usd_by_person: cost_by.series(2),
            models,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::median;

    #[test]
    fn the_median_of_an_even_count_is_the_middle_pair() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(vec![4.0, 1.0, 2.0, 3.0]), Some(2.5));
    }
}
