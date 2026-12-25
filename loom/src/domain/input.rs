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
    /// No accountable person (D-724): the item stays unassigned instead of falling to the [self] human.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unassigned: bool,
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
/// `parent_id` and `accountable_id` clear with `null` or ""; a cleared accountable leaves the item unassigned (D-724).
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

/// `POST /api/render`: the board's asks and messages as HTML, many at once, each with an optional short preview.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderRequest {
    pub items: Vec<RenderItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderItem {
    pub text: String,
    /// The preview's length in characters of Markdown; it ends at a block, a table row or a list item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RenderedText {
    pub html: String,
    /// Present only when the text is longer than its cut.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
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

/// The decomposition plan file (`work decompose --plan plan.toml`), one `[[item]]` per child. LOOM-489 adds the
/// outcome (`[plan]`), phases and, per item, its kind, reviewer, second, estimate and outside lead time, which the
/// checks, the assignment and the forecast read (`domain::planning`). Empty additions leave a plan's hash as before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanFile {
    #[serde(default, skip_serializing_if = "PlanMeta::is_empty")]
    pub plan: PlanMeta,
    #[serde(default, rename = "phase", skip_serializing_if = "Vec::is_empty")]
    pub phases: Vec<PlanPhase>,
    #[serde(rename = "item")]
    pub items: Vec<PlanFileItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanMeta {
    /// The outcome in one sentence.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub outcome: String,
    /// The owner's words that started it, verbatim, so drift from them shows.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ask: String,
    /// `YYYY-MM-DD`, with `deadline_type` hard or soft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_type: Option<String>,
    /// Working days the outcome is worth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appetite_days: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_owner: Option<String>,
    /// Finding ids the owner accepted, each `id: reason` (never a structural one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepted: Vec<String>,
    /// Inherited vs right: each practice the plan keeps as it has always been done, why it is right here, and what
    /// the design would be from scratch.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub inherited: String,
}

impl PlanMeta {
    pub fn is_empty(&self) -> bool {
        *self == PlanMeta::default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanPhase {
    pub key: String,
    pub title: String,
    /// What is demonstrably true at its end (the checkpoint), and how it is shown: qa_journey, contract_test,
    /// demo or review.
    #[serde(default)]
    pub exit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
}

/// Low, likely and high, in working days.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Range3 {
    pub low: f64,
    pub likely: f64,
    pub high: f64,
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
    /// Plan keys or existing ids (ITEM-n).
    #[serde(default)]
    pub blocked_by: Vec<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub proofs: Vec<String>,
    /// The files the item will change, as globs over its repo (`work decompose --suggest` reads them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
    /// task (default), research, competitor, prereq (an outside party or a login, account or approval), risk or
    /// checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// A person id, or `agent`: who does the build. Default the accountable person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    /// A second person who can take the item over; required on the critical path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second: Option<String>,
    /// Effort, working days.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimate: Option<Range3>,
    /// Elapsed waiting on an outside party (a prereq or a decision), working days; uses nobody's capacity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_time: Option<Range3>,
    /// research and competitor: the question it answers, and where the answer comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// An existing child this plan item stands for (`ITEM-n`), so the plan covers the parent's children.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<String>,
}
