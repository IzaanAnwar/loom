//! The hub's rows, as the store and the API see them. No SQL here (`store::hub` has it).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Ts;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Person {
    pub id: String,
    pub name: Option<String>,
    pub email: Option<String>,
    #[serde(skip)]
    pub issuer: Option<String>,
    #[serde(skip)]
    pub subject: Option<String>,
    pub created_at: Ts,
}

/// A laptop's token as the hub keeps it: never the token, only its hash (not serialized either).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaptopToken {
    pub id: String,
    pub person_id: String,
    pub name: String,
    #[serde(skip)]
    pub hash: String,
    pub created_at: Ts,
    pub last_used_at: Option<Ts>,
    pub revoked_at: Option<Ts>,
}

/// One shared fact. The laptop names the id (its event's id, so a retry is a no-op), the kind and the fields its
/// outbound rules allow; the hub sets `person_id` from the token that sent it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    pub id: String,
    #[serde(default)]
    pub person_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub at: Ts,
    #[serde(default)]
    pub data: Value,
}

/// One laptop item under an outcome, as its newest stage fact left it (`outcome_item`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemState {
    pub outcome_id: String,
    pub person_id: String,
    pub work_id: String,
    pub repo: Option<String>,
    pub stage: String,
    pub since: Ts,
    pub prs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub id: String,
    #[serde(skip)]
    pub num: i64,
    pub title: String,
    pub repo: Option<String>,
    pub assignee_id: Option<String>,
    pub created_by: String,
    pub created_at: Ts,
    pub assigned_at: Option<Ts>,
    pub jira_key: Option<String>,
    pub jira_status: Option<String>,
    pub closed_at: Option<Ts>,
    /// CER-726: a person closed it without shipping (`closed`) or cancelled it (`cancelled`), with why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<String>,
    /// Who closed or cancelled it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<String>,
    /// CER-638: the card's hub fields, sent to its assignee's laptop with it (the board reads them on its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<CardRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReservationKind {
    Migration,
    Area,
}

impl ReservationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ReservationKind::Migration => "migration",
            ReservationKind::Area => "area",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reservation {
    pub kind: ReservationKind,
    pub repo: String,
    pub key: String,
    pub person_id: String,
    pub branch: Option<String>,
    pub at: Ts,
}

/// CER-632: a laptop's public key as the hub hands it out, and what that laptop takes now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LaptopKey {
    pub token_id: String,
    pub person_id: String,
    pub public_key: String,
    pub secrets: bool,
    pub files: bool,
    pub updated_at: Ts,
    #[serde(default = "yes")]
    pub attachments: bool,
}

fn yes() -> bool {
    true
}

/// CER-632: one sealed copy for one recipient laptop: ciphertext and who and what it is, never the value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SealedCopy {
    pub send_id: String,
    pub to_token: String,
    pub to_person: String,
    pub from_person: String,
    pub from_key: String,
    pub kind: String,
    pub label: String,
    pub name: Option<String>,
    pub size: i64,
    pub nonce: String,
    pub ciphertext: String,
    pub created_at: Ts,
    pub expires_at: Ts,
}

/// CER-632: a send waiting for a laptop, without its ciphertext.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SealedWaiting {
    pub send_id: String,
    pub from_person: String,
    pub kind: String,
    pub label: String,
    pub name: Option<String>,
    pub size: i64,
    pub created_at: Ts,
    pub expires_at: Ts,
}

/// CER-632: the audit of one send: label, sender, recipient and times; never the value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SealedAudit {
    pub send_id: String,
    pub kind: String,
    pub label: String,
    pub from_person: String,
    pub to_person: String,
    pub size: i64,
    pub sent_at: Ts,
    pub taken_at: Option<Ts>,
    pub expired_at: Option<Ts>,
    #[serde(default)]
    pub withdrawn_at: Option<Ts>,
}

/// CER-638: the hub's own fields of a card, beside its outcome row.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CardRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub description: String,
    pub priority: String,
    pub target_date: Option<String>,
    pub release_notes: String,
    pub pause: Option<Value>,
    /// CER-646: a size (xs, s, m, l, xl).
    #[serde(default)]
    pub estimate: Option<String>,
    /// CER-646: a Jira story was asked for and the hub's sync makes it.
    #[serde(default)]
    pub jira_want: bool,
    /// CER-646: the hub made the card's Jira story (one linked by hand is not).
    #[serde(default)]
    pub jira_made: bool,
    /// CER-646: the cross-link text last written to the story's fenced hub section (or, after an upgrade, the text
    /// it would have had, so an upgrade writes nothing).
    #[serde(default)]
    pub jira_note: Option<String>,
    /// CER-646: Jira calls for this card failed this many times in a row; the sync tries it again after
    /// `jira_retry_at` (15 minutes, doubling to a day).
    #[serde(default)]
    pub jira_tries: i64,
    #[serde(default)]
    pub jira_retry_at: Option<Ts>,
}

/// CER-646: a comment on a card. A deleted one has no words left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardComment {
    pub id: String,
    pub card_id: String,
    pub by: String,
    pub at: Ts,
    pub body: String,
    pub edited_at: Option<Ts>,
    pub deleted_at: Option<Ts>,
}

/// CER-646: a link between two cards: `from_id` blocks `to_id`, or they relate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardLinkRow {
    pub from_id: String,
    pub to_id: String,
    pub kind: String,
    pub by: String,
    pub at: Ts,
}

/// CER-638: what a person did to a card on the hub.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardEvent {
    pub card_id: String,
    pub at: Ts,
    pub by: Option<String>,
    pub kind: String,
    pub text: String,
}

/// CER-638: a laptop item's newest stage, under a card or under none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonItem {
    pub person_id: String,
    pub work_id: String,
    pub outcome_id: Option<String>,
    pub repo: Option<String>,
    pub stage: String,
    pub since: Ts,
    pub title: Option<String>,
    pub root: bool,
}

/// CER-638: an owner question as its laptop shared it: its words, never its answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PersonDecision {
    pub person_id: String,
    pub decision: String,
    pub outcome_id: Option<String>,
    pub text: Option<String>,
    pub product: Option<String>,
    pub asked_at: Option<Ts>,
    pub answered_at: Option<Ts>,
}

impl PersonDecision {
    pub fn open(&self) -> bool {
        match (self.asked_at, self.answered_at) {
            (Some(a), Some(n)) => a > n,
            (Some(_), None) => true,
            _ => false,
        }
    }
}

/// CER-638: a laptop's newest snapshot of one thing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub person_id: String,
    pub kind: String,
    pub key: String,
    pub at: Ts,
    pub data: Value,
}
