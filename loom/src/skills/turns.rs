//! Sessions cut into the owner's turns, from one of his prompts to the next, each knowing which skills came in
//! during it; and his asks: a prompt asking for a skill that does not come in within `ASK_WINDOW` prompts.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::asks::{AskHow, asks_in};
use super::catalog::{Catalog, Target};
use super::history::{Log, Session, Sessions, words};
use crate::clock::Ts;

/// The prompt that asks and the next two: a skill that came in by then was used.
pub const ASK_WINDOW: usize = 3;
/// A typed command and its prompt can carry the same second; an invocation this much before the ask still counts.
const SAME_MOMENT_MS: i64 = 5_000;

#[derive(Clone, Debug)]
pub struct Turn {
    pub at: Ts,
    /// The skills that came in during the turn.
    pub skills: BTreeSet<Target>,
}

/// Per session id, its uses that brought a skill in, resolved once and in time order.
pub type Resolved = BTreeMap<String, Vec<(Ts, Target)>>;

pub fn resolve_all(cat: &Catalog, sessions: &Sessions) -> Resolved {
    let resolve = |s: &Session| {
        let mut v: Vec<(Ts, Target)> = s.uses.iter().filter_map(|u| cat.resolve(u, s).map(|t| (u.at, t))).collect();
        v.sort();
        v
    };
    sessions.values().map(|s| (s.id.clone(), resolve(s))).collect()
}

/// Session `s`'s resolved uses.
pub fn of<'a>(resolved: &'a Resolved, s: &Session) -> &'a [(Ts, Target)] {
    resolved.get(&s.id).map(Vec::as_slice).unwrap_or_default()
}

pub fn turns(sessions: &Sessions, resolved: &Resolved) -> Vec<Turn> {
    let mut out = Vec::new();
    for s in sessions.values().filter(|s| !s.prompts.is_empty()) {
        let uses = of(resolved, s);
        for (i, p) in s.prompts.iter().enumerate() {
            let end = s.prompts.get(i + 1).map(|n| n.at);
            let inside = |t: &Ts| *t >= p.at && end.is_none_or(|e| *t < e);
            let skills = uses.iter().filter(|(t, _)| inside(t)).map(|(_, x)| x.clone()).collect();
            out.push(Turn { at: p.at, skills });
        }
    }
    out
}

/// One time the owner asked for a skill.
#[derive(Clone, Debug, Serialize)]
pub struct Ask {
    /// The id of the skill the ask means (`Catalog::asked_for`).
    pub skill: String,
    pub at: Ts,
    pub project: String,
    pub log: Log,
    pub how: AskHow,
    /// How many words his prompt had; what they were stays out of the report.
    pub words: usize,
    pub used: bool,
    /// It had come into the session earlier, so it may still have been in context.
    pub loaded_before: bool,
}

/// Every ask in the owner's prompts, each skill a prompt asks for once.
pub fn asks(cat: &Catalog, sessions: &Sessions, resolved: &Resolved) -> Vec<Ask> {
    let names = cat.short_names();
    let mut out = Vec::new();
    for s in sessions.values().filter(|s| !s.prompts.is_empty()) {
        let uses = of(resolved, s);
        for (i, p) in s.prompts.iter().enumerate() {
            let end = s.prompts.get(i + ASK_WINDOW).map(|n| n.at);
            let from = Ts::from_unix_ms(p.at.unix_ms() - SAME_MOMENT_MS);
            for a in asks_in(&p.text, &names) {
                let Some(target) = cat.asked_for(&a.name, a.plugin.as_deref(), s) else { continue };
                let answers = |x: &Target| cat.answers(&target, a.plugin.is_some(), x);
                out.push(Ask {
                    skill: cat.id_of(&target),
                    at: p.at,
                    project: s.project(),
                    log: s.log,
                    how: a.how,
                    words: words(&p.text),
                    used: uses.iter().any(|(t, x)| answers(x) && *t >= from && end.is_none_or(|e| *t < e)),
                    loaded_before: uses.iter().any(|(t, x)| answers(x) && *t < from),
                });
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};

    use super::asks;
    use crate::skills::catalog::{Catalog, History};
    use crate::skills::history::{Log, Prompt, Session, Sessions, Use, UseHow};
    use crate::skills::installed::{Origin, Skill};
    use crate::skills::licence::Licence;

    /// A skill installed for `account` (a plugin's when `plugin` is set).
    pub(crate) fn skill(name: &str, plugin: Option<&str>, account: &str) -> Skill {
        Skill {
            id: plugin.map_or(name.to_string(), |p| format!("{p}:{name}")),
            name: name.into(),
            origin: if plugin.is_some() { Origin::Plugin } else { Origin::User },
            account: Some(PathBuf::from(account)),
            plugin: plugin.map(str::to_string),
            path: PathBuf::from(format!("{account}/{}/{name}/SKILL.md", plugin.unwrap_or("skills"))),
            description: String::new(),
            bytes: 0,
            author: None,
            licence: Licence::default(),
            copies: Vec::new(),
            text: String::new(),
        }
    }

    fn run(cat: &Catalog, sessions: &Sessions) -> Vec<crate::skills::turns::Ask> {
        asks(cat, sessions, &super::resolve_all(cat, sessions))
    }

    fn session(account: &str, prompt: &str, invoked: &str) -> Sessions {
        let mut s = Session::new("s", Log::Claude, Path::new(account));
        s.prompts.push(Prompt { at: "2026-11-01T09:00:00Z".parse().unwrap(), text: prompt.into() });
        let at = "2026-11-01T09:00:10Z".parse().unwrap();
        s.uses.push(Use { at, skill: invoked.into(), how: UseHow::Tool { call: None } });
        Sessions::from([("s".to_string(), s)])
    }

    #[test]
    fn an_ask_naming_a_plugin_is_answered_only_by_that_plugins_skill() {
        let skills = [skill("demo", None, "/h/.claude"), skill("demo", Some("acme"), "/h/.claude")];
        let cat = Catalog::new(&skills, Path::new("/h"), &History::default());
        let a = run(&cat, &session("/h/.claude", "load /acme:demo please", "demo"));
        assert_eq!(a.len(), 1, "one ask, counted on one row");
        assert_eq!((a[0].skill.as_str(), a[0].used), ("acme:demo", false), "the owner's own demo is not acme's");
        let a = run(&cat, &session("/h/.claude", "use the demo skill", "acme:demo"));
        assert_eq!((a.len(), a[0].skill.as_str(), a[0].used), (1, "demo", true), "a bare name: any demo answers");
    }

    #[test]
    fn a_bare_ask_means_the_skill_its_session_could_see() {
        let skills = [skill("demo", None, "/h/.claude-work"), skill("demo", Some("acme"), "/h/.claude")];
        let cat = Catalog::new(&skills, Path::new("/h"), &History::default());
        let a = run(&cat, &session("/h/.claude", "use the demo skill", "nothing"));
        assert_eq!(a[0].skill, "acme:demo", "the other account's own demo was not this session's to load");
    }
}
