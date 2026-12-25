//! The town's operation arguments (CONTRACT.md "The town"). Its answers are `domain::town::view`'s types.

use serde::{Deserialize, Serialize};

use crate::domain::town::view::Cursor;

/// `town.next`: the ops after `cursor`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownNextArgs {
    pub cursor: Cursor,
}

/// `town.pin`: the owner puts a session's home on a lot of its district.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownPinArgs {
    pub resident: String,
    pub district: String,
    pub x: f64,
    pub z: f64,
}

/// `town.unpin` and `town.plaque`: one resident.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownResidentArgs {
    pub resident: String,
}

/// `town.route`: where a letter to `to` would go.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownRouteArgs {
    pub to: String,
}

/// `town.say`: the owner's letter.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownSayArgs {
    pub to: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// `town.receipts`: one letter's deliveries.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownLetterArgs {
    pub letter: String,
}

/// `town.law.make`: a kind of ask becomes a law; `from` the open asks of that kind it answers.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownLawMakeArgs {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<String>,
}

/// `town.answer`: the owner answers a plain ask at the door with one of its own buttons.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownAnswerArgs {
    pub id: String,
    pub answer: String,
}

/// `town.law.revoke`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TownLawArgs {
    pub law: String,
}
