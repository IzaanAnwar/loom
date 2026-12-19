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
    /// The repo it belongs to (`app` or `acme/app`): the desktop's space for it. None on no repo's board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// When someone archived it: it leaves the board for the Archive page until restored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Ts>,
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
    /// The item's first id on its laptop, which the link matches by.
    pub local_id: String,
    /// What its laptop shows it as after `loom work rekey`, for people to read; left out when it never moved (an
    /// older laptop or hub sends or keeps none, and the item shows its id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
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

/// A shared item's Jira story: ask the hub's Jira sync for one (`story: true`) or take the ask
/// back (`false`), or link a story by its key (`key`; null unlinks). `expect_key` is the key the person saw.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedJira {
    pub id: SharedId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
    pub key: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
    pub expect_key: Option<Option<String>>,
}

/// A field that may be left out (None), null (Some(None)) or set (Some(Some(..))).
mod double_option {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<T: Serialize, S: Serializer>(value: &Option<Option<T>>, s: S) -> Result<S::Ok, S::Error> {
        value.as_ref().and_then(Option::as_ref).serialize(s)
    }

    pub fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
        Option::<T>::deserialize(d).map(Some)
    }
}

/// `shared.edit`: only the fields given change. `assignee`, `parent` and `repo` take null to clear; `labels` is the
/// whole new set. Every change lands in the item's history as old and new.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedEdit {
    pub id: SharedId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
    pub assignee: Option<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
    pub parent: Option<Option<SharedId>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "double_option")]
    pub repo: Option<Option<String>>,
}

/// `shared.comment`: a comment on a shared item, as the person this laptop is linked as.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedCommentArgs {
    pub id: SharedId,
    pub text: String,
}

/// `shared.archive`: archive (`true`) or restore (`false`). Archiving changes neither the stage nor the plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedArchive {
    pub id: SharedId,
    pub archived: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedOrder {
    pub id: SharedId,
    pub before: Option<SharedId>,
    pub horizon: Horizon,
}
