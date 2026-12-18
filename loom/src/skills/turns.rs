//! Sessions cut into the owner's turns: from one of his prompts to the next. Each turn knows which skills came in
//! during it, how many tool calls it took, whether work was thrown away, and whether his next prompt corrected it.
//! The asks are read here too: a prompt asking for a skill that does not come in within `ASK_WINDOW` prompts.

use std::collections::BTreeMap;

use serde::Serialize;

use super::asks::{AskHow, asked, line_at};
use super::catalog::{Catalog, Target};
use super::history::{Log, Session, Sessions, quote};
use crate::clock::Ts;
use crate::domain::ops::correction::correction;

/// The prompt that asks and the next two: a skill that came in by then was used.
pub const ASK_WINDOW: usize = 3;
/// A typed command and its prompt can carry the same second; an invocation this much before the ask still counts.
const SAME_MOMENT_MS: i64 = 5_000;

/// Openers that redirect the agent beyond loom's mistake-draft phrases (`ops::correction`), as the owner writes them:
/// he restates ("i meant", "i am asking"), forbids ("do not") or asks why. Matched like those, at the prompt's start.
const REDIRECTS: &[&str] = &[
    "i meant",
    "what i meant",
    "i mean",
    "i am asking",
    "i asked",
    "i already",
    "do not",
    "dont",
    "don't",
    "not what",
    "that's not",
    "thats not",
    "that is not",
    "why did",
    "why are you",
    "why is it",
    "dude",
    "you missed",
    "you forgot",
    "still not",
    "still broken",
];

/// The owner's prompt corrects or redirects what the agent just did.
pub fn corrects(prompt: &str) -> bool {
    if correction(prompt).is_some() {
        return true;
    }
    let p = prompt.trim_start().to_lowercase();
    REDIRECTS.iter().any(|o| p.starts_with(o) && p[o.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric()))
}

#[derive(Clone, Debug)]
pub struct Turn {
    pub session: String,
    pub project: String,
    pub at: Ts,
    /// Each skill that came in during the turn, and when it first did.
    pub skills: BTreeMap<Target, Ts>,
    /// When each tool call of the turn was made.
    pub calls: Vec<Ts>,
    /// When a command of the turn threw work away.
    pub reverts: Vec<Ts>,
    /// Its tool calls were read (a transcript); a session known only from loom's record has none.
    pub measured: bool,
    /// The owner's next prompt, when he wrote one.
    pub next: Option<String>,
    /// The next prompt reads as a correction ("no, …", "that's wrong", "stop").
    pub corrected: bool,
}

impl Turn {
    pub fn has(&self, t: &Target) -> bool {
        self.skills.contains_key(t)
    }

    /// When the turn's work starts to be `t`'s: when it came in, else the turn's start.
    fn from(&self, t: Option<&Target>) -> Ts {
        t.and_then(|t| self.skills.get(t)).copied().unwrap_or(self.at)
    }

    /// Tool calls made from when `t` came in on (all of them for `None`).
    pub fn calls_after(&self, t: Option<&Target>) -> usize {
        let from = self.from(t);
        self.calls.iter().filter(|c| **c >= from).count()
    }

    /// Work thrown away from when `t` came in on (anywhere in the turn for `None`).
    pub fn reverted_after(&self, t: Option<&Target>) -> bool {
        let from = self.from(t);
        self.reverts.iter().any(|r| *r >= from)
    }
}

/// A session's invocations, resolved and in time order.
pub fn resolved(cat: &Catalog, s: &Session) -> Vec<(Ts, Target)> {
    let mut v: Vec<(Ts, Target)> = s.uses.iter().filter_map(|u| cat.resolve(u).map(|t| (u.at, t))).collect();
    v.sort();
    v
}

pub fn turns(cat: &Catalog, sessions: &Sessions) -> Vec<Turn> {
    let mut out = Vec::new();
    for s in sessions.values().filter(|s| !s.prompts.is_empty()) {
        let uses = resolved(cat, s);
        for (i, p) in s.prompts.iter().enumerate() {
            let next = s.prompts.get(i + 1);
            let end = next.map(|n| n.at);
            let inside = |t: &Ts| *t >= p.at && end.is_none_or(|e| *t < e);
            let mut skills = BTreeMap::new();
            for (at, x) in uses.iter().filter(|(t, _)| inside(t)) {
                skills.entry(x.clone()).or_insert(*at);
            }
            out.push(Turn {
                session: s.id.clone(),
                project: s.project(),
                at: p.at,
                skills,
                calls: s.calls.iter().copied().filter(inside).collect(),
                reverts: s.reverts.iter().copied().filter(inside).collect(),
                measured: s.log != Log::Loom,
                next: next.map(|n| n.text.clone()),
                corrected: next.is_some_and(|n| corrects(&n.text)),
            });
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
    /// The line of his prompt that asks, masked and cut short.
    pub quote: String,
    pub used: bool,
    /// It had come into the session earlier, so it may still have been in context.
    pub loaded_before: bool,
}

/// Every ask in the owner's prompts. One that names a plugin (`/plugin:name`) is answered only by that plugin's
/// skill; a bare name by any skill of that name, and it counts on the owner's own skill of that name first.
pub fn asks(cat: &Catalog, sessions: &Sessions) -> Vec<Ask> {
    let names = cat.short_names();
    let mut out = Vec::new();
    for s in sessions.values().filter(|s| !s.prompts.is_empty()) {
        let uses = resolved(cat, s);
        for (i, p) in s.prompts.iter().enumerate() {
            let end = s.prompts.get(i + ASK_WINDOW).map(|n| n.at);
            let from = Ts::from_unix_ms(p.at.unix_ms() - SAME_MOMENT_MS);
            for name in &names {
                let Some(a) = asked(&p.text, name) else { continue };
                let Some(target) = cat.asked_for(name, a.plugin.as_deref()) else { continue };
                let answers = |x: &Target| if a.plugin.is_some() { *x == target } else { cat.short_of(x) == *name };
                out.push(Ask {
                    skill: cat.id_of(&target),
                    at: p.at,
                    project: s.project(),
                    log: s.log,
                    how: a.how,
                    quote: quote(line_at(&p.text, a.at)),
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

    use super::{asks, corrects};
    use crate::skills::catalog::Catalog;
    use crate::skills::history::{Log, Prompt, Session, Sessions, Use, UseHow};
    use crate::skills::installed::{Origin, Skill};

    pub(crate) fn skill(name: &str, plugin: Option<&str>) -> Skill {
        Skill {
            id: plugin.map_or(name.to_string(), |p| format!("{p}:{name}")),
            name: name.into(),
            origin: if plugin.is_some() { Origin::Plugin } else { Origin::User },
            plugin: plugin.map(str::to_string),
            path: PathBuf::from(format!("/h/{}/{name}/SKILL.md", plugin.unwrap_or("own"))),
            description: String::new(),
            bytes: 0,
            author: None,
            license: None,
            copies: Vec::new(),
            text: String::new(),
        }
    }

    fn session(prompt: &str, invoked: &str) -> Sessions {
        let mut s = Session::new("s", Log::Claude);
        s.prompts.push(Prompt { at: "2026-11-01T09:00:00Z".parse().unwrap(), text: prompt.into() });
        s.uses.push(Use { at: "2026-11-01T09:00:10Z".parse().unwrap(), skill: invoked.into(), how: UseHow::Tool });
        Sessions::from([("s".to_string(), s)])
    }

    #[test]
    fn an_ask_naming_a_plugin_is_answered_only_by_that_plugins_skill() {
        let skills = [skill("demo", None), skill("demo", Some("acme"))];
        let cat = Catalog::new(&skills, Path::new("/h"), &[]);
        let a = asks(&cat, &session("load /acme:demo please", "demo"));
        assert_eq!(a.len(), 1, "one ask, counted on one row");
        assert_eq!((a[0].skill.as_str(), a[0].used), ("acme:demo", false), "the owner's own demo is not acme's");
        let a = asks(&cat, &session("use the demo skill", "acme:demo"));
        assert_eq!((a.len(), a[0].skill.as_str(), a[0].used), (1, "demo", true), "a bare name: any demo answers");
    }

    #[test]
    fn corrections_and_redirects() {
        for p in
            ["no, that's wrong", "stop", "I meant the other page", "do not touch the header", "dude.", "why did you"]
        {
            assert!(corrects(p), "{p}");
        }
        for p in ["nothing else for now", "donut chart please", "what is the update?", "doing well"] {
            assert!(!corrects(p), "{p}");
        }
    }
}
