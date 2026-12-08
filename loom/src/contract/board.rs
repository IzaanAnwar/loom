use serde::{Deserialize, Serialize};
use serde_json::Value;
use ulid::Ulid;

use crate::clock::Ts;
use crate::domain::model::{Horizon, Stage};
use crate::error::{Error, Result};

/// The colon keeps shared ids outside every configured local work prefix.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SharedId(Ulid);

impl SharedId {
    pub fn new() -> Self {
        Self(Ulid::generate())
    }
}

impl Default for SharedId {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Display for SharedId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "shared:{}", self.0)
    }
}

impl std::str::FromStr for SharedId {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        let parsed = value.strip_prefix("shared:").and_then(|id| Ulid::from_string(id).ok()).map(Self);
        parsed.filter(|id| id.to_string() == value).ok_or_else(|| Error::usage("expected shared:<ULID>"))
    }
}

impl TryFrom<String> for SharedId {
    type Error = String;

    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        value.parse::<Self>().map_err(|error| error.message)
    }
}

impl From<SharedId> for String {
    fn from(value: SharedId) -> Self {
        value.to_string()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharedItem {
    pub id: SharedId,
    pub title: String,
    pub body: String,
    pub parent: Option<SharedId>,
    pub assignee: Option<String>,
    pub horizon: Horizon,
    pub rank: i64,
    pub stage: Stage,
    pub labels: Vec<String>,
    pub comments: Vec<SharedComment>,
    pub history: Vec<HistoryEntry>,
    pub link: String,
    pub parts: Vec<AgentPart>,
    /// `cancelled` or `closed` once the item ended; a client drops a cancelled item from its board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
}

impl SharedItem {
    pub fn cancelled(&self) -> bool {
        self.ended.as_deref() == Some("cancelled")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SharedComment {
    pub id: String,
    pub author: String,
    pub body: String,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub field: String,
    pub old: Value,
    pub new: Value,
    pub actor: String,
    pub at: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentItemLink {
    pub laptop: String,
    pub local_id: String,
    pub shared_id: SharedId,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentPart {
    pub link: AgentItemLink,
    pub stage: Stage,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedDraft {
    pub title: String,
    pub body: String,
    pub parent: Option<SharedId>,
    pub assignee: Option<String>,
    pub labels: Vec<String>,
    /// Where it is planned; now when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<Horizon>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedOrder {
    pub id: SharedId,
    pub before: Option<SharedId>,
    pub horizon: Horizon,
}
