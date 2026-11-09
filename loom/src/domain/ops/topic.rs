//! Topic claims (CER-200): "CER-88 audit", "the trademark scan fix". On 2026-11-06 a0 nearly repeated c56b's CER-88
//! audit because nothing said one was running. A session claims what it is on (`loom claim topic`), and every
//! research, review or QA subagent's headline is claimed for its run; a second session starting the same thing is
//! warned with who is on it. A warning, never a lock.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{HoldQuery, Reader, Tx};

/// Two topics whose words overlap this much (Jaccard) are the same when meaning search can't say.
const SAME_WORDS: f64 = 0.5;
/// Two topics this close in meaning (cosine of their vectors) are the same.
pub const SAME_MEANING: f32 = 0.86;
const MAX_CHARS: usize = 200;

/// Words that say what kind of work a topic is; two topics on one item clash only on the same kind.
const ACTIVITIES: &[(&str, &[&str])] = &[
    ("audit", &["audit", "audits", "auditing", "check", "checking"]),
    ("review", &["review", "reviews", "reviewing", "re-review"]),
    ("fix", &["fix", "fixes", "fixing", "bug", "hotfix", "patch"]),
    ("investigate", &["investigate", "investigating", "investigation", "debug", "debugging", "research", "why"]),
    ("qa", &["qa", "verify", "verification", "smoke", "e2e"]),
    ("build", &["build", "building", "implement", "implementing"]),
    ("release", &["release", "releasing", "tag", "deploy", "rollout"]),
];

const FILLER: &[&str] =
    &["the", "and", "for", "with", "from", "into", "this", "that", "its", "of", "on", "in", "a", "an"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Clash {
    pub hold: Hold,
    pub holder: Option<String>,
    /// "both CER-88 audit", "same words", "same meaning (0.91)".
    pub why: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Claimed {
    pub hold: Hold,
    pub clashes: Vec<Clash>,
}

fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !(c.is_alphanumeric() || c == '-'))
        .map(|w| w.trim_matches('-').to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

/// The items a topic names (`CER-88`, `cer 88`, `cer-88-audit`).
pub fn items(text: &str, prefix: &str) -> BTreeSet<String> {
    let p = prefix.to_lowercase();
    let ws = words(text);
    let mut out = BTreeSet::new();
    for (i, w) in ws.iter().enumerate() {
        let num = match w.strip_prefix(&p) {
            Some(rest) if rest.starts_with('-') => rest[1..].split('-').next().map(str::to_string),
            Some("") => ws.get(i + 1).cloned(),
            _ => None,
        };
        if let Some(n) = num.filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
            out.insert(format!("{prefix}-{n}"));
        }
    }
    out
}

fn activities(text: &str) -> BTreeSet<&'static str> {
    let ws = words(text);
    ACTIVITIES.iter().filter(|(_, forms)| ws.iter().any(|w| forms.contains(&w.as_str()))).map(|(a, _)| *a).collect()
}

fn content(text: &str, prefix: &str) -> BTreeSet<String> {
    let p = prefix.to_lowercase();
    let item = |w: &str| w == p || w.starts_with(&format!("{p}-")) || w.chars().all(|c| c.is_ascii_digit());
    words(text).into_iter().filter(|w| w.len() >= 3 && !FILLER.contains(&w.as_str()) && !item(w)).collect()
}

/// Why two topics are the same work, or None: they name the same item and the same kind of work (or one names no
/// kind), else their words overlap by half, else their meaning is `cos` close.
pub fn same(a: &str, b: &str, prefix: &str, cos: Option<f32>) -> Option<String> {
    let (ia, ib) = (items(a, prefix), items(b, prefix));
    let shared: Vec<&String> = ia.intersection(&ib).collect();
    if !shared.is_empty() {
        let (aa, ab) = (activities(a), activities(b));
        let both: Vec<&&str> = aa.intersection(&ab).collect();
        if let Some(act) = both.first() {
            return Some(format!("both {} {act}", shared[0]));
        }
        if aa.is_empty() || ab.is_empty() {
            return Some(format!("both on {}", shared[0]));
        }
        return None;
    }
    if !ia.is_empty() && !ib.is_empty() {
        return None;
    }
    let (wa, wb) = (content(a, prefix), content(b, prefix));
    let union = wa.union(&wb).count();
    if union > 0 && wa.intersection(&wb).count() as f64 / union as f64 >= SAME_WORDS && activities(a) == activities(b) {
        return Some("same words".to_string());
    }
    cos.filter(|c| *c >= SAME_MEANING).map(|c| format!("same meaning ({c:.2})"))
}

/// Other sessions' live topics that look like `text`; `meaning` gives the cosine between two texts when search's
/// vectors are there.
pub fn clashes(
    r: &dyn Reader,
    ctx: &Ctx,
    text: &str,
    session: Option<&str>,
    meaning: &dyn Fn(&str, &str) -> Option<f32>,
) -> Result<Vec<Clash>> {
    let mut out = Vec::new();
    for h in super::hold::live(r, ctx.now, &HoldQuery { kinds: vec![HoldKind::Topic], ..Default::default() })? {
        if session.is_some() && h.session_id.as_deref() == session {
            continue;
        }
        if let Some(why) = same(text, &h.value, &ctx.cfg.work.prefix, meaning(text, &h.value)) {
            let holder = super::hold::holder(r, &h)?;
            out.push(Clash { hold: h, holder, why });
        }
    }
    Ok(out)
}

/// Claims `text` for the caller's session (or the run it came from), with the clashes it has.
pub fn claim(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    text: &str,
    work: Option<&str>,
    run_id: Option<&str>,
    meaning: &dyn Fn(&str, &str) -> Option<f32>,
) -> Result<Claimed> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return Err(Error::usage("a topic needs words: `loom claim topic \"CER-88 audit\"`"));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(Error::usage(format!("a topic is at most {MAX_CHARS} characters")));
    }
    if let Some(what) = crate::domain::mask::credential_in(&text) {
        return Err(Error::refused(format!("this topic looks like it carries a credential ({what})")));
    }
    let session = ctx.session_id.clone();
    let work = match work {
        Some(w) => Some(super::need_work(&*tx, w)?.id),
        None => items(&text, &ctx.cfg.work.prefix).into_iter().find(|id| tx.work(id).ok().flatten().is_some()),
    };
    let mine = HoldQuery { kinds: vec![HoldKind::Topic], session_id: session.clone(), ..Default::default() };
    let existing = super::hold::live(&*tx, ctx.now, &mine)?
        .into_iter()
        .find(|h| h.value.eq_ignore_ascii_case(&text) && h.run_id.as_deref() == run_id);
    let clashes = clashes(&*tx, ctx, &text, session.as_deref(), meaning)?;
    let hold = match existing {
        Some(h) => h,
        None => super::hold::set(
            tx,
            ctx,
            &Hold {
                id: String::new(),
                kind: HoldKind::Topic,
                repo: None,
                value: text,
                label: None,
                session_id: session,
                run_id: run_id.map(str::to_string),
                work_id: work,
                branch: None,
                host: None,
                held_at: ctx.now,
                released_at: None,
                released_why: None,
            },
        )?,
    };
    Ok(Claimed { hold, clashes })
}

/// One line per clash, for a hook's context or the CLI.
pub fn warning(text: &str, clashes: &[Clash]) -> Option<String> {
    if clashes.is_empty() {
        return None;
    }
    let who: Vec<String> = clashes
        .iter()
        .map(|c| {
            let by = c.holder.as_deref().unwrap_or("someone");
            format!("{by} is on \"{}\" ({}, {} since {})", c.hold.value, c.why, c.hold.id, c.hold.held_at)
        })
        .collect();
    Some(format!(
        "loom: \"{text}\" looks like work already running: {}. Ask them before you start: `loom room ask --to <name> \"...\"`.",
        who.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_audit_twice() {
        let s = |a, b| same(a, b, "CER", None);
        assert_eq!(s("CER-88 audit", "Audit CER-88 email security in prod data").as_deref(), Some("both CER-88 audit"));
        assert_eq!(s("cer 88 audit", "CER-88 audit").as_deref(), Some("both CER-88 audit"));
        assert_eq!(s("CER-88", "CER-88 audit").as_deref(), Some("both on CER-88"), "a topic with no kind word");
        assert_eq!(
            s("CER-88 audit", "CER-88 fix the DKIM check"),
            Some("both CER-88 audit".into()),
            "check is an audit"
        );
        assert_eq!(s("CER-88 review", "CER-88 fix"), None, "same item, different work");
        assert_eq!(s("CER-88 audit", "CER-89 audit"), None, "different items");
        assert_eq!(s("trademark scan fix", "fix the trademark scan").as_deref(), Some("same words"));
        assert_eq!(s("trademark scan fix", "trademark scan review"), None, "same words, different work");
        assert_eq!(
            same("dns zone audit", "check delegation records", "CER", Some(0.9)).as_deref(),
            Some("same meaning (0.90)")
        );
        assert_eq!(same("dns zone audit", "pricing copy", "CER", Some(0.5)), None);
    }

    #[test]
    fn items_in_a_topic() {
        let got: Vec<String> = items("cer-88-audit and CER 12, cer-x", "CER").into_iter().collect();
        assert_eq!(got, vec!["CER-12", "CER-88"]);
    }
}
