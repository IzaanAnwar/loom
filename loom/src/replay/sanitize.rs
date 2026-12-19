//! What the measures read of an event, and nothing more: times and links stay (the event's own id and seq go); a
//! command keeps only the parts the polling rule reads (sleeps, CI watches and state reads with their targets, a
//! directory only as a key); message words and questions become keys that are equal when the words are; every
//! other field goes.
//! `event` gives the same result on its own output, so a fixture in this shape replays as the log it stands for.

use serde_json::{Map, Value, json};
use sha2::Digest;

use super::Known;
use crate::cli::hook::poll::essence;
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::domain::ops::msg::Kind;

/// The event types any measure reads; the rest of the log is skipped by the query.
pub const KINDS: &[&str] = &[
    ty::TOOL_BASH,
    ty::POLL_REFUSED,
    ty::GIT_PUSH,
    ty::WAIT_FIRE,
    ty::FILE_CHANGED,
    ty::TEST_RAN,
    ty::MSG_SENT,
    ty::MSG_RECEIVED,
    ty::MSG_ESCALATED,
    ty::SESSION_ENDED,
    ty::SESSION_UNREACHABLE,
    ty::RUN_ENDED,
    ty::RUN_LOST,
    ty::DECISION_ASKED,
    ty::DECISION_ANSWERED,
    ty::DECISION_SUPERSEDED,
    ty::DECISION_DONE,
    ty::DECISION_DROPPED,
    ty::DECISION_JOINED,
    ty::DECISION_WAITING,
    ty::OVERLAP_FOUND,
    ty::CLAIM_TAKE,
    ty::CLAIM_REFUSED,
    ty::CLAIM_HELD,
    ty::GIT_COMMIT,
];

/// `e` cut down to what the measures read.
pub fn event(e: &Event, known: &Known) -> Event {
    let d = &e.data;
    let (subject, data) = match e.kind.as_str() {
        ty::TOOL_BASH => {
            let cwd = text(d, "cwd").or_else(|| text(d, "dir"));
            let guarded = d.get("poll_guard").and_then(Value::as_bool) == Some(true);
            let data = if guarded { json!({"poll_guard": true}) } else { json!({}) };
            (e.subject.as_deref().map(|c| essence(c, cwd.as_deref())), data)
        }
        ty::GIT_PUSH => (None, pushed(d)),
        ty::SESSION_UNREACHABLE => (e.subject.clone(), unreachable(d)),
        ty::MSG_ESCALATED => (e.subject.clone(), json!({})),
        ty::MSG_SENT => (None, sent(e, known)),
        ty::MSG_RECEIVED => (None, received(d)),
        ty::DECISION_ASKED => {
            let ends = d.get("ends").cloned().unwrap_or(Value::Null);
            (None, json!({"question_key": words(e, known), "ends": ends, "call": call(e)}))
        }
        ty::DECISION_JOINED => (None, json!({"question_key": words(e, known), "call": call(e)})),
        ty::DECISION_ANSWERED | ty::DECISION_SUPERSEDED => (None, answer(d)),
        ty::OVERLAP_FOUND => (None, overlap(d)),
        ty::CLAIM_TAKE => {
            let mut data = json!({ "by": d.get("by"), "call": tool_call(d) });
            if let Some(k) = branch_key(d, "branch_key", d) {
                data["branch_key"] = json!(k);
            }
            if let Some(k) = commit_key(text(d, "commit"), d) {
                data["commit_key"] = json!(k);
            }
            (None, data)
        }
        ty::CLAIM_CONFLICT => (None, json!({"commit_key": commit_key(text(d, "commit"), d)})),
        ty::CLAIM_REFUSED => (None, json!({"by": d.get("by"), "reason": d.get("reason"), "call": tool_call(d)})),
        ty::CLAIM_HELD => (None, json!({"commit_key": commit_key(text(d, "commit"), d)})),
        ty::FILE_CHANGED => (None, json!({"call": tool_call(d)})),
        ty::GIT_COMMIT => (None, json!({"commit_key": commit_key(e.subject.clone(), d)})),
        ty::WAIT_FIRE => (None, text(d, "on").map_or(json!({}), |on| json!({"on": on}))),
        _ => (None, json!({})),
    };
    Event {
        seq: 0,
        id: String::new(),
        ts: e.ts,
        kind: e.kind.clone(),
        actor_id: e.actor_id.clone(),
        session_id: e.session_id.clone(),
        run_id: e.run_id.clone(),
        work_id: None,
        decision_id: e.decision_id.clone(),
        subject,
        // Whether a change was made at all: M9 counts only those that were.
        outcome: matches!(e.kind.as_str(), ty::FILE_CHANGED | ty::GIT_COMMIT).then(|| e.outcome.clone()).flatten(),
        data,
        source: e.source,
        notify: e.notify,
        to_session: e.to_session.clone(),
        delivered_at: e.delivered_at,
        dedupe: None,
    }
}

/// The words the question of decision event `e` had right after it, as `Known` has them, else as `e` says (an event
/// already sanitized, read without its decision).
fn words(e: &Event, known: &Known) -> Option<String> {
    let id = e.decision_id.as_deref()?;
    known.words_at(id, e.seq).map(str::to_string).or_else(|| text(&e.data, "question_key"))
}

/// The question-box call an ask or a join was shown in, as a key; `None` for one asked on the command line. A call
/// without its tool use id is the decision's own.
/// The tool call that made a change or claimed it, as a key: `call` once sanitized, else its `tool_use`.
fn tool_call(d: &Value) -> Option<String> {
    text(d, "call").or_else(|| text(d, "tool_use").map(|id| key(&id)))
}

/// A commit as a key on its first seven hex digits, the shortest form git prints (`git commit`'s own line), so the
/// commit a change made and the one the guard landed match: `commit_key` once sanitized, else the sha given.
fn commit_key(sha: Option<String>, d: &Value) -> Option<String> {
    text(d, "commit_key").or_else(|| sha.filter(|s| s.len() >= 7).map(|s| key(&s[..7])))
}

fn call(e: &Event) -> Option<String> {
    if let Some(call) = text(&e.data, "call") {
        return Some(call);
    }
    e.data.get("ask_key")?;
    let id = text(&e.data, "tool_use_id").or_else(|| e.decision_id.clone()).unwrap_or_default();
    Some(key(&id))
}

fn sent(e: &Event, known: &Known) -> Value {
    let d = &e.data;
    let msg = text(d, "msg").unwrap_or_else(|| format!("M-{}", e.seq));
    let subagent = match d.get("subagent").and_then(Value::as_bool) {
        Some(s) => s,
        None => e.run_id.as_ref().is_some_and(|r| known.subagent_runs.contains(r)),
    };
    let to_owner = d.get("to_owner").and_then(Value::as_bool).unwrap_or(false);
    json!({"kind": Kind::of(d.get("kind")).as_str(), "msg": msg, "subagent": subagent, "to_owner": to_owner})
}

/// Whether the owner was told (`owner_notice`, recorded since 19 Dec 2026; older events say nothing, and the measure
/// links them to a notice by time), and who clears it (`fixed_by`, when the record says).
fn unreachable(d: &Value) -> Value {
    let mut out = Map::new();
    let told = d.get("owner_told").and_then(Value::as_bool).or_else(|| d.get("owner_notice").map(Value::is_string));
    if let Some(told) = told {
        out.insert("owner_told".into(), told.into());
    }
    if let Some(by) = text(d, "fixed_by") {
        out.insert("fixed_by".into(), by.into());
    }
    out.into()
}

fn received(d: &Value) -> Value {
    let mut out = Map::new();
    for k in ["msg", "to_agent", "from_session", "from_agent", "from_actor"] {
        if let Some(v) = text(d, k) {
            out.insert(k.into(), v.into());
        }
    }
    let key = text(d, "text_key").or_else(|| text(d, "text").map(|t| key(&t)));
    out.insert("text_key".into(), key.into());
    out.into()
}

fn answer(d: &Value) -> Value {
    let flag = |top: &str, from: &str| {
        d.get(top)
            .and_then(Value::as_bool)
            .unwrap_or_else(|| d.get("from").and_then(|f| f.get(from)).and_then(Value::as_bool).unwrap_or(false))
    };
    let grant = d.get("grant").and_then(Value::as_bool).unwrap_or_else(|| d.get("on_behalf_of").is_some());
    json!({"relayed": flag("relayed", "relayed"), "grant": grant})
}

/// Which repository a push moved a head of; a push recorded before `changed` is taken to have moved one.
fn pushed(d: &Value) -> Value {
    let changed = d.get("changed").and_then(Value::as_bool).unwrap_or(true);
    json!({"repo": text(d, "repo"), "changed": changed})
}

/// How many of the two branches a session held.
fn overlap(d: &Value) -> Value {
    let held = |side: &str| d.get(side).and_then(|s| s.get("session")).is_some_and(Value::is_string);
    let held = d.get("held").cloned().unwrap_or_else(|| json!(u8::from(held("a")) + u8::from(held("b"))));
    let mut out = json!({ "held": held });
    for side in ["a", "b"] {
        let name = format!("{side}_key");
        if let Some(k) = branch_key(d.get(side).unwrap_or(&Value::Null), &name, d) {
            out[name] = json!(k);
        }
    }
    out
}

/// A branch as a key that tells branches apart without naming them: kept when `d` is already cut down (`key`).
fn branch_key(side: &Value, key_name: &str, d: &Value) -> Option<String> {
    text(d, key_name).or_else(|| side.get("branch").and_then(Value::as_str).map(key))
}

fn text(d: &Value, k: &str) -> Option<String> {
    d.get(k).and_then(Value::as_str).map(str::to_string)
}

/// A key equal for equal words, from which the words cannot be read back.
pub fn key(words: &str) -> String {
    sha2::Sha256::digest(words.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}
