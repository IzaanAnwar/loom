//! Insights (owner decision D-834): delivery numbers from the summarised facts laptops share, kept over
//! time and shown for the team, per repo and per person, with a daily merged / on QA / in prod / blocked report.
//! Only facts: never a transcript, code or a message's text.

use std::collections::BTreeMap;

use serde::Serialize;

use super::board::{self, DECISION_ANSWERED, DECISION_ASKED, ITEM_STAGE};
use super::model::{Fact, Outcome};
use crate::clock::Ts;
use crate::domain::model::Stage;
use crate::error::Result;
use crate::store::hub::HubStore;

pub const PR_MERGED: &str = "pr.merged";
pub const MISTAKE: &str = "mistake.recorded";
pub const FLAKE: &str = "flake.seen";
pub const USAGE: &str = "run.usage";
pub const KINDS: [&str; 7] = [ITEM_STAGE, PR_MERGED, MISTAKE, FLAKE, USAGE, DECISION_ASKED, DECISION_ANSWERED];

/// The numbers for one scope (the team, a repo or a person).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Numbers {
    pub merged: u32,
    pub released: u32,
    /// Median hours from an outcome's assignment to its release.
    pub assigned_to_released_h: Option<f64>,
    /// Review rounds per merged change.
    pub review_rounds_avg: Option<f64>,
    pub reverts: u32,
    pub mistakes_escaped: u32,
    pub mistakes_caught: u32,
    pub flaky_tests: u32,
    /// Tokens used per merged change.
    pub tokens_per_merge: Option<f64>,
    /// Hours agents waited on a person's answer, summed.
    pub waiting_on_people_h: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Insights {
    pub since: Ts,
    pub until: Ts,
    pub team: Numbers,
    pub repos: BTreeMap<String, Numbers>,
    pub people: BTreeMap<String, Numbers>,
}

#[derive(Default)]
struct Acc {
    n: Numbers,
    rounds: Vec<f64>,
    tokens: f64,
    lead_h: Vec<f64>,
}

fn median(v: &mut [f64]) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / 2])
}

fn num(f: &Fact, k: &str) -> f64 {
    f.data.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

/// The insights for facts at or after `since`, up to `until`.
pub fn insights(db: &dyn HubStore, since: Ts, until: Ts) -> Result<Insights> {
    let facts: Vec<Fact> = db.facts_since(&KINDS, since)?.into_iter().filter(|f| f.at <= until).collect();
    let mut team = Acc::default();
    let mut repos: BTreeMap<String, Acc> = BTreeMap::new();
    let mut people: BTreeMap<String, Acc> = BTreeMap::new();
    let mut asked: BTreeMap<String, (Ts, String, Option<String>)> = BTreeMap::new();
    let mut each = |f: &Fact, add: &mut dyn FnMut(&mut Acc)| {
        add(&mut team);
        add(people.entry(f.person_id.clone()).or_default());
        if let Some(r) = &f.repo {
            add(repos.entry(r.clone()).or_default());
        }
    };
    for f in &facts {
        match f.kind.as_str() {
            PR_MERGED => {
                let rounds = num(f, "review_rounds");
                let revert = f.data.get("revert").and_then(|v| v.as_bool()).unwrap_or(false);
                each(f, &mut |a| {
                    a.n.merged += 1;
                    a.rounds.push(rounds);
                    a.n.reverts += u32::from(revert);
                });
            }
            MISTAKE => {
                let escaped = f.data.get("outcome").and_then(|v| v.as_str()) == Some("escaped");
                each(f, &mut |a| {
                    if escaped {
                        a.n.mistakes_escaped += 1;
                    } else {
                        a.n.mistakes_caught += 1;
                    }
                });
            }
            FLAKE => each(f, &mut |a| a.n.flaky_tests += 1),
            USAGE => {
                let t = num(f, "tokens");
                each(f, &mut |a| a.tokens += t);
            }
            ITEM_STAGE if f.data.get("stage").and_then(|s| s.as_str()) == Some(Stage::InProd.as_str()) => {
                each(f, &mut |a| a.n.released += 1);
            }
            DECISION_ASKED => {
                if let Some(d) = f.data.get("decision").and_then(|v| v.as_str()) {
                    asked.insert(format!("{}:{d}", f.person_id), (f.at, f.person_id.clone(), f.repo.clone()));
                }
            }
            DECISION_ANSWERED => {
                let Some(d) = f.data.get("decision").and_then(|v| v.as_str()) else { continue };
                if let Some((at, _, _)) = asked.remove(&format!("{}:{d}", f.person_id)) {
                    let h = f.at.secs_since(at).max(0) as f64 / 3600.0;
                    each(f, &mut |a| a.n.waiting_on_people_h += h);
                }
            }
            _ => {}
        }
    }
    // Lead time per outcome released in the window, for its assignee and repo.
    let released = |o: &Outcome| o.ended.is_none() && o.closed_at.is_some_and(|c| c >= since && c <= until);
    for o in db.outcomes(since)?.into_iter().filter(released) {
        let (Some(from), Some(to)) = (o.assigned_at.or(Some(o.created_at)), o.closed_at) else { continue };
        let h = to.secs_since(from).max(0) as f64 / 3600.0;
        team.lead_h.push(h);
        if let Some(p) = &o.assignee_id {
            people.entry(p.clone()).or_default().lead_h.push(h);
        }
        if let Some(r) = &o.repo {
            repos.entry(r.clone()).or_default().lead_h.push(h);
        }
    }
    let done = |mut a: Acc| {
        a.n.review_rounds_avg = (!a.rounds.is_empty()).then(|| a.rounds.iter().sum::<f64>() / a.rounds.len() as f64);
        a.n.tokens_per_merge = (a.n.merged > 0).then(|| a.tokens / f64::from(a.n.merged));
        a.n.assigned_to_released_h = median(&mut a.lead_h);
        a.n.waiting_on_people_h = (a.n.waiting_on_people_h * 10.0).round() / 10.0;
        a.n
    };
    Ok(Insights {
        since,
        until,
        team: done(team),
        repos: repos.into_iter().map(|(k, v)| (k, done(v))).collect(),
        people: people.into_iter().map(|(k, v)| (k, done(v))).collect(),
    })
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Daily {
    pub day: String,
    pub merged: Vec<String>,
    pub on_qa: Vec<String>,
    pub in_prod: Vec<String>,
    pub blocked: Vec<String>,
    pub text: String,
}

/// The day's report (UTC day of `day_start`): what merged and reached prod that day, what is on QA and blocked at
/// its end.
pub fn daily(db: &dyn HubStore, day_start: Ts) -> Result<Daily> {
    let end = day_start.plus(std::time::Duration::from_secs(86_400));
    let facts = db.facts_since(&[PR_MERGED, ITEM_STAGE], day_start)?;
    let merged: Vec<String> = facts
        .iter()
        .filter(|f| f.kind == PR_MERGED && f.at < end)
        .map(|f| f.data.get("pr").and_then(|p| p.as_str()).map(str::to_string).unwrap_or_else(|| f.id.clone()))
        .collect();
    let mut in_prod = Vec::new();
    let mut on_qa = Vec::new();
    let mut blocked = Vec::new();
    let b = board::board(db, end)?;
    for o in &b.outcomes {
        for c in &o.children {
            let label = format!("{} {}/{}", o.outcome.id, c.person_id, c.label.as_ref().unwrap_or(&c.work_id));
            if c.stage == Stage::InProd && c.since >= day_start && c.since < end {
                in_prod.push(label);
            } else if matches!(c.stage, Stage::Merged | Stage::OnQa) {
                on_qa.push(label);
            }
        }
        if o.waiting_on_owner > 0 {
            blocked.push(format!("{} ({} waiting on the owner)", o.outcome.id, o.waiting_on_owner));
        }
    }
    let day = day_start.to_string().chars().take(10).collect::<String>();
    let text = format!(
        "{day}: {} merged, {} on QA, {} in prod, {} blocked{}",
        merged.len(),
        on_qa.len(),
        in_prod.len(),
        blocked.len(),
        if blocked.is_empty() { String::new() } else { format!(" ({})", blocked.join("; ")) }
    );
    Ok(Daily { day, merged, on_qa, in_prod, blocked, text })
}
