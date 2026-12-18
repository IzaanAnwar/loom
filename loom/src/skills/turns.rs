//! Sessions cut into the owner's turns: from one of his prompts to the next. Each turn knows which skills came in
//! during it, how many tool calls it took, whether work was thrown away, and whether his next prompt corrected it.
//! The asks are read here too: a prompt asking for a skill that does not come in within `ASK_WINDOW` prompts.

use std::collections::BTreeSet;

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

pub struct Turn {
    pub session: String,
    pub project: String,
    pub at: Ts,
    pub skills: BTreeSet<Target>,
    pub calls: usize,
    pub reverted: bool,
    /// Its tool calls were read (a transcript); a session known only from loom's record has none.
    pub measured: bool,
    /// The owner's next prompt, when he wrote one.
    pub next: Option<String>,
    /// The next prompt reads as a correction ("no, …", "that's wrong", "stop").
    pub corrected: bool,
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
            out.push(Turn {
                session: s.id.clone(),
                project: s.project(),
                at: p.at,
                skills: uses.iter().filter(|(t, _)| inside(t)).map(|(_, x)| x.clone()).collect(),
                calls: s.calls.iter().filter(|t| inside(t)).count(),
                reverted: s.reverts.iter().any(inside),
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
    /// The short name he asked for.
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

pub fn asks(cat: &Catalog, sessions: &Sessions) -> Vec<Ask> {
    let names: BTreeSet<&str> = cat.skills.iter().map(|s| s.name.as_str()).collect();
    let mut out = Vec::new();
    for s in sessions.values().filter(|s| !s.prompts.is_empty()) {
        let uses: Vec<(Ts, String)> = resolved(cat, s).into_iter().map(|(t, x)| (t, cat.short_of(&x))).collect();
        for (i, p) in s.prompts.iter().enumerate() {
            let end = s.prompts.get(i + ASK_WINDOW).map(|n| n.at);
            let from = Ts::from_unix_ms(p.at.unix_ms() - SAME_MOMENT_MS);
            for name in &names {
                let Some((how, at)) = asked(&p.text, name) else { continue };
                let of = |n: &String| n == name;
                out.push(Ask {
                    skill: name.to_string(),
                    at: p.at,
                    project: s.project(),
                    log: s.log,
                    how,
                    quote: quote(line_at(&p.text, at)),
                    used: uses.iter().any(|(t, n)| of(n) && *t >= from && end.is_none_or(|e| *t < e)),
                    loaded_before: uses.iter().any(|(t, n)| of(n) && *t < from),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::corrects;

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
