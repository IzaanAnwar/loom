//! The team envelope: one room message between laptops. It carries only what the sender's outbound rules let leave
//! (`team::rules`): who sent it, who it is for, its kind and text, the item it is about and the decision that covers
//! it, by id only. A decision's question or answer, a desk chat, a command, a file, a transcript or a secret never
//! rides in one: the type has no field for them, and `check` refuses a text that looks like a credential.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Ts;
use crate::error::{Error, Result};

/// What a team message is. `status` is a question about what the receiver works on: its laptop answers on its own
/// with the fields its outbound rules allow (`team::status`), never the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TeamKind {
    #[default]
    Fyi,
    Request,
    Reply,
    Ack,
    Handoff,
    Status,
}

impl TeamKind {
    pub const ALL: [TeamKind; 6] =
        [TeamKind::Fyi, TeamKind::Request, TeamKind::Reply, TeamKind::Ack, TeamKind::Handoff, TeamKind::Status];

    pub fn as_str(self) -> &'static str {
        match self {
            TeamKind::Fyi => "fyi",
            TeamKind::Request => "request",
            TeamKind::Reply => "reply",
            TeamKind::Ack => "ack",
            TeamKind::Handoff => "handoff",
            TeamKind::Status => "status",
        }
    }

    pub fn parse(s: &str) -> Option<TeamKind> {
        TeamKind::ALL.into_iter().find(|k| k.as_str().eq_ignore_ascii_case(s.trim()))
    }
}

/// A sender: a person (their `[self]` id on their own laptop, the id the hub signs them in as) and, when a session
/// sent it, that session's room name there.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Address {
    pub person: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

impl Address {
    /// `person`, or `person/session`: how `--to` names it.
    pub fn label(&self) -> String {
        match &self.session {
            Some(s) => format!("{}/{s}", self.person),
            None => self.person.clone(),
        }
    }

    /// `person` or `person/session`, each part a short name (letters, digits, `-`, `_`, `.`).
    pub fn parse(spec: &str) -> Option<Address> {
        let (person, session) = match spec.trim().split_once('/') {
            Some((p, s)) => (p, Some(s)),
            None => (spec.trim(), None),
        };
        let ok = |s: &str| {
            !s.is_empty() && s.chars().count() <= 64 && s.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c))
        };
        // A session is any name a session can take (`claim::check_session_name`, one source of truth); whether one
        // here has it is decided on delivery, which falls back to the orchestrator.
        let session_ok = |s: &str| crate::domain::ops::claim::check_session_name(s).is_ok();
        if !ok(person) || session.is_some_and(|s| !session_ok(s)) {
            return None;
        }
        Some(Address { person: person.to_string(), session: session.map(str::to_string) })
    }
}

/// One message between laptops. `id` is unique per sender and stable across retries: the hub and every receiver
/// keep an envelope once, however often it is sent or pulled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// A ULID the sending laptop gave it.
    pub id: String,
    pub from: Address,
    /// A person (their laptop's orchestrator reads it) or one of their sessions.
    pub to: Address,
    pub kind: TeamKind,
    pub text: String,
    /// The item it is about (`ITEM-n`): an id that means the same on both boards once the team board shares it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    /// The label the sender shows `work` with after `loom work rekey` (`OPS-1` for `ITEM-1`), for people to read.
    /// `work` stays the first id, which every match uses; a laptop that predates labels ignores this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_label: Option<String>,
    /// What the sender reads in an answer beyond the first shape (`ACCEPTS_ITEM_LABELS`): a status answer carries
    /// item labels only to a laptop that asked with it, so one that predates them is never sent a field it refuses.
    /// Read, it keeps only the capabilities this binary reads (`CAPABILITIES`): the hub passes on a question with
    /// what it can check in the answer, so a capability newer than the hub never brings back a field it refuses.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "known_capabilities")]
    pub accepts: Vec<String>,
    /// The sender's decision that covers it (`D-n`, its id only): "the owner approved this" as a checkable reference
    /// on the sender's board, never the decision's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covered_by: Option<String>,
    /// The envelope it answers (`reply`, `ack`, a status answer).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// Kind-specific fields, each from a fixed shape: a handoff's branches and PRs, a status answer's allowed fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
    /// The shared board item it is about. Apart from `work`, so a laptop that predates the shared board still reads
    /// the envelope.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_work: Option<crate::contract::SharedId>,
    pub sent_at: Ts,
}

/// The capability a status question carries when its laptop reads item labels in the answer's rows.
pub const ACCEPTS_ITEM_LABELS: &str = "item_labels";

/// Every capability this binary reads in an answer.
pub const CAPABILITIES: &[&str] = &[ACCEPTS_ITEM_LABELS];

fn known_capabilities<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Vec<String>, D::Error> {
    let named = Vec::<String>::deserialize(d)?;
    Ok(named.into_iter().filter(|c| CAPABILITIES.contains(&c.as_str())).collect())
}

/// A team message's text is at most this long, as a room message is.
pub const MAX_TEXT: usize = crate::domain::ops::msg::MAX_CHARS;

impl Envelope {
    /// What both ends check before they keep or send it: an id, the addresses, a text of the room's size with no
    /// credential in it, ids where ids go.
    pub fn check(&self) -> Result<()> {
        if self.id.trim().is_empty() || self.id.len() > 64 {
            return Err(Error::usage("a team envelope needs an id of at most 64 characters"));
        }
        for a in [&self.from, &self.to] {
            if Address::parse(&a.label()).as_ref() != Some(a) {
                return Err(Error::usage("a team envelope's sender or recipient is not a person or person/session"));
            }
        }
        // Every header is checked like the text; errors never repeat what was refused.
        let headers = [Some(&self.id), Some(&self.from.person), self.from.session.as_ref(), Some(&self.to.person)]
            .into_iter()
            .chain([self.to.session.as_ref(), self.work.as_ref(), self.work_label.as_ref()])
            .chain([self.covered_by.as_ref(), self.reply_to.as_ref()])
            .flatten()
            .chain(&self.accepts);
        for h in headers {
            if let Some(what) = crate::domain::mask::credential_in(h) {
                return Err(Error::refused(format!(
                    "a team envelope's header looks like it carries a credential ({what}); loom never moves secrets"
                )));
            }
        }
        if self.text.trim().is_empty() && self.kind != TeamKind::Status {
            return Err(Error::usage("a team message needs text"));
        }
        if self.text.chars().count() > MAX_TEXT {
            return Err(Error::usage(format!("a team message is at most {MAX_TEXT} characters")));
        }
        if let Some(what) = crate::domain::mask::credential_in(&self.text) {
            return Err(Error::refused(format!(
                "this team message looks like it carries a credential ({what}); loom never moves secrets"
            )));
        }
        let shaped = |v: &Option<String>, prefix: &str| {
            v.as_deref().is_none_or(|x| {
                crate::domain::item_key::id_shaped(x)
                    && (prefix.is_empty() || x.split_once('-').is_some_and(|(p, _)| p == prefix))
            })
        };
        if !shaped(&self.work, "") || !shaped(&self.work_label, "") || !shaped(&self.covered_by, "D") {
            return Err(Error::usage(
                "an envelope's work and work_label are item ids (ITEM-n) and covered_by a decision id (D-n), each at \
                 most 64 characters",
            ));
        }
        if self.work_label.is_some() && self.work.is_none() {
            return Err(Error::usage("an envelope's work_label is the label of its work"));
        }
        let word = |a: &String| {
            !a.is_empty() && a.len() <= 32 && a.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        if self.accepts.len() > 8 || !self.accepts.iter().all(word) {
            return Err(Error::usage("an envelope's accepts names at most 8 capabilities (snake_case words)"));
        }
        if self.reply_to.as_deref().is_some_and(|r| r.trim().is_empty() || r.len() > 64) {
            return Err(Error::usage("an envelope's reply_to is another envelope's id"));
        }
        self.check_detail()
    }

    /// Each kind's detail has one fixed shape, and every string in it is checked like the text: a
    /// hand-over's branches and PRs, an ack's acceptance, a reply's request status, a status answer's fields. Nothing
    /// else rides along.
    fn check_detail(&self) -> Result<()> {
        let Some(d) = &self.detail else { return Ok(()) };
        let shaped = match self.kind {
            TeamKind::Handoff => serde_json::from_value::<HandoffShape>(d.clone()).is_ok(),
            TeamKind::Ack => serde_json::from_value::<AckShape>(d.clone()).is_ok(),
            TeamKind::Reply => serde_json::from_value::<ReplyShape>(d.clone())
                .is_ok_and(|r| crate::domain::ops::request::Status::parse(&r.status).is_some()),
            TeamKind::Status => {
                self.reply_to.is_some() && serde_json::from_value::<super::rules::StatusAnswer>(d.clone()).is_ok()
            }
            TeamKind::Fyi | TeamKind::Request => false,
        };
        if !shaped {
            // The shape is named, never the refused content (it would land in agent-readable events).
            return Err(Error::usage(format!(
                "a team {}'s detail is not the shape that kind carries",
                self.kind.as_str()
            )));
        }
        let mut strings = Vec::new();
        collect_strings(d, &mut strings);
        for s in strings {
            if s.chars().count() > MAX_TEXT {
                return Err(Error::usage("a team envelope's detail holds a string over the size of a message"));
            }
            if let Some(what) = crate::domain::mask::credential_in(s) {
                return Err(Error::refused(format!(
                    "this team message's detail looks like it carries a credential ({what}); loom never moves secrets"
                )));
            }
        }
        Ok(())
    }
}

/// A hand-over's detail: the branches and PRs whose claims move on accept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffShape {
    #[serde(default)]
    pub branches: Vec<String>,
    #[serde(default)]
    pub prs: Vec<String>,
    /// The item's title, so the receiver's board can make it on accept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The item's handoff note on the sender's board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The sender's worktree folder name (a hint, never a path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// The item's open asks on the sender's side (`M-n: text`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asks: Vec<String>,
}

/// An ack's detail: whether it accepts the hand-over it answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AckShape {
    pub accepted: bool,
}

/// A reply's detail: the status it gives the request it answers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplyShape {
    pub status: String,
}

fn collect_strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
    match v {
        Value::String(s) => out.push(s),
        Value::Array(a) => a.iter().for_each(|x| collect_strings(x, out)),
        Value::Object(o) => o.iter().for_each(|(k, x)| {
            out.push(k);
            collect_strings(x, out)
        }),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Envelope {
        Envelope {
            id: "01JX0000000000000000000000".into(),
            from: Address { person: "acme-ana".into(), session: Some("Kaze".into()) },
            to: Address { person: "acme-bob".into(), session: None },
            kind: TeamKind::Fyi,
            text: "heads-up: the qa lock is mine until noon".into(),
            work: Some("ENG-12".into()),
            work_label: None,
            accepts: vec![],
            covered_by: Some("D-4".into()),
            reply_to: None,
            detail: None,
            shared_work: None,
            sent_at: "2026-11-26T10:00:00Z".parse().unwrap(),
        }
    }

    #[test]
    fn an_envelope_round_trips_and_checks() {
        let e = env();
        e.check().unwrap();
        let back: Envelope = serde_json::from_str(&serde_json::to_string(&e).unwrap()).unwrap();
        assert_eq!(back, e);
    }

    #[test]
    fn addresses_are_person_or_person_slash_session() {
        assert_eq!(Address::parse("acme-bob/Sora").unwrap().label(), "acme-bob/Sora");
        assert_eq!(Address::parse("acme-bob").unwrap().session, None);
        assert!(Address::parse("acme bob").is_none());
        assert!(Address::parse("/Sora").is_none());
        assert!(Address::parse("acme-bob/").is_none());
    }

    #[test]
    fn a_secret_or_a_wrong_id_never_rides() {
        let mut e = env();
        e.text = "token ghp_abcdefghijklmnopqrstuvwxyz012345".into();
        assert!(e.check().unwrap_err().message.contains("credential"));
        let mut e = env();
        e.covered_by = Some("approve it".into());
        assert!(e.check().is_err());
        let mut e = env();
        e.work = Some("ENG-12 and more".into());
        assert!(e.check().is_err());
        let mut e = env();
        e.work_label = Some("OPS-12 ghp_abcdefghijklmnopqrstuvwxyz012345".into());
        assert!(e.check().is_err());
        let mut e = env();
        e.accepts = vec!["Item Labels".into()];
        assert!(e.check().is_err());
        let mut e = env();
        (e.work_label, e.accepts) = (Some("OPS-12".into()), vec![ACCEPTS_ITEM_LABELS.into()]);
        e.check().unwrap();
    }

    /// S27: `accepts` is the one way an answer grows past its first shape, so every reader (a laptop, and the hub
    /// that checks the answer on its way back) keeps only the capabilities it reads. A capability newer than the hub
    /// is dropped from the question there, so no answer ever carries a field the hub would refuse.
    #[test]
    fn a_reader_keeps_only_the_capabilities_it_reads() {
        let mut q = serde_json::to_value(Envelope { kind: TeamKind::Status, ..env() }).unwrap();
        q["accepts"] = serde_json::json!(["later_thing", ACCEPTS_ITEM_LABELS, "Not A Word"]);
        let read: Envelope = serde_json::from_value(q).unwrap();
        assert_eq!(read.accepts, vec![ACCEPTS_ITEM_LABELS.to_string()]);
        read.check().unwrap();
    }

    /// S27: a status answer has one fixed shape: a field the asker never accepted is refused, never read past.
    #[test]
    fn a_status_answer_with_a_field_nobody_asked_for_is_refused() {
        let answer = |detail: Value| Envelope {
            kind: TeamKind::Status,
            reply_to: Some("q".into()),
            detail: Some(detail),
            ..env()
        };
        answer(serde_json::json!({"items": [{"id": "ITEM-1", "label": "OPS-1", "title": "t", "stage": "building"}]}))
            .check()
            .unwrap();
        for extra in [
            serde_json::json!({"items": [], "later": true}),
            serde_json::json!({"items": [{"id": "ITEM-1", "title": "t", "stage": "building", "later": 1}]}),
            serde_json::json!({"presence": [{"session": "Kaze", "status": "busy", "mood": "fine"}]}),
            serde_json::json!({"usage": [{"window": "5h", "pct": 1.0, "reset": "soon"}]}),
        ] {
            assert!(answer(extra.clone()).check().is_err(), "{extra}");
        }
    }
}
