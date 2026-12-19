//! Each laptop's team-room rules, refusing by default.
//!
//! Inbound, per sender and kind: `deliver` as data to the session it names, `hold` for the owner (no agent sees it
//! until the owner releases it), or `drop` with a notice. Defaults: a teammate's messages of every kind
//! are delivered as data; the owner's `team.asks` and `team.handoffs` switches hold requests and hand-overs instead;
//! anyone who is not a `[team]` member is dropped, whatever the rules say.
//!
//! Outbound: what may leave the laptop. Shared team items, presence, usage and team messages, each on by default
//! and each the owner's to turn off. Decisions, approvals, desk chats, commands, file contents, transcripts and
//! secrets never leave: they have no switch, the envelope has no field for them, and a config that tries to turn one
//! on is refused.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::envelope::{Envelope, TeamKind};
use crate::config::{ShareConfig, TeamConfig};
use crate::error::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Into the room, to the session it names (else this laptop's orchestrator), as a teammate's data.
    Deliver,
    /// Kept for the owner; nothing reaches an agent until the owner releases it.
    Hold,
    /// Not kept; the owner gets a notice that names the sender and the kind, never the text.
    Drop,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Deliver => "deliver",
            Action::Hold => "hold",
            Action::Drop => "drop",
        }
    }

    fn parse(s: &str) -> Option<Action> {
        [Action::Deliver, Action::Hold, Action::Drop].into_iter().find(|a| a.as_str().eq_ignore_ascii_case(s.trim()))
    }
}

/// What a known teammate's message of `kind` does when no rule names it: delivered as data. Requests and
/// hand-overs are held instead while the owner's switch for them is off (`ops::team::receive`).
pub fn default_action(_kind: TeamKind) -> Action {
    Action::Deliver
}

/// The inbound rules in force: who counts as a teammate, and the owner's overrides.
#[derive(Clone, Debug, Default)]
pub struct Inbound {
    known: BTreeSet<String>,
    /// (sender id or `*`, kind) → action.
    rules: BTreeMap<(String, TeamKind), Action>,
}

/// Why an envelope gets its action, in words for the owner's notice and the record.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    pub action: Action,
    pub why: String,
}

impl Inbound {
    /// From `[team]`: its members are the known senders; `[team.inbound.<id or *>] <kind> = "deliver|hold|drop"`.
    pub fn from_config(team: &TeamConfig) -> Result<Inbound> {
        let known: BTreeSet<String> = team.members.iter().map(|m| m.id.to_lowercase()).collect();
        let mut rules = BTreeMap::new();
        for (who, kinds) in &team.inbound {
            let who = who.trim().to_lowercase();
            if who != "*" && !known.contains(&who) {
                return Err(Error::usage(format!(
                    "[team.inbound.{who}] names no [team] member: a rule is for a teammate, or * for all of them"
                )));
            }
            for (kind, action) in kinds {
                let k = TeamKind::parse(kind).ok_or_else(|| {
                    Error::usage(format!(
                        "[team.inbound.{who}] {kind}: a kind is fyi, request, reply, ack, handoff or status"
                    ))
                })?;
                let a = Action::parse(action).ok_or_else(|| {
                    Error::usage(format!(
                        "[team.inbound.{who}] {kind} = {action:?}: an action is deliver, hold or drop"
                    ))
                })?;
                rules.insert((who.clone(), k), a);
            }
        }
        Ok(Inbound { known, rules })
    }

    /// What `env` does here. `answers_ours` says it replies to (or acks) an envelope this laptop sent: a reply or
    /// ack that answers nothing of ours is judged as the request it really is.
    pub fn decide(&self, env: &Envelope, answers_ours: bool) -> Verdict {
        let who = env.from.person.to_lowercase();
        if !self.known.contains(&who) {
            return Verdict { action: Action::Drop, why: format!("{} is not a [team] member", env.from.person) };
        }
        let kind = match env.kind {
            TeamKind::Reply | TeamKind::Ack if !answers_ours => TeamKind::Request,
            k => k,
        };
        if let Some(a) = self.rules.get(&(who.clone(), kind)) {
            return Verdict { action: *a, why: format!("the rule for {who}'s {}", kind.as_str()) };
        }
        if let Some(a) = self.rules.get(&("*".to_string(), kind)) {
            return Verdict { action: *a, why: format!("the rule for every teammate's {}", kind.as_str()) };
        }
        Verdict { action: default_action(kind), why: format!("the default for a teammate's {}", kind.as_str()) }
    }
}

/// What may leave this laptop. Only these four have a switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    /// Items being worked on (id, title, stage) in a status answer.
    pub items: bool,
    /// Which sessions are here and busy or idle.
    pub presence: bool,
    /// The usage windows' percent used.
    pub usage: bool,
    /// Team messages this laptop's sessions send.
    pub messages: bool,
}

/// What never leaves a laptop, whatever the config says.
pub const NEVER: [&str; 7] = ["decisions", "approvals", "desk", "commands", "files", "transcripts", "secrets"];

impl Share {
    pub fn from_config(s: &ShareConfig) -> Result<Share> {
        for (k, v) in &s.other {
            let named = NEVER.iter().any(|n| k.eq_ignore_ascii_case(n) || k.to_lowercase().starts_with(n));
            if named && v.as_bool() != Some(false) {
                return Err(Error::refused(format!(
                    "[team.share] {k}: {} never leave a laptop; only items, presence, usage and messages can be shared",
                    NEVER.join(", ")
                )));
            }
            if !named {
                return Err(Error::usage(format!(
                    "[team.share] {k} is not something loom shares: items, presence, usage, messages"
                )));
            }
        }
        Ok(Share { items: s.items, presence: s.presence, usage: s.usage, messages: s.messages })
    }
}

/// A session as a status answer shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresenceRow {
    pub session: String,
    pub status: String,
}

/// An item as a status answer shows it: `id` is its first id, for matching; `label` what its owner sees after
/// `loom work rekey`, sent only to a laptop that reads it (`ACCEPTS_ITEM_LABELS`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemRow {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub title: String,
    pub stage: String,
}

/// A usage window as a status answer shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageRow {
    pub window: String,
    pub pct: f64,
}

/// The answer to a status question: only the fields the outbound rules allow, each from a fixed shape, so nothing
/// else can ride along. A field added later travels only to a laptop whose question `accepts` it (as `label` does),
/// so every reader keeps this shape strict and refuses anything else.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presence: Option<Vec<PresenceRow>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<ItemRow>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Vec<UsageRow>>,
}

impl StatusAnswer {
    /// Keeps only what `share` allows.
    pub fn allowed(self, share: Share) -> StatusAnswer {
        StatusAnswer {
            presence: self.presence.filter(|_| share.presence),
            items: self.items.filter(|_| share.items),
            usage: self.usage.filter(|_| share.usage),
        }
    }

    /// The rows in the first shape, for a laptop that predates item labels.
    pub fn without_labels(mut self) -> StatusAnswer {
        for row in self.items.iter_mut().flatten() {
            row.label = None;
        }
        self
    }

    /// The answer as the asker reads it: who is live, what they work on, how much usage is left.
    pub fn text(&self, who: &str) -> String {
        let mut lines = vec![format!("{who}'s laptop:")];
        match &self.presence {
            None => lines.push("sessions: not shared".into()),
            Some(p) if p.is_empty() => lines.push("sessions: none live".into()),
            Some(p) => {
                let busy: Vec<&str> = p.iter().filter(|r| r.status == "busy").map(|r| r.session.as_str()).collect();
                let rest = p.len() - busy.len();
                let mut line = format!("sessions: {} live, {} busy", p.len(), busy.len());
                if !busy.is_empty() {
                    line.push_str(&format!(" ({})", busy.join(", ")));
                }
                if rest > 0 {
                    line.push_str(&format!(", {rest} idle"));
                }
                lines.push(line);
            }
        }
        match &self.items {
            None => lines.push("working on: not shared".into()),
            Some(i) if i.is_empty() => lines.push("working on: no item claimed".into()),
            Some(i) => {
                lines.push("working on:".into());
                lines.extend(
                    i.iter().map(|r| format!("  {} {} [{}]", r.label.as_ref().unwrap_or(&r.id), r.title, r.stage)),
                );
            }
        }
        match &self.usage {
            Some(u) if !u.is_empty() => {
                let parts: Vec<String> = u
                    .iter()
                    .map(|r| {
                        let w = match r.window.as_str() {
                            "five_hour" => "5h",
                            "seven_day" => "7d",
                            other => other,
                        };
                        format!("{w} {:.0}%", r.pct)
                    })
                    .collect();
                lines.push(format!("usage used: {}", parts.join(", ")));
            }
            Some(_) => {}
            None => lines.push("usage: not shared".into()),
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::super::envelope::Address;
    use super::*;
    use crate::config::SelfConfig;

    fn team(inbound: &[(&str, &[(&str, &str)])]) -> TeamConfig {
        TeamConfig {
            members: vec![SelfConfig { id: "acme-bob".into(), name: None, gh_login: None, aliases: vec![] }],
            inbound: inbound
                .iter()
                .map(|(w, ks)| (w.to_string(), ks.iter().map(|(k, a)| (k.to_string(), a.to_string())).collect()))
                .collect(),
            share: ShareConfig::default(),
        }
    }

    fn env(from: &str, kind: TeamKind) -> Envelope {
        Envelope {
            id: "e1".into(),
            from: Address { person: from.into(), session: None },
            to: Address { person: "acme-ana".into(), session: None },
            kind,
            text: "x".into(),
            work: None,
            work_label: None,
            accepts: vec![],
            covered_by: None,
            reply_to: None,
            detail: None,
            shared_work: None,
            sent_at: "2026-11-26T10:00:00Z".parse().unwrap(),
        }
    }

    #[test]
    fn defaults_deliver_every_kind_from_a_teammate_and_drop_strangers() {
        let rules = Inbound::from_config(&team(&[])).unwrap();
        let act = |from: &str, k| rules.decide(&env(from, k), false).action;
        for k in TeamKind::ALL {
            assert_eq!(act("acme-bob", k), Action::Deliver, "{}", k.as_str());
        }
        let v = rules.decide(&env("acme-bob", TeamKind::Reply), false);
        assert!(v.why.contains("request"), "a reply to nothing of ours is judged as a request: {}", v.why);
        assert_eq!(act("acme-eve", TeamKind::Fyi), Action::Drop, "unknown senders are dropped");
    }

    #[test]
    fn the_owners_rules_override_per_sender_and_kind_but_never_let_a_stranger_in() {
        let rules =
            Inbound::from_config(&team(&[("acme-bob", &[("request", "deliver")]), ("*", &[("fyi", "hold")])])).unwrap();
        assert_eq!(rules.decide(&env("acme-bob", TeamKind::Request), false).action, Action::Deliver);
        assert_eq!(rules.decide(&env("acme-bob", TeamKind::Fyi), false).action, Action::Hold);
        let rules = Inbound::from_config(&team(&[("*", &[("request", "hold")])])).unwrap();
        assert_eq!(rules.decide(&env("acme-bob", TeamKind::Request), false).action, Action::Hold, "hold per kind");
        assert!(Inbound::from_config(&team(&[("acme-eve", &[("fyi", "deliver")])])).is_err(), "no rule for a stranger");
        assert!(Inbound::from_config(&team(&[("*", &[("fyi", "welcome")])])).is_err());
    }

    #[test]
    fn nothing_on_the_never_list_can_be_shared() {
        let mut s = ShareConfig::default();
        assert_eq!(Share::from_config(&s).unwrap(), Share { items: true, presence: true, usage: true, messages: true });
        s.other.insert("decisions".into(), toml::Value::Boolean(true));
        assert!(Share::from_config(&s).unwrap_err().message.contains("never leave"));
        let mut s = ShareConfig::default();
        s.other.insert("transcripts".into(), toml::Value::Boolean(false));
        assert!(Share::from_config(&s).is_ok(), "saying no is fine");
        let share = Share { items: false, presence: true, usage: false, messages: true };
        let all = StatusAnswer {
            presence: Some(vec![]),
            items: Some(vec![ItemRow { id: "ENG-1".into(), label: None, title: "t".into(), stage: "building".into() }]),
            usage: Some(vec![UsageRow { window: "seven_day".into(), pct: 51.0 }]),
        };
        let kept = all.allowed(share);
        assert!(kept.presence.is_some() && kept.items.is_none() && kept.usage.is_none());
    }
}
