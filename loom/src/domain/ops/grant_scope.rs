//! CER-588: scoped grants. The owner says who may do what on an answer (`loom decide scope D-n --who Nami --may
//! "read-only kubectl on QA"`), so another session can check a relayed "the owner said go" instead of trusting it: a
//! relayed answer that cites a scoped decision is refused when the scope doesn't cover the question it answers, with
//! the scope shown. And loom proposes standing rules from approvals the owner always gives.

use std::collections::BTreeMap;

use serde::Serialize;
use serde_json::{Value, json};

use super::{Ctx, emit, need_decision};
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

pub const DECISION_SCOPED: &str = "decision.scoped";

/// Who may act on an answer, and what it lets them do.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scope {
    pub decision: String,
    /// Session names or ids; `*` is anyone.
    pub who: Vec<String>,
    /// The action in the owner's words; a question it covers names every word of it that is not a filler word.
    pub may: String,
}

/// The owner scopes an answered decision (the owner's own act; an agent only under full access).
pub fn set(tx: &mut dyn Tx, ctx: &Ctx, id: &str, who: &[String], may: &str) -> Result<Scope> {
    let ctx =
        ctx.as_owner("who may act on an answer is the owner's to say: `loom decide scope` in your own terminal")?;
    let d = need_decision(&*tx, id)?;
    if who.is_empty() || may.trim().is_empty() {
        return Err(Error::usage("say who may act (--who NAME, or * for anyone) and what they may do (--may \"...\")"));
    }
    let data = json!({"who": who, "may": may.trim()});
    emit(tx, &ctx, ctx.event(DECISION_SCOPED).decision(&d.id).work(d.work_id.as_deref()).data(data))?;
    Ok(Scope { decision: d.id, who: who.to_vec(), may: may.trim().to_string() })
}

/// The newest scope the owner put on a decision.
pub fn of(r: &dyn Reader, id: &str) -> Result<Option<Scope>> {
    let ev = r.events(&EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![DECISION_SCOPED.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    Ok(ev.first().map(|e| Scope {
        decision: id.to_string(),
        who: e
            .data
            .get("who")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        may: e.data.get("may").and_then(Value::as_str).unwrap_or_default().to_string(),
    }))
}

const FILLER: [&str; 14] = ["a", "an", "the", "to", "on", "in", "for", "of", "and", "or", "with", "it", "only", "may"];

/// Review PR #106 r3 A-S4: the words a request may hold beyond the scope's own: articles, prepositions, pronouns and
/// asking words. Nothing that does anything.
const ALLOWED: &[&str] = &[
    "a", "an", "the", "to", "on", "in", "at", "for", "of", "and", "or", "then", "with", "from", "by", "as", "into",
    "please", "may", "can", "could", "should", "would", "i", "we", "me", "us", "my", "our", "you", "it", "this", "that",
    "is", "be", "run", "proceed", "now", "also", "first", "only", "just", "ok", "okay", "so",
];

/// A request's words, lower-cased: split at anything but letters, digits and `-` (so after `;`, `&&`, `|`, inside
/// quotes, URLs and flags too); a word of dashes alone is punctuation.
fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty() && !w.chars().all(|c| c == '-'))
        .map(str::to_string)
        .collect()
}

/// Whether the scope lets `session` (its names) do what `text` asks. Review PR #106 r3 A-S4: a word allow-list, no
/// guessing which words are actions. The session is named (or `*`), every meaningful word of the scope is in the
/// text, and every word of the text is the scope's own, a filler word (`ALLOWED`) or the session's name. Anything
/// else is refused, and the request becomes the owner's question.
pub fn covers(scope: &Scope, session_names: &[String], text: &str) -> bool {
    let who_ok = scope.who.iter().any(|w| w == "*" || session_names.iter().any(|n| n.eq_ignore_ascii_case(w)));
    let asked = tokens(text);
    let allowed = tokens(&scope.may);
    let names: Vec<String> = session_names.iter().flat_map(|n| tokens(n)).collect();
    let all_named = allowed.iter().filter(|w| !FILLER.contains(&w.as_str())).all(|w| asked.contains(w));
    let only_allowed =
        asked.iter().all(|w| allowed.contains(w) || ALLOWED.contains(&w.as_str()) || names.contains(w));
    who_ok && all_named && only_allowed
}

/// Review PR #106 r1 A-S3: the refusal when `source`'s owner answer would travel to a question (`text`, asked by
/// `session`) its scope doesn't cover: copied to a twin, taken by a pop-up as a re-ask, or relayed. None when the
/// source has no scope or the scope covers it.
pub fn transfer_refusal(r: &dyn Reader, source: &str, session: Option<&str>, text: &str) -> Result<Option<Error>> {
    let Some(scope) = of(r, source)? else { return Ok(None) };
    let names: Vec<String> =
        super::reask::handle_of(r, session)?.into_iter().chain(session.map(str::to_string)).collect();
    if covers(&scope, &names, text) {
        return Ok(None);
    }
    Ok(Some(Error::refused(format!(
        "{source}'s answer lets {} do \"{}\"; this question is not covered, so the answer doesn't carry to it. Ask the \
         owner (or the owner widens the scope: `loom decide scope {source} --who ... --may \"...\"`).",
        scope.who.join(", "),
        scope.may,
    ))))
}

/// The decision ids a relay's context cites (`D-n`).
pub fn cited(context: &str) -> Vec<String> {
    context
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| w.strip_prefix("D-").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
        .map(str::to_string)
        .collect()
}

/// A relayed answer to `d` that cites a scoped decision the scope doesn't cover: the refusal, naming the scope.
pub fn relay_refusal(r: &dyn Reader, d: &Decision, context: &str) -> Result<Option<Error>> {
    let text = format!("{} {}", d.what, d.ask);
    for c in cited(context).into_iter().filter(|c| *c != d.id) {
        if let Some(refused) = transfer_refusal(r, &c, d.asked_by_session.as_deref(), &text)? {
            return Ok(Some(Error::refused(format!(
                "{} {} asks something else: ask the owner for it.",
                refused.message, d.id
            ))));
        }
    }
    Ok(None)
}

/// A standing rule loom proposes: approvals of one kind of question the owner gave every time.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Proposal {
    /// The words those questions start with.
    pub pattern: String,
    pub times: usize,
    pub decisions: Vec<String>,
}

/// CER-588: kinds of approval the owner gave at least `min` times and never refused: the first three words of what
/// was asked, as a rule's `when` words could hold them.
pub fn proposals(r: &dyn Reader, min: usize) -> Result<Vec<Proposal>> {
    let answered = r.decisions(&DecisionQuery {
        states: vec![DecisionState::Answered, DecisionState::Done],
        kinds: vec![DecisionKind::Approval],
        ..Default::default()
    })?;
    let mut groups: BTreeMap<String, (usize, bool, Vec<String>)> = BTreeMap::new();
    for d in &answered {
        let key: String = d
            .what
            .to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty() && !w.bytes().all(|b| b.is_ascii_digit()))
            .take(3)
            .collect::<Vec<_>>()
            .join(" ");
        if key.is_empty() {
            continue;
        }
        let approved = d.answer.as_deref().is_some_and(super::proposal::approves);
        let g = groups.entry(key).or_insert((0, true, Vec::new()));
        g.0 += 1;
        g.1 &= approved;
        g.2.push(d.id.clone());
    }
    Ok(groups
        .into_iter()
        .filter(|(_, (n, all, _))| *n >= min && *all)
        .map(|(pattern, (times, _, decisions))| Proposal { pattern, times, decisions })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_covers_the_named_session_and_its_own_words_only() {
        let s = Scope { decision: "D-798".into(), who: vec!["Nami".into()], may: "read-only kubectl on QA".into() };
        let nami = vec!["Nami".to_string()];
        assert!(covers(&s, &nami, "Run read-only kubectl on QA?"));
        assert!(!covers(&s, &nami, "Run read-only kubectl get pods on QA?"), "a word the scope doesn't say");
        assert!(!covers(&s, &["Hoshi".to_string()], "Run read-only kubectl on QA?"), "another session");
        assert!(!covers(&s, &nami, "Restart the QA pods with kubectl?"), "not read-only");
        assert_eq!(cited("owner said go in D-798, see M-12"), vec!["D-798".to_string()]);
    }
}
