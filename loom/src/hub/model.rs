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
