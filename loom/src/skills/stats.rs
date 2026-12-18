//! Per skill: how often it came in and where, and what followed it against the turns it was not in. What follows a
//! skill is correlation, not cause; the cases are listed so a person can judge them.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::catalog::{Catalog, Target};
use super::history::{Sessions, quote};
use super::record::MistakeFact;
use super::turns::{Turn, resolved};
use crate::clock::Ts;

/// Turns a skill must have been in, and corrections after it, before its rate is read as a signal.
const MIN_TURNS: usize = 3;
const MIN_CORRECTED: usize = 2;
const MIN_MISTAKES: usize = 3;
/// How many times the turns without the skill its rate must reach to look harmful.
const HARM_FACTOR: f64 = 2.0;
const SHOWN_CASES: usize = 8;
const SHOWN_PROJECTS: usize = 5;

#[derive(Clone, Debug, Default, Serialize)]
pub struct Usage {
    pub uses: usize,
    pub sessions: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<Ts>,
    /// The projects it came in most, with counts.
    pub projects: Vec<(String, usize)>,
    /// Invocations per month (`2026-12`).
    pub months: BTreeMap<String, usize>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Effects {
    pub turns: usize,
    pub corrected: usize,
    pub corrected_rate: f64,
    pub reverted: usize,
    pub median_calls: usize,
    pub mistakes: usize,
    pub mistakes_per_session: f64,
    pub looks_harmful: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cases: Vec<Case>,
}

/// What followed a skill once: the owner's correcting prompt, a recorded mistake, or work thrown away.
#[derive(Clone, Debug, Serialize)]
pub struct Case {
    pub at: Ts,
    pub project: String,
    pub what: &'static str,
    pub detail: String,
}

/// The same measures over every turn and session, for comparison.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Baseline {
    pub turns: usize,
    pub corrected_rate: f64,
    pub revert_rate: f64,
    pub median_calls: usize,
    pub mistakes_per_session: f64,
}

pub fn usage(cat: &Catalog, sessions: &Sessions) -> (Vec<Usage>, BTreeMap<String, Usage>) {
    let mut per: Vec<Usage> = vec![Usage::default(); cat.skills.len()];
    let mut gone: BTreeMap<String, Usage> = BTreeMap::new();
    let mut projects: BTreeMap<Target, BTreeMap<String, usize>> = BTreeMap::new();
    for s in sessions.values() {
        let mut here = BTreeSet::new();
        for (at, t) in resolved(cat, s) {
            let u = match &t {
                Target::Installed(i) => &mut per[*i],
                Target::Gone(n) => gone.entry(n.clone()).or_default(),
            };
            u.uses += 1;
            u.last_used = u.last_used.max(Some(at));
            *u.months.entry(at.to_string()[..7].to_string()).or_default() += 1;
            *projects.entry(t.clone()).or_default().entry(s.project()).or_default() += 1;
            if here.insert(t.clone()) {
                u.sessions += 1;
            }
        }
    }
    for (t, by) in projects {
        let mut v: Vec<(String, usize)> = by.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v.truncate(SHOWN_PROJECTS);
        match t {
            Target::Installed(i) => per[i].projects = v,
            Target::Gone(n) => gone.entry(n).or_default().projects = v,
        }
    }
    (per, gone)
}

fn median(mut v: Vec<usize>) -> usize {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

fn rate(n: usize, of: usize) -> f64 {
    if of == 0 { 0.0 } else { (n as f64 / of as f64 * 1000.0).round() / 1000.0 }
}

pub fn baseline(turns: &[Turn], mistakes: &[MistakeFact], sessions: usize) -> Baseline {
    let judged: Vec<&Turn> = turns.iter().filter(|t| t.next.is_some()).collect();
    Baseline {
        turns: turns.len(),
        corrected_rate: rate(judged.iter().filter(|t| t.corrected).count(), judged.len()),
        revert_rate: rate(turns.iter().filter(|t| t.reverted).count(), turns.iter().filter(|t| t.measured).count()),
        median_calls: median(turns.iter().filter(|t| t.measured).map(|t| t.calls).collect()),
        mistakes_per_session: rate(mistakes.len(), sessions),
    }
}

/// What followed skill `i`, against the turns and sessions it was not in.
pub fn effects(
    cat: &Catalog,
    i: usize,
    turns: &[Turn],
    mistakes: &[MistakeFact],
    sessions_with: usize,
    sessions_all: usize,
) -> Effects {
    let target = Target::Installed(i);
    let (with, without): (Vec<&Turn>, Vec<&Turn>) = turns.iter().partition(|t| t.skills.contains(&target));
    let judged = |v: &[&Turn]| v.iter().filter(|t| t.next.is_some()).count();
    let corrected: Vec<&&Turn> = with.iter().filter(|t| t.corrected).collect();
    let rate_with = rate(corrected.len(), judged(&with));
    let rate_without = rate(without.iter().filter(|t| t.corrected).count(), judged(&without));
    let skill = &cat.skills[i];
    let loaded =
        |m: &&MistakeFact| m.skills.iter().any(|n| *n == skill.id || cat.by_skill_name(n) == Some(target.clone()));
    let theirs: Vec<&MistakeFact> = mistakes.iter().filter(loaded).collect();
    let per_session = rate(theirs.len(), sessions_with);
    let others = rate(mistakes.len() - theirs.len(), sessions_all.saturating_sub(sessions_with));
    let harmful_corrections =
        with.len() >= MIN_TURNS && corrected.len() >= MIN_CORRECTED && rate_with >= HARM_FACTOR * rate_without;
    let harmful_mistakes = theirs.len() >= MIN_MISTAKES && per_session >= HARM_FACTOR * others.max(f64::EPSILON);
    let looks_harmful = harmful_corrections || harmful_mistakes;
    let mut cases: Vec<Case> = Vec::new();
    if looks_harmful {
        cases.extend(corrected.iter().map(|t| Case {
            at: t.at,
            project: t.project.clone(),
            what: "correction",
            detail: quote(t.next.as_deref().unwrap_or("")),
        }));
        cases.extend(with.iter().filter(|t| t.reverted).map(|t| Case {
            at: t.at,
            project: t.project.clone(),
            what: "work thrown away",
            detail: "a git revert, reset --hard, checkout -- or restore in the same turn".into(),
        }));
        cases.extend(theirs.iter().map(|m| Case {
            at: m.at,
            project: String::new(),
            what: "mistake",
            detail: format!("{} ({})", m.id, m.kind),
        }));
        cases.sort_by_key(|c| std::cmp::Reverse(c.at));
        cases.truncate(SHOWN_CASES);
    }
    Effects {
        turns: with.len(),
        corrected: corrected.len(),
        corrected_rate: rate_with,
        reverted: with.iter().filter(|t| t.reverted).count(),
        median_calls: median(with.iter().filter(|t| t.measured).map(|t| t.calls).collect()),
        mistakes: theirs.len(),
        mistakes_per_session: per_session,
        looks_harmful,
        cases,
    }
}

/// Turns in which both skills of a pair came in, by index pair `(lower, higher)`.
pub fn together(turns: &[Turn]) -> BTreeMap<(usize, usize), usize> {
    let mut out = BTreeMap::new();
    for t in turns {
        let ids: Vec<usize> =
            t.skills.iter().filter_map(|x| if let Target::Installed(i) = x { Some(*i) } else { None }).collect();
        for (n, a) in ids.iter().enumerate() {
            for b in &ids[n + 1..] {
                *out.entry(((*a).min(*b), (*a).max(*b))).or_default() += 1;
            }
        }
    }
    out
}
