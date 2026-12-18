//! Per skill: how often it came in and where, and what followed it against the turns it was not in. What follows a
//! skill is correlation, not cause; the cases are listed so a person can judge them.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::catalog::{Catalog, Target};
use super::history::{Sessions, words};
use super::record::MistakeFact;
use super::turns::{Turn, resolved};
use crate::clock::Ts;

/// Turns a skill must have been in, and corrections after it, before its rate is read as a signal.
const MIN_TURNS: usize = 3;
const MIN_CORRECTED: usize = 2;
const MIN_MISTAKES: usize = 3;
/// Judged turns without the skill, in the sessions it came in, needed to compare against: without them there is no
/// "more than usual".
const MIN_COMPARED_TURNS: usize = 4;
/// Sessions it did not come in, needed to compare its mistakes against.
const MIN_COMPARED_SESSIONS: usize = 3;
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
    /// Its turns the owner wrote a next prompt after, which can be read as corrected or not.
    pub judged: usize,
    pub corrected: usize,
    pub corrected_rate: f64,
    /// The judged turns without it in the sessions it came in, and how often the next prompt corrected those.
    pub compared_turns: usize,
    pub compared_rate: f64,
    /// Work thrown away after it came in, in the same turn.
    pub reverted: usize,
    pub median_calls: usize,
    pub mistakes: usize,
    pub mistakes_per_session: f64,
    /// Mistakes per session in the sessions it did not come in.
    pub mistakes_per_other_session: f64,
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
        revert_rate: rate(
            turns.iter().filter(|t| t.measured && t.reverted_after(None)).count(),
            turns.iter().filter(|t| t.measured).count(),
        ),
        median_calls: median(turns.iter().filter(|t| t.measured).map(|t| t.calls_after(None)).collect()),
        mistakes_per_session: rate(mistakes.len(), sessions),
    }
}

/// What followed skill `i`, against the turns without it in the same sessions and the sessions it was not in. A
/// skill looks harmful only against a comparison big enough to read: its turns corrected at least `HARM_FACTOR`
/// times as often, or its sessions holding that many times the mistakes.
pub fn effects(
    cat: &Catalog,
    i: usize,
    turns: &[Turn],
    mistakes: &[MistakeFact],
    sessions_with: usize,
    sessions_all: usize,
) -> Effects {
    let target = Target::Installed(i);
    let with: Vec<&Turn> = turns.iter().filter(|t| t.has(&target)).collect();
    let its_sessions: BTreeSet<&str> = with.iter().map(|t| t.session.as_str()).collect();
    let compared: Vec<&Turn> =
        turns.iter().filter(|t| !t.has(&target) && its_sessions.contains(t.session.as_str())).collect();
    let judged = |v: &[&Turn]| v.iter().filter(|t| t.next.is_some()).count();
    let corrected: Vec<&&Turn> = with.iter().filter(|t| t.corrected).collect();
    let (judged_with, judged_compared) = (judged(&with), judged(&compared));
    let rate_with = rate(corrected.len(), judged_with);
    let rate_compared = rate(compared.iter().filter(|t| t.corrected).count(), judged_compared);
    let skill = &cat.skills[i];
    let loaded =
        |m: &&MistakeFact| m.skills.iter().any(|n| *n == skill.id || cat.by_skill_name(n) == Some(target.clone()));
    let theirs: Vec<&MistakeFact> = mistakes.iter().filter(loaded).collect();
    let sessions_without = sessions_all.saturating_sub(sessions_with);
    let per_session = rate(theirs.len(), sessions_with);
    let others = rate(mistakes.len() - theirs.len(), sessions_without);
    let harmful_corrections = with.len() >= MIN_TURNS
        && corrected.len() >= MIN_CORRECTED
        && judged_compared >= MIN_COMPARED_TURNS
        && rate_with > rate_compared
        && rate_with >= HARM_FACTOR * rate_compared;
    let harmful_mistakes = theirs.len() >= MIN_MISTAKES
        && sessions_without >= MIN_COMPARED_SESSIONS
        && per_session > others
        && per_session >= HARM_FACTOR * others;
    let looks_harmful = harmful_corrections || harmful_mistakes;
    let reverted: Vec<&&Turn> = with.iter().filter(|t| t.reverted_after(Some(&target))).collect();
    let mut cases: Vec<Case> = Vec::new();
    if looks_harmful {
        cases.extend(corrected.iter().map(|t| Case {
            at: t.at,
            project: t.project.clone(),
            what: "correction",
            detail: format!("his next prompt corrected it ({} words)", words(t.next.as_deref().unwrap_or(""))),
        }));
        cases.extend(reverted.iter().map(|t| Case {
            at: t.at,
            project: t.project.clone(),
            what: "work thrown away",
            detail: "a git revert, reset --hard, checkout -- or restore after it came in, in the same turn".into(),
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
        judged: judged_with,
        corrected: corrected.len(),
        corrected_rate: rate_with,
        compared_turns: judged_compared,
        compared_rate: rate_compared,
        reverted: reverted.len(),
        median_calls: median(with.iter().filter(|t| t.measured).map(|t| t.calls_after(Some(&target))).collect()),
        mistakes: theirs.len(),
        mistakes_per_session: per_session,
        mistakes_per_other_session: others,
        looks_harmful,
        cases,
    }
}

/// Turns in which both skills of a pair came in, by index pair `(lower, higher)`.
pub fn together(turns: &[Turn]) -> BTreeMap<(usize, usize), usize> {
    let mut out = BTreeMap::new();
    for t in turns {
        let ids: Vec<usize> =
            t.skills.keys().filter_map(|x| if let Target::Installed(i) = x { Some(*i) } else { None }).collect();
        for (n, a) in ids.iter().enumerate() {
            for b in &ids[n + 1..] {
                *out.entry(((*a).min(*b), (*a).max(*b))).or_default() += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use super::effects;
    use crate::clock::Ts;
    use crate::skills::catalog::{Catalog, Target};
    use crate::skills::turns::Turn;
    use crate::skills::turns::tests::skill;

    fn ts(s: &str) -> Ts {
        format!("2026-11-01T{s}Z").parse().unwrap()
    }

    fn turn(session: &str, at: &str, with: Option<&str>, corrected: bool, reverts: &[&str]) -> Turn {
        Turn {
            session: session.into(),
            project: "p".into(),
            at: ts(at),
            skills: with.map(|w| BTreeMap::from([(Target::Installed(0), ts(w))])).unwrap_or_default(),
            calls: Vec::new(),
            reverts: reverts.iter().map(|r| ts(r)).collect(),
            measured: true,
            next: Some("next".into()),
            corrected,
        }
    }

    #[test]
    fn no_comparison_no_harm() {
        let skills = [skill("demo", None)];
        let cat = Catalog::new(&skills, Path::new("/h"), &[]);
        let three = [
            turn("s", "09:00:00", Some("09:00:10"), true, &[]),
            turn("s", "09:10:00", Some("09:10:10"), true, &[]),
            turn("s", "09:20:00", Some("09:20:10"), false, &[]),
        ];
        let e = effects(&cat, 0, &three, &[], 1, 1);
        assert!(!e.looks_harmful, "two of three corrected, and no other turn to compare with");
        assert_eq!(e.compared_turns, 0);
        let mut more = three.to_vec();
        more.extend((0..4).map(|n| turn("s", &format!("10:0{n}:00"), None, false, &[])));
        let e = effects(&cat, 0, &more, &[], 1, 1);
        assert!(e.looks_harmful && e.compared_turns == 4, "against four uncorrected turns of the same session");
    }

    #[test]
    fn work_thrown_away_before_the_skill_came_in_is_not_its() {
        let skills = [skill("demo", None)];
        let cat = Catalog::new(&skills, Path::new("/h"), &[]);
        let before = [turn("s", "09:00:00", Some("09:05:00"), false, &["09:01:00"])];
        assert_eq!(effects(&cat, 0, &before, &[], 1, 1).reverted, 0);
        let after = [turn("s", "09:00:00", Some("09:05:00"), false, &["09:06:00"])];
        assert_eq!(effects(&cat, 0, &after, &[], 1, 1).reverted, 1);
    }
}
