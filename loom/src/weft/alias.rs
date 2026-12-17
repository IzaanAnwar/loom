//! Read aliases (spec §12.1): loom's older event types read as weft ops with the fields they have, so one read model
//! covers rows written before Weft and after. Nothing is backfilled or rewritten: old events stay as they are, and
//! the device cache (`weft::local`) folds them through these aliases on replay like any other event. New events are
//! written with weft names.
//!
//! | loom event | weft op | object |
//! |---|---|---|
//! | `decision.asked` | `ask.open` (kinds: decision → decision, approval → gate, review → review, command and task → task; `note` has no weft kind) | the decision |
//! | `decision.answered` | `ask.answer`, or `ask.relay` when an agent relayed it | the decision |
//! | `decision.superseded` | `ask.supersede` | the decision |
//! | `decision.done` / `decision.dropped` | `ask.close` / `ask.withdraw` | the decision |
//! | `decision.joined` | `ask.join` of the joining question into the decision | `<decision>/joined/<key>` |
//! | `decision.explain_asked` | `ask.explain` | the decision |
//! | `decision.reworded` | `ask.reword` | the decision |
//! | `rule.added` / `rule.confirmed` / `rule.retired` | `ruling.propose` / `ruling.confirm` / `ruling.retire` | the rule (its subject) |
//! | `msg.sent` | `msg.send` (kinds: fyi → inform, request, reply, handoff, status → status_query; `ack` has no weft kind) | `M-<seq>` |

use serde_json::{Value, json};

use crate::domain::event::ty;
use crate::domain::model::Event;

/// An older event read as a weft op.
#[derive(Debug, Clone, PartialEq)]
pub struct Aliased {
    pub op: &'static str,
    pub obj: String,
    pub body: Value,
}

fn s<'a>(ev: &'a Event, key: &str) -> Option<&'a str> {
    ev.data.get(key).and_then(Value::as_str)
}

/// The weft kind of a loom decision kind; `None` for `note` (new notes are messages).
pub fn ask_kind(decision_kind: &str) -> Option<&'static str> {
    Some(match decision_kind {
        "decision" => "decision",
        "approval" => "gate",
        "review" => "review",
        "command" | "task" => "task",
        _ => return None,
    })
}

/// The weft kind of a room message kind; `None` for `ack` (receipts replace acks).
pub fn msg_kind(room_kind: &str) -> Option<&'static str> {
    Some(match room_kind {
        "fyi" => "inform",
        "request" => "request",
        "reply" => "reply",
        "handoff" => "handoff",
        "status" => "status_query",
        _ => return None,
    })
}

/// The weft op an older event reads as, or `None` (not an aliased type, or a kind weft dropped).
pub fn read(ev: &Event) -> Option<Aliased> {
    let decision = || ev.decision_id.clone();
    let a = |op: &'static str, obj: String, body: Value| Some(Aliased { op, obj, body });
    match ev.kind.as_str() {
        ty::DECISION_ASKED => {
            let kind = ask_kind(s(ev, "kind").unwrap_or("decision"))?;
            let mut body = json!({"addressee": "role:owner", "kind": kind, "asker": ev.actor_id});
            for k in ["gate_for", "plan_sha256"] {
                if let Some(v) = ev.data.get(k).filter(|v| !v.is_null()) {
                    body[k] = v.clone();
                }
            }
            if let Some(w) = &ev.work_id {
                body["about"] = json!(format!("weft:work/{w}"));
            }
            a("ask.open", decision()?, body)
        }
        ty::DECISION_ANSWERED => {
            let relayed = ev.data.pointer("/from/relayed").and_then(Value::as_bool) == Some(true);
            let body = json!({"option": s(ev, "answer"), "by": ev.actor_id});
            a(if relayed { "ask.relay" } else { "ask.answer" }, decision()?, body)
        }
        ty::DECISION_SUPERSEDED => {
            a("ask.supersede", decision()?, json!({"option": s(ev, "answer"), "reason": s(ev, "reason"), "by": ev.actor_id}))
        }
        ty::DECISION_DONE => a("ask.close", decision()?, json!({"reason": s(ev, "reason")})),
        ty::DECISION_DROPPED => a("ask.withdraw", decision()?, json!({"reason": s(ev, "reason")})),
        ty::DECISION_JOINED => {
            let d = decision()?;
            let key = s(ev, "tool_use_id").or(s(ev, "ask_key")).map(str::to_string).unwrap_or_else(|| ev.id.clone());
            a("ask.join", format!("{d}/joined/{key}"), json!({"into": d, "question": s(ev, "question"), "asker": ev.actor_id}))
        }
        ty::DECISION_EXPLAIN => a("ask.explain", decision()?, json!({"note": s(ev, "note")})),
        ty::DECISION_REWORDED => {
            let mut body = json!({});
            for k in ["what", "ask", "unblocks"] {
                if let Some(v) = s(ev, k) {
                    body[k] = json!(v);
                }
            }
            a("ask.reword", decision()?, body)
        }
        ty::RULE_ADDED | ty::RULE_CONFIRMED | ty::RULE_RETIRED => {
            let op = match ev.kind.as_str() {
                ty::RULE_ADDED => "ruling.propose",
                ty::RULE_CONFIRMED => "ruling.confirm",
                _ => "ruling.retire",
            };
            let num = ev.subject.clone().or_else(|| ev.data.get("num").and_then(Value::as_i64).map(|n| format!("R-{n}")))?;
            let mut body = json!({"by": ev.actor_id});
            for k in ["source", "scope", "status"] {
                if let Some(v) = ev.data.get(k).filter(|v| !v.is_null()) {
                    body[k] = v.clone();
                }
            }
            a(op, num, body)
        }
        ty::MSG_SENT => {
            let kind = msg_kind(s(ev, "kind").unwrap_or("fyi"))?;
            a("msg.send", format!("M-{}", ev.seq), json!({"kind": kind, "to": s(ev, "to"), "text": s(ev, "text"), "from": ev.actor_id}))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::Ts;
    use crate::domain::model::Source;

    fn ev(kind: &str, data: Value) -> Event {
        Event {
            seq: 42,
            id: "01JFB3X7QK2V9D4M8N6P0R1S2T".into(),
            ts: "2026-12-17T09:00:00.000Z".parse::<Ts>().unwrap(),
            kind: kind.into(),
            actor_id: "agent:main".into(),
            session_id: None,
            run_id: None,
            work_id: Some("ENG-7".into()),
            decision_id: Some("D-12".into()),
            subject: None,
            outcome: None,
            data,
            source: Source::Cli,
            notify: false,
            to_session: None,
            delivered_at: None,
            dedupe: None,
        }
    }

    #[test]
    fn decision_events_read_as_ask_ops() {
        let open = read(&ev(ty::DECISION_ASKED, json!({"kind": "approval", "gate_for": "merge"}))).unwrap();
        assert_eq!((open.op, open.obj.as_str()), ("ask.open", "D-12"));
        assert_eq!(open.body["kind"], "gate");
        assert_eq!(open.body["addressee"], "role:owner");
        assert_eq!(open.body["about"], "weft:work/ENG-7");
        assert!(read(&ev(ty::DECISION_ASKED, json!({"kind": "note"}))).is_none(), "notes have no weft kind");
        let answer = read(&ev(ty::DECISION_ANSWERED, json!({"answer": "Approve"}))).unwrap();
        assert_eq!((answer.op, answer.body["option"].as_str()), ("ask.answer", Some("Approve")));
        let relayed = read(&ev(ty::DECISION_ANSWERED, json!({"answer": "b", "from": {"via": "cli", "actor": "x", "relayed": true}})));
        assert_eq!(relayed.unwrap().op, "ask.relay", "a relayed answer is unverified until confirmed");
        for (kind, op) in [
            (ty::DECISION_SUPERSEDED, "ask.supersede"),
            (ty::DECISION_DONE, "ask.close"),
            (ty::DECISION_DROPPED, "ask.withdraw"),
            (ty::DECISION_EXPLAIN, "ask.explain"),
            (ty::DECISION_REWORDED, "ask.reword"),
        ] {
            assert_eq!(read(&ev(kind, json!({}))).unwrap().op, op, "{kind}");
        }
        let joined = read(&ev(ty::DECISION_JOINED, json!({"ask_key": "k1", "question": "Ship?"}))).unwrap();
        assert_eq!((joined.op, joined.obj.as_str(), joined.body["into"].as_str()), ("ask.join", "D-12/joined/k1", Some("D-12")));
        assert!(read(&ev(ty::DECISION_STAGED, json!({}))).is_none(), "not every decision event is an op");
    }

    #[test]
    fn rules_and_messages_read_as_rulings_and_sends() {
        let mut added = ev(ty::RULE_ADDED, json!({"source": "never deploy on Fridays"}));
        added.subject = Some("R-9".into());
        let r = read(&added).unwrap();
        assert_eq!((r.op, r.obj.as_str(), r.body["source"].as_str()), ("ruling.propose", "R-9", Some("never deploy on Fridays")));
        assert_eq!(read(&ev(ty::RULE_CONFIRMED, json!({"num": 9}))).unwrap().op, "ruling.confirm");
        assert_eq!(read(&ev(ty::RULE_RETIRED, json!({"num": 9}))).unwrap().op, "ruling.retire");
        let m = read(&ev(ty::MSG_SENT, json!({"kind": "fyi", "to": "Umi", "text": "done"}))).unwrap();
        assert_eq!((m.op, m.obj.as_str(), m.body["kind"].as_str()), ("msg.send", "M-42", Some("inform")));
        assert!(read(&ev(ty::MSG_SENT, json!({"kind": "ack"}))).is_none(), "acks go");
        assert!(read(&ev(ty::WORK_CREATED, json!({}))).is_none());
    }
}
