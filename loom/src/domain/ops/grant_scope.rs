//! Scoped grants. The owner says who may act on an answer (`loom decide scope D-n --who Nami --may
//! "read-only kubectl on QA"`), so another session can check a relayed "the owner said go" instead of trusting it.
//! A scoped answer carries only to the very request the owner answered (its header and question,
//! ends trimmed), for the sessions the scope names; anything else, one character more included, is refused and
//! becomes the owner's question. `--may` is the owner's note of what it allows, shown in refusals. And loom proposes
//! standing rules from approvals the owner always gives.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ctx, emit, need_decision};
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, Reader, Tx};

pub const DECISION_SCOPED: &str = "decision.scoped";

mod pr_review;
use pr_review::ReviewTarget;
pub use pr_review::{permits_pr_review, set_pr_review};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewGrant {
    target: ReviewTarget,
    sessions: Vec<String>,
}

/// Who may act on an answer, and what it lets them do.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Scope {
    pub decision: String,
    /// Session names or ids; `*` is anyone.
    pub who: Vec<String>,
    /// What it allows, in the owner's words (shown, not matched).
    pub may: String,
    /// The request the owner answered, normalised (`request_key` of its what and question): the only one it covers.
    pub request: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_review: Option<ReviewGrant>,
}

/// A request as compared: only its ends trimmed. Case, punctuation and inner
/// spaces stay, since any of them can name another target (`report` and `report*`, `K` and `K`).
fn normalise(text: &str) -> String {
    text.trim().to_string()
}

/// The key of a request: its header (a decision's what) and its question, each normalised, as a JSON pair so no
/// text in one field can pass for the other (re-review r7 S1: a newline moved across the boundary).
pub fn request_key(what: &str, ask: &str) -> String {
    serde_json::to_string(&[normalise(what), normalise(ask)]).unwrap_or_default()
}

/// The owner scopes an answered decision (the owner's own act; an agent only under full access).
pub fn set(tx: &mut dyn Tx, ctx: &Ctx, id: &str, who: &[String], may: &str) -> Result<Scope> {
    save(tx, ctx, id, who, may, None)
}

fn save(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    id: &str,
    who: &[String],
    may: &str,
    pr_review: Option<ReviewGrant>,
) -> Result<Scope> {
    let ctx = ctx.as_owner_for(
        crate::owner::Act::Grant,
        &format!("let {} act on the answer to {id}: {}", who.join(", "), may.trim()),
        "who may act on an answer is the owner's to say: `loom decide scope` in your own terminal",
    )?;
    let d = need_decision(&*tx, id)?;
    if who.is_empty() || may.trim().is_empty() {
        return Err(Error::usage("say who may act (--who NAME, or * for anyone) and what they may do (--may \"...\")"));
    }
    let mut data = json!({"who": who, "may": may.trim()});
    if let Some(grant) = &pr_review {
        data["pr_review"] = json!(grant);
    }
    emit(tx, &ctx, ctx.event(DECISION_SCOPED).decision(&d.id).work(d.work_id.as_deref()).data(data))?;
    let request = request_key(&d.what, &d.ask);
    Ok(Scope { decision: d.id, who: who.to_vec(), may: may.trim().to_string(), request, pr_review })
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
    let Some(d) = r.decision(id)? else { return Ok(None) };
    let request = request_key(&d.what, &d.ask);
    Ok(ev.first().map(|e| Scope {
        request,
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
        pr_review: e.data.get("pr_review").and_then(|grant| serde_json::from_value(grant.clone()).ok()),
    }))
}

/// Whether the scope lets `session` (its names) act on `request` (`request_key` of the incoming what and question):
/// the session is named (or `*`) and the request is the very one the owner answered.
pub fn covers(scope: &Scope, session_names: &[String], request: &str) -> bool {
    let who_ok = scope.who.iter().any(|w| w == "*" || session_names.iter().any(|n| n.eq_ignore_ascii_case(w)));
    who_ok && scope.request == request
}

/// The refusal when `source`'s owner answer would travel to a question (`text`, asked by
/// `session`) its scope doesn't cover: copied to a twin, taken by a pop-up as a re-ask, or relayed. None when the
/// source has no scope or the scope covers it.
pub fn transfer_refusal(
    r: &dyn Reader,
    source: &str,
    session: Option<&str>,
    what: &str,
    ask: &str,
) -> Result<Option<Error>> {
    let Some(scope) = of(r, source)? else { return Ok(None) };
    let names: Vec<String> =
        super::reask::handle_of(r, session)?.into_iter().chain(session.map(str::to_string)).collect();
    if covers(&scope, &names, &request_key(what, ask)) {
        return Ok(None);
    }
    Ok(Some(Error::refused(format!(
        "{source}'s answer lets {} do \"{}\", for that very request only; this is another request (or another \
         session), so the answer doesn't carry to it. Ask the owner.",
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
    for c in cited(context).into_iter().filter(|c| *c != d.id) {
        if let Some(refused) = transfer_refusal(r, &c, d.asked_by_session.as_deref(), &d.what, &d.ask)? {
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

/// Kinds of approval the owner gave at least `min` times and never refused: the first three words of what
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
    fn a_scope_covers_the_named_session_and_its_own_request_only() {
        let request = request_key("Read-only kubectl on QA", "May I?");
        let s = Scope {
            decision: "D-798".into(),
            who: vec!["Nami".into()],
            may: "read-only kubectl".into(),
            request,
            pr_review: None,
        };
        let nami = vec!["Nami".to_string()];
        assert!(covers(&s, &nami, &request_key("  Read-only kubectl on QA ", "May I? ")));
        assert!(!covers(&s, &nami, &request_key("read-only KUBECTL on QA", "May I?")), "case");
        assert!(!covers(&s, &nami, &request_key("Read-only kubectl on QA*", "May I?")), "a wildcard");
        let (one, two) = (request_key("Heading\nDetail", "Question?"), request_key("Heading", "Detail\nQuestion?"));
        assert_ne!(one, two, "a newline moved across the boundary");
        assert!(!covers(&s, &nami, &request_key("Read-only kubectl on QA now", "May I?")), "one word more");
        assert!(!covers(&s, &["Hoshi".to_string()], &request_key("Read-only kubectl on QA", "May I?")), "who");
        assert_eq!(cited("owner said go in D-798, see M-12"), vec!["D-798".to_string()]);
    }
}
