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

/// Whether the scope lets `session` (its names) do what `text` asks: the session is named (or `*`), and every
/// meaningful word of the action is in the text.
pub fn covers(scope: &Scope, session_names: &[String], text: &str) -> bool {
    let who_ok = scope.who.iter().any(|w| w == "*" || session_names.iter().any(|n| n.eq_ignore_ascii_case(w)));
    let t = text.to_lowercase();
    let words: Vec<String> = scope
        .may
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty() && !FILLER.contains(w))
        .map(str::to_string)
        .collect();
    who_ok && words.iter().all(|w| t.contains(w.as_str()))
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
    let names =
        super::reask::handle_of(r, d.asked_by_session.as_deref())?.into_iter().chain(d.asked_by_session.clone());
    let names: Vec<String> = names.collect();
    let text = format!("{} {}", d.what, d.ask);
    for c in cited(context).into_iter().filter(|c| *c != d.id) {
        let Some(scope) = of(r, &c)? else { continue };
        if !covers(&scope, &names, &text) {
            return Ok(Some(Error::refused(format!(
                "{c}'s answer lets {} do \"{}\"; {} asks something else, so it is not covered. Ask the owner for {} \
                 (or the owner widens the scope: `loom decide scope {c} --who ... --may \"...\"`).",
                scope.who.join(", "),
                scope.may,
                d.id,
                d.id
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
    fn a_scope_covers_the_named_session_and_the_action_words_only() {
        let s = Scope { decision: "D-798".into(), who: vec!["Nami".into()], may: "read-only kubectl on QA".into() };
        let nami = vec!["Nami".to_string()];
        assert!(covers(&s, &nami, "Run read-only kubectl get pods on QA?"));
        assert!(!covers(&s, &["Hoshi".to_string()], "Run read-only kubectl get pods on QA?"), "another session");
        assert!(!covers(&s, &nami, "Restart the QA pods with kubectl?"), "not read-only");
        assert_eq!(cited("owner said go in D-798, see M-12"), vec!["D-798".to_string()]);
    }
}
