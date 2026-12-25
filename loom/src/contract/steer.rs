//! The owner's levers in the app: controls for sessions and their helpers, and an item's lifecycle.

use serde::{Deserialize, Serialize};

use crate::domain::model::{Horizon, Priority, WorkType};

/// `work.cancel` and `work.block`: one or more items, and why (required).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemsWhyArgs {
    pub ids: Vec<String>,
    pub reason: String,
}

/// `work.snooze`: hides items from Today and the stale list until `until` (`YYYY-MM-DD`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnoozeArgs {
    pub ids: Vec<String>,
    pub until: String,
}

/// `work.horizon`: plans items for a lane at its end.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HorizonArgs {
    pub ids: Vec<String>,
    pub horizon: Horizon,
}

/// `work.done`: marks an item done; refused without evidence it is done.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoneArgs {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `work.done.check`: whether an item may be marked done now, and what is missing when not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DoneCheck {
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
}

/// `work.new`: a local item for agents.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewWorkArgs {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_md: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<WorkType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<Horizon>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
}

/// `evidence.qa`: the owner's own QA check of an item, as the fields of `templates/verification.md`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QaArgs {
    pub id: String,
    pub ok: bool,
    /// The deployed commit checked; the item's newest merged one when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub environment: String,
    pub checks: String,
    pub result: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub links: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
}

/// What a bulk act did: the items it changed, and each it refused with why.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bulk {
    pub done: Vec<String>,
    pub failed: Vec<BulkFailure>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BulkFailure {
    pub id: String,
    pub why: String,
}

/// What a stop did: the process it signalled, if one ran, and the runs it ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stopped {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<i64>,
    pub runs: Vec<String>,
    /// For a helper with no process of its own: its session was told to stop it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told_session: bool,
    /// Why no process was signalled, when its session was told instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsignalled: Option<String>,
}

/// What starting a builder did: the tab it opened, else why not and the line to paste.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Started {
    pub id: String,
    pub dir: String,
    pub command: String,
    pub opened: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_opened: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paste: Option<String>,
}

/// `shared.archive.many`: archive (`true`) or restore (`false`) the shared items picked on Work, each in turn; the
/// answer lists each one done or refused (`Bulk`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedArchiveManyArgs {
    pub ids: Vec<crate::contract::SharedId>,
    pub archived: bool,
}
