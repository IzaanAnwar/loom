//! Write inputs, shared by the CLI and the `/api` request bodies.

use serde::{Deserialize, Serialize};

use super::model::*;

/// `work new` and `POST /api/work`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkCreate {
    pub title: String,
    pub body_md: String,
    #[serde(rename = "type")]
    pub kind: Option<WorkType>,
    pub repo: Option<String>,
    pub areas: Vec<String>,
    pub priority: Option<Priority>,
    pub risk: Option<Risk>,
    pub parent_id: Option<String>,
    pub accountable_id: Option<String>,
    /// backlog or todo (default todo).
    pub state: Option<WorkState>,
    /// Default next; now is the owner's (agents' items wait on the Planned page until promoted).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub horizon: Option<Horizon>,
    pub blocked_by: Vec<String>,
    pub domains: Vec<String>,
    pub proofs: Vec<String>,
    pub ext_source: Option<ExtSource>,
    pub ext_ref: Option<String>,
}

/// `work edit` and `PATCH /api/work/:id`. Absent fields stay as they are; lists replace. `repo`,
/// `parent_id` and `accountable_id` clear with `null` or ""; a cleared accountable owner is the [self] human.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkEdit {
    pub title: Option<String>,
    pub body_md: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<WorkType>,
    #[serde(deserialize_with = "clearable", skip_serializing_if = "Option::is_none")]
    pub repo: Option<Option<String>>,
    pub areas: Option<Vec<String>>,
    pub priority: Option<Priority>,
    pub risk: Option<Risk>,
    #[serde(deserialize_with = "clearable", skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<Option<String>>,
    #[serde(deserialize_with = "clearable", skip_serializing_if = "Option::is_none")]
    pub accountable_id: Option<Option<String>>,
    pub blocked_by: Option<Vec<String>>,
    pub domains: Option<Vec<String>>,
    pub add_proofs: Vec<String>,
}

/// A present field, `null` included, is `Some`; an absent one falls back to the default `None`.
fn clearable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// `POST /api/work/:id/plan`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanRequest {
    pub horizon: Horizon,
    /// The place within the horizon: lower first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<f64>,
}

/// `POST /api/work/:id/decompose`: the owner approves a plan proposal and its children are created.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecomposeRequest {
    pub decision: String,
}

/// `POST /api/roadmap/seen`: the owner has seen the plan changes up to this event.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SeenRequest {
    pub seq: i64,
}

/// `PUT /api/work/:id/handoff`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandoffRequest {
    pub body_md: String,
}

/// `POST /api/sessions/:id/messages`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageRequest {
    pub text: String,
}

/// `POST /api/planned/issues`: plan an untriaged GitHub issue as a new item linked to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanIssueRequest {
    pub issue: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<Horizon>,
}

/// `POST /api/planned/issues/park`: these refs, or every stale untriaged issue when empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ParkIssuesRequest {
    #[serde(default)]
    pub refs: Vec<String>,
}

/// `POST /api/work/:id/move`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MoveRequest {
    pub to: WorkState,
    /// Why: recorded on the move, shown with the stage it sets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Done without the evidence for it: the owner accepts it as done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accept: bool,
}

/// `POST /api/work/:id/comments`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentRequest {
    pub body_md: String,
    /// Also post it to the item's linked issue or PR (by `loom serve`, in the background).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirror: bool,
}

/// `PATCH /api/comments/:id`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentEdit {
    pub body_md: String,
}

/// `POST /api/decisions/:id/answer`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnswerRequest {
    pub answer: String,
    /// Where the owner gave it, when not on this page (a message, a link).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
}

/// `POST /api/decisions/:id/supersede`: the owner replaces a standing answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SupersedeRequest {
    pub answer: String,
    pub reason: String,
}

/// `POST /api/preview` and its reply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewRequest {
    pub body_md: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub html: String,
}

/// `decide ask`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionAsk {
    pub kind: DecisionKind,
    pub what: String,
    pub ask: String,
    pub unblocks: String,
    #[serde(default)]
    pub options: Vec<String>,
    pub gate_for: Option<GateFor>,
    pub work_id: Option<String>,
}

/// `run start`, and the runs hooks open for sessions and subagents.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunStart {
    pub kind: RunKind,
    pub work_id: Option<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    /// Record a queued run instead of refusing when a limit is full.
    #[serde(default)]
    pub queue: bool,
    /// Capacity and dependency checks; hooks recording an already running subagent pass false.
    pub enforce: bool,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub parent_run_id: Option<String>,
    pub model: Option<String>,
    pub cc_version: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub transcript_path: Option<String>,
    /// The queued run this start takes over (a builder start the queue let through).
    #[serde(default)]
    pub promote: Option<String>,
}

/// `evidence add`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvidenceAdd {
    pub work_id: String,
    pub kind: EvidenceKind,
    pub proof_n: Option<u32>,
    pub revision: Option<String>,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub body_md: String,
    /// False records a failure. A failing qa_verified (still a well-formed template) moves the item
    /// back to in_progress.
    pub ok: bool,
    #[serde(default)]
    pub flags: Vec<String>,
}

/// The decomposition plan file (`work decompose --plan plan.toml`), one `[[item]]` per child.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanFile {
    #[serde(rename = "item")]
    pub items: Vec<PlanFileItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanFileItem {
    /// Plan-local name other items use in `blocked_by`.
    pub key: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub repo: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<WorkType>,
    pub risk: Option<Risk>,
    pub priority: Option<Priority>,
    pub accountable: Option<String>,
    #[serde(default)]
    pub areas: Vec<String>,
    /// Plan keys or existing ids (CER-n).
    #[serde(default)]
    pub blocked_by: Vec<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub proofs: Vec<String>,
    /// The files the item will change, as globs over its repo (`work decompose --suggest` reads them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}
