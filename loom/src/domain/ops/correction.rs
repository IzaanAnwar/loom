//! Learning from corrections (CER-487). When the owner's prompt reads as a correction ("no, that's wrong") right
//! after a tool call, loom drafts a mistake that points at that call: the tool_use id and the phrase that matched,
//! never the prompt or anyone's account of what went wrong (CER-152: a camera, not a diary). A draft is not a
//! mistake: the session confirms it (`loom mistake confirm MD-n`, recorded from the transcript as observed) or
//! drops it.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// The session's last tool call, as the PostToolUse hook saw it.
const LAST_CALL: &str = "last_call.";
/// A correction this long after the call is about something else.
const FRESH_SECS: i64 = 15 * 60;

/// Phrases that open a correction. Matched at the start of the prompt (after leading words like "hey,"), as whole
/// words, case aside; a question about the work ("no tests yet?") is not one.
const OPENERS: &[&str] = &[
    "no,",
    "no.",
    "nope",
    "that's wrong",
    "that is wrong",
    "thats wrong",
    "wrong",
    "not what i asked",
    "i said",
    "i told you",
    "you didn't",
    "you did not",
    "why did you",
    "don't do that",
    "do not do that",
    "stop",
    "undo",
    "revert that",
    "that broke",
    "you broke",
];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LastCall {
    pub tool_use_id: String,
    pub tool: String,
    pub at: Ts,
}

pub fn remember_call(tx: &mut dyn Tx, session: &str, call: &LastCall) -> Result<()> {
    tx.set_meta(&format!("{LAST_CALL}{session}"), &serde_json::to_string(call)?)
}

/// The phrase a prompt opens a correction with, if any.
pub fn correction(prompt: &str) -> Option<&'static str> {
    let p = prompt.trim_start().to_lowercase();
    let p =
        ["hey, ", "hey ", "um, ", "hmm, "].iter().fold(p.as_str(), |p, w| p.strip_prefix(w).unwrap_or(p)).to_string();
    OPENERS
        .iter()
        .copied()
        .find(|o| p.starts_with(o) && p[o.len()..].chars().next().is_none_or(|c| !c.is_alphanumeric()))
}

/// A draft mistake for the session's last tool call when `prompt` corrects it; its id (`MD-n`), once per call.
pub fn draft_from_prompt(tx: &mut dyn Tx, ctx: &Ctx, session: &str, prompt: &str) -> Result<Option<Draft>> {
    let Some(phrase) = correction(prompt) else { return Ok(None) };
    let Some(call) = tx.meta(&format!("{LAST_CALL}{session}"))?.and_then(|v| serde_json::from_str::<LastCall>(&v).ok())
    else {
        return Ok(None);
    };
    if ctx.now.secs_since(call.at) > FRESH_SECS {
        return Ok(None);
    }
    let data = json!({"session": session, "tool_use_id": call.tool_use_id, "tool": call.tool, "phrase": phrase});
    let ev = ctx
        .event(ty::MISTAKE_DRAFTED)
        .session(Some(session))
        .subject(call.tool_use_id.clone())
        .data(data)
        .dedupe(format!("{}:{}", ty::MISTAKE_DRAFTED, call.tool_use_id));
    Ok(emit(tx, ctx, ev)?.map(|e| Draft {
        id: format!("MD-{}", e.seq),
        session: session.to_string(),
        tool_use_id: call.tool_use_id,
        tool: call.tool,
        phrase: phrase.to_string(),
        at: e.ts,
    }))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub id: String,
    pub session: String,
    pub tool_use_id: String,
    pub tool: String,
    pub phrase: String,
    pub at: Ts,
}

/// Drafts nobody confirmed or dropped yet, newest first; `session` narrows to one session's.
pub fn open(r: &dyn Reader, session: Option<&str>) -> Result<Vec<Draft>> {
    let q =
        EventQuery { kinds: vec![ty::MISTAKE_DRAFTED.into(), ty::MISTAKE_DRAFT_CLOSED.into()], ..Default::default() };
    let mut drafts: Vec<Draft> = Vec::new();
    let mut closed = std::collections::BTreeSet::new();
    for e in r.events(&q)? {
        if e.kind == ty::MISTAKE_DRAFT_CLOSED {
            closed.insert(e.subject.unwrap_or_default());
            continue;
        }
        let s = |k: &str| e.data.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        drafts.push(Draft {
            id: format!("MD-{}", e.seq),
            session: s("session"),
            tool_use_id: s("tool_use_id"),
            tool: s("tool"),
            phrase: s("phrase"),
            at: e.ts,
        });
    }
    drafts.retain(|d| !closed.contains(&d.id) && session.is_none_or(|x| x == d.session));
    drafts.reverse();
    Ok(drafts)
}

pub fn need(r: &dyn Reader, id: &str) -> Result<Draft> {
    open(r, None)?
        .into_iter()
        .find(|d| d.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| Error::not_found("open mistake draft", id))
}

/// Closes a draft: `mistake` is the record a confirm made, none for a drop.
pub fn close(tx: &mut dyn Tx, ctx: &Ctx, id: &str, mistake: Option<&str>) -> Result<()> {
    let d = need(&*tx, id)?;
    let outcome = if mistake.is_some() { "confirmed" } else { "dropped" };
    let ev =
        ctx.event(ty::MISTAKE_DRAFT_CLOSED).subject(d.id.clone()).data(json!({"outcome": outcome, "mistake": mistake}));
    emit(tx, ctx, ev)?;
    Ok(())
}

/// The line the session reads after the owner's correction.
pub fn hint(d: &Draft) -> String {
    format!(
        "loom: the owner's \"{}\" may correct your last tool call ({} {}). If it was a mistake: `loom mistake confirm {} \
         --kind <kind>` records that call as it happened; if not: `loom mistake drop {}`.",
        d.phrase, d.tool, d.tool_use_id, d.id, d.id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrections_open_the_prompt() {
        assert_eq!(correction("No, that's wrong: revert it"), Some("no,"));
        assert_eq!(correction("that's wrong, the test still fails"), Some("that's wrong"));
        assert_eq!(correction("hey, you didn't run the tests"), Some("you didn't"));
        assert_eq!(correction("Stop. Wait for the review."), Some("stop"));
        assert_eq!(correction("now ship CER-12"), None);
        assert_eq!(correction("notes on the plan"), None, "a word starting with no is not no");
        assert_eq!(correction("stopwatch numbers look right"), None);
    }
}
