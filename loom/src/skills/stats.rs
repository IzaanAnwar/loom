//! Per skill: how often it came in and where, and the mistakes loom recorded while it was loaded against the
//! mistakes of the sessions it was not in. A mistake's record says which skills were loaded when it happened, so this
//! reads facts, not a guess from the owner's wording; still correlation, not cause, and the cases are listed for a
//! person to judge.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::catalog::{Catalog, Target};
use super::history::Sessions;
use super::record::MistakeFact;
use super::turns::{Resolved, Turn, of};
use crate::clock::Ts;

/// Mistakes with the skill loaded, and sessions without it to compare with, before its rate is read as a signal.
const MIN_MISTAKES: usize = 3;
const MIN_COMPARED_SESSIONS: usize = 3;
/// How many times the other sessions' rate its own must reach to look harmful.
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
    /// Sessions it was in: it came in, or a mistake's record says it was loaded.
    pub sessions_with: usize,
    /// Mistakes recorded with it loaded, and per session it was in.
    pub mistakes: usize,
    pub mistakes_per_session: f64,
    /// The sessions read that could have loaded it and it was not in, their mistakes, and per session.
    pub sessions_without: usize,
    pub mistakes_without: usize,
    pub mistakes_per_other_session: f64,
    pub looks_harmful: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cases: Vec<Case>,
}

/// A mistake recorded with the skill loaded.
#[derive(Clone, Debug, Serialize)]
pub struct Case {
    pub at: Ts,
    pub project: String,
    pub mistake: String,
    pub kind: String,
}

/// Mistakes per session over every session read.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Baseline {
    pub sessions: usize,
    pub mistakes: usize,
    pub mistakes_per_session: f64,
}

/// Each installed skill's usage and the sessions it came in, and the usage of each skill not installed now.
pub fn usage(
    cat: &Catalog,
    sessions: &Sessions,
    resolved: &Resolved,
) -> (Vec<Usage>, Vec<BTreeSet<String>>, BTreeMap<String, Usage>) {
    let mut per: Vec<Usage> = vec![Usage::default(); cat.skills.len()];
    let mut seen: Vec<BTreeSet<String>> = vec![BTreeSet::new(); cat.skills.len()];
    let mut gone: BTreeMap<String, Usage> = BTreeMap::new();
    let mut projects: BTreeMap<Target, BTreeMap<String, usize>> = BTreeMap::new();
    for s in sessions.values() {
        let mut here = BTreeSet::new();
        for (at, t) in of(resolved, s).iter().cloned() {
            let u = match &t {
                Target::Installed(i) => {
                    seen[*i].insert(s.id.clone());
                    &mut per[*i]
                }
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
    (per, seen, gone)
}

fn rate(n: usize, of: usize) -> f64 {
    if of == 0 { 0.0 } else { (n as f64 / of as f64 * 1000.0).round() / 1000.0 }
}

pub fn baseline(sessions: &Sessions, mistakes: &[MistakeFact]) -> Baseline {
    Baseline {
        sessions: sessions.len(),
        mistakes: mistakes.len(),
        mistakes_per_session: rate(mistakes.len(), sessions.len()),
    }
}

/// Skill `i`'s mistakes against the sessions it was not in. `came_in`: the sessions it came into. It looks harmful
/// only against a comparison big enough to read: at least `MIN_MISTAKES` with it loaded, `MIN_COMPARED_SESSIONS`
/// sessions without it, and `HARM_FACTOR` times their rate.
pub fn effects(
    cat: &Catalog,
    i: usize,
    came_in: &BTreeSet<String>,
    sessions: &Sessions,
    mistakes: &[MistakeFact],
) -> Effects {
    let skill = &cat.skills[i];
    let target = Target::Installed(i);
    let loaded = |m: &MistakeFact| {
        m.skills
            .iter()
            .any(|n| *n == skill.id || cat.by_skill_name(n, sessions.get(&m.session)) == Some(target.clone()))
    };
    let mut with: BTreeSet<&str> = came_in.iter().map(String::as_str).collect();
    with.extend(mistakes.iter().filter(|m| loaded(m)).map(|m| m.session.as_str()));
    let theirs: Vec<&MistakeFact> = mistakes.iter().filter(|m| loaded(m)).collect();
    // Compared only with sessions that could have loaded it: the same accounts', not another tool's.
    let compared: BTreeSet<&str> = sessions
        .values()
        .filter(|s| !with.contains(s.id.as_str()) && cat.visible(i, s))
        .map(|s| s.id.as_str())
        .collect();
    let without = compared.len();
    let others = mistakes.iter().filter(|m| compared.contains(m.session.as_str())).count();
    let per_session = rate(theirs.len(), with.len());
    let per_other = rate(others, without);
    let looks_harmful = theirs.len() >= MIN_MISTAKES
        && without >= MIN_COMPARED_SESSIONS
        && per_session > per_other
        && per_session >= HARM_FACTOR * per_other;
    let mut cases: Vec<Case> = Vec::new();
    if looks_harmful {
        cases = theirs
            .iter()
            .map(|m| Case {
                at: m.at,
                project: sessions.get(&m.session).map(|s| s.project()).unwrap_or_default(),
                mistake: m.id.clone(),
                kind: m.kind.clone(),
            })
            .collect();
        cases.sort_by_key(|c| std::cmp::Reverse(c.at));
        cases.truncate(SHOWN_CASES);
    }
    Effects {
        sessions_with: with.len(),
        mistakes: theirs.len(),
        mistakes_per_session: per_session,
        sessions_without: without,
        mistakes_without: others,
        mistakes_per_other_session: per_other,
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use super::effects;
    use crate::skills::catalog::{Catalog, History};
    use crate::skills::history::{Log, Session, Sessions};
    use crate::skills::record::MistakeFact;
    use crate::skills::turns::tests::skill;

    fn sessions(n: usize) -> Sessions {
        (0..n)
            .map(|i| (format!("s{i}"), Session::new(&format!("s{i}"), Log::Claude, Path::new("/h/.claude"))))
            .collect()
    }

    fn mistake(session: &str, loaded: &[&str]) -> MistakeFact {
        MistakeFact {
            id: format!("M-{session}"),
            at: "2026-11-01T09:00:00Z".parse().unwrap(),
            kind: "tool_error".into(),
            session: session.into(),
            skills: loaded.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_skill_is_compared_only_with_the_sessions_it_was_not_in() {
        let skills = [skill("demo", None, "/h/.claude")];
        let cat = Catalog::new(&skills, Path::new("/h"), &History::default());
        let all = sessions(6);
        let came_in = BTreeSet::from(["s0".to_string(), "s1".to_string()]);
        let mut m = vec![mistake("s0", &["demo"]), mistake("s1", &["demo"]), mistake("s1", &["demo"])];
        // Its own sessions' mistakes without it loaded count for neither side.
        m.push(mistake("s0", &[]));
        let e = effects(&cat, 0, &came_in, &all, &m);
        assert_eq!((e.sessions_with, e.mistakes, e.sessions_without, e.mistakes_without), (2, 3, 4, 0));
        assert!(e.looks_harmful && e.cases.len() == 3);
        m.extend((2..6).map(|i| mistake(&format!("s{i}"), &[])));
        m.extend((2..6).map(|i| mistake(&format!("s{i}"), &[])));
        let e = effects(&cat, 0, &came_in, &all, &m);
        assert_eq!((e.mistakes_without, e.mistakes_per_other_session), (8, 2.0));
        assert!(!e.looks_harmful, "1.5 a session with it against 2 without");
    }

    #[test]
    fn a_skill_is_compared_only_with_sessions_that_could_load_it() {
        let skills = [skill("demo", None, "/h/.codex")];
        let cat = Catalog::new(&skills, Path::new("/h"), &History::default());
        let mut all = sessions(6);
        for i in 6..10 {
            let id = format!("x{i}");
            all.insert(id.clone(), Session::new(&id, Log::Codex, Path::new("/h/.codex")));
        }
        let came_in = BTreeSet::from(["x6".to_string()]);
        let mut m: Vec<MistakeFact> = (0..3).map(|_| mistake("x6", &["demo"])).collect();
        m.extend((0..6).flat_map(|i| [mistake(&format!("s{i}"), &[]), mistake(&format!("s{i}"), &[])]));
        let e = effects(&cat, 0, &came_in, &all, &m);
        assert_eq!((e.sessions_without, e.mistakes_without), (3, 0), "the Claude sessions could never load it");
        assert!(e.looks_harmful);
    }
}
