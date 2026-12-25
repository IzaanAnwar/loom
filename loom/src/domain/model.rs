//! Rows and JSON shapes. Every `--json` and `/api` body is one of these types; `fixtures/` holds an
//! example of each, checked by `tests/fixtures.rs`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Ts;

macro_rules! str_enum {
    ($(#[$m:meta])* $name:ident { $($var:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum)]
        pub enum $name {
            $(#[serde(rename = $s)] #[value(name = $s)] $var),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$var),+];

            pub fn as_str(self) -> &'static str {
                match self { $($name::$var => $s),+ }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl std::str::FromStr for $name {
            type Err = crate::error::Error;
            fn from_str(s: &str) -> crate::error::Result<$name> {
                match s {
                    $($s => Ok($name::$var),)+
                    _ => Err(crate::error::Error::usage(format!(
                        concat!("not a ", stringify!($name), ": {:?}"), s))),
                }
            }
        }
    };
}

str_enum!(ActorKind { Human = "human", Agent = "agent", Service = "service" });

str_enum!(WorkType { Feature = "feature", Bug = "bug", Chore = "chore", Test = "test", Docs = "docs", Ops = "ops" });

str_enum!(
    /// Declared in scheduling order: `Urgent` sorts first, `None` last.
    Priority { Urgent = "urgent", High = "high", Medium = "medium", Low = "low", None = "none" }
);

str_enum!(Risk { Low = "low", Medium = "medium", High = "high", Critical = "critical" });

str_enum!(ExtSource { Linear = "linear", Github = "github" });

str_enum!(WorkState {
    Backlog = "backlog",
    Todo = "todo",
    InProgress = "in_progress",
    InReview = "in_review",
    Done = "done",
    Cancelled = "cancelled",
});

str_enum!(
    /// Where an item really is, derived from its runs, PRs, deploys, evidence, releases and installs.
    /// Declared in flow order, so `Ord` is "further along"; `Cancelled` sorts last and is off the flow.
    Stage {
        Planned = "planned",
        Building = "building",
        InPr = "in_pr",
        Merged = "merged",
        OnQa = "on_qa",
        QaVerified = "qa_verified",
        InProd = "in_prod",
        Cancelled = "cancelled",
    }
);

impl Stage {
    /// Verified or shipped: nothing is left to do on the item itself.
    pub fn is_terminal(self) -> bool {
        matches!(self, Stage::QaVerified | Stage::InProd | Stage::Cancelled)
    }

    /// QA verified or in prod.
    pub fn is_shipped(self) -> bool {
        matches!(self, Stage::QaVerified | Stage::InProd)
    }

    /// The stage as a reader says it: "in prod", "qa verified".
    pub fn words(self) -> String {
        self.as_str().replace('_', " ")
    }
}

/// What set an item's stage: the event, who wrote it, from which session and surface, and for an owner's move
/// why and whether it was accepted without evidence.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StageCause {
    pub seq: i64,
    pub kind: String,
    pub actor: String,
    pub source: Source,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// An owner's move to done without the evidence for it ("owner accepted").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub accepted: bool,
    /// The move overrides what the facts say; it holds until a fact moves the item again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub overrides: bool,
    /// A child item whose change moved this epic's rolled-up stage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// An import's typed state that no loom fact supports (the stage stays where the facts put it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported: Option<WorkState>,
}

str_enum!(
    /// When the work is meant to happen: `Now` is on the board and offered by `next`; `Next` and `Later` are
    /// the Planned page. Work in progress or further along is always `Now`.
    Horizon { Now = "now", Next = "next", Later = "later" }
);

// str_enum! defines the variants, so the default can't be marked on one.
#[allow(clippy::derivable_impls)]
impl Default for Stage {
    fn default() -> Stage {
        Stage::Planned
    }
}

#[allow(clippy::derivable_impls)]
impl Default for RunKind {
    fn default() -> RunKind {
        RunKind::Other
    }
}

#[allow(clippy::derivable_impls)]
impl Default for Horizon {
    fn default() -> Horizon {
        Horizon::Now
    }
}

str_enum!(RunKind {
    Session = "session",
    Builder = "builder",
    Reviewer = "reviewer",
    Research = "research",
    Qa = "qa",
    Other = "other",
});

str_enum!(
    /// Declared worst first: a card shows the first state present across its runs.
    ExecState {
        Lost = "lost",
        Failed = "failed",
        Stalled = "stalled",
        Interrupted = "interrupted",
        AwaitingOwner = "awaiting_owner",
        Queued = "queued",
        Validating = "validating",
        Running = "running",
        Killed = "killed",
        Completed = "completed",
    }
);

impl ExecState {
    /// Holds a capacity slot.
    pub fn is_live(self) -> bool {
        matches!(self, ExecState::Running | ExecState::Validating | ExecState::AwaitingOwner | ExecState::Stalled)
    }

    pub fn is_ended(self) -> bool {
        matches!(
            self,
            ExecState::Completed | ExecState::Failed | ExecState::Killed | ExecState::Interrupted | ExecState::Lost
        )
    }
}

str_enum!(RunOutcome { Completed = "completed", Failed = "failed", Killed = "killed" });

str_enum!(DecisionKind {
    Decision = "decision",
    Approval = "approval",
    Review = "review",
    Command = "command",
    Note = "note",
    Task = "task",
});

str_enum!(DecisionState { Open = "open", Answered = "answered", Done = "done", Dropped = "dropped" });

str_enum!(GateFor { Merge = "merge", Release = "release", Prod = "prod", Done = "done" });

str_enum!(EvidenceKind {
    Test = "test",
    Ci = "ci",
    Review = "review",
    QaDeploy = "qa_deploy",
    QaVerified = "qa_verified",
    Release = "release",
    Screenshot = "screenshot",
    Manual = "manual",
    DeployAudit = "deploy_audit",
    PreMergeE2e = "pre_merge_e2e",
    ReviewEval = "review_eval",
});

// hallucination: a claim stated as fact that was wrong; instruction_conflict: repo AGENTS.md, CLAUDE.md or skills
// disagree; process_skip: a required step skipped; code_defect: a bug in a change (v16); flaky_test: a red run that
// passed on a rerun of the same commit (v16).
str_enum!(MistakeKind {
    ToolError = "tool_error",
    WrongTool = "wrong_tool",
    Hallucination = "hallucination",
    WrongDirection = "wrong_direction",
    InstructionConflict = "instruction_conflict",
    ContextOverload = "context_overload",
    ProcessSkip = "process_skip",
    CodeDefect = "code_defect",
    FlakyTest = "flaky_test",
    Other = "other",
});

str_enum!(
    /// What became of a mistake, from its facts (`Outcome::derive`): a guard, hook or permission stopped it; a
    /// reviewer, CI on the PR or a self-check caught it before merge; or it got past merge.
    Outcome { Prevented = "prevented", CaughtBeforeMerge = "caught_before_merge", Escaped = "escaped" }
);

/// The facts an outcome is derived from, read by `ops::mistake::facts` (and the v16 migration).
#[derive(Clone, Debug, Default)]
pub struct OutcomeFacts {
    /// The PR it is linked to (`caused_by`, else a PR `impact_ref`) had merged when it happened.
    pub merged_before: bool,
    /// Its `impact_ref` is a workflow run on a merged commit or a tag (a `deploy` row).
    pub ran_after_merge: bool,
    /// The branch or tag that run was on.
    pub ran_on: Option<String>,
}

/// The signals a hook records when a guard, a permission check or a hook stopped the call.
pub const GUARD_SIGNALS: [&str; 4] = ["loom_guard", "permission_denied", "hook_denied", "user_denied"];
/// What a hook sees after it happened, so nothing stopped it: a third failure in a row, a secret a compaction
/// summary kept.
pub const SEEN_AFTER: [&str; 2] = ["repeated_failure", "secret_in_summary"];

impl Outcome {
    pub fn derive(m: &Mistake, f: &OutcomeFacts) -> Outcome {
        let signal = m.signal.as_deref().unwrap_or("");
        let guarded = m.provenance == Provenance::Observed && GUARD_SIGNALS.contains(&signal);
        if guarded || (m.detected_by == Some(DetectedBy::Hook) && !SEEN_AFTER.contains(&signal)) {
            return Outcome::Prevented;
        }
        let after_merge = f.merged_before || (m.detected_by == Some(DetectedBy::Ci) && f.ran_after_merge);
        if m.detected_by == Some(DetectedBy::Owner) || after_merge || signal == "ci_failed" {
            Outcome::Escaped
        } else {
            Outcome::CaughtBeforeMerge
        }
    }
}

str_enum!(
    /// How a mistake class is made impossible, strongest first. A class leaks when a mistake joins it while enforced.
    EnforceLevel {
        Architecture = "architecture",
        Type = "type",
        Lint = "lint",
        Test = "test",
        Hook = "hook",
        Skill = "skill",
        Doc = "doc",
        None = "none",
    }
);

impl EnforceLevel {
    /// The level above this one; architecture stays.
    pub fn up(self) -> EnforceLevel {
        let i = EnforceLevel::ALL.iter().position(|l| *l == self).unwrap_or(0);
        EnforceLevel::ALL[i.saturating_sub(1)]
    }

    /// At least as strong as `other`.
    pub fn at_least(self, other: EnforceLevel) -> bool {
        self <= other
    }

    /// Enforced only by words: the repeat rule opens an item for a class at this level.
    pub fn is_weak(self) -> bool {
        matches!(self, EnforceLevel::None | EnforceLevel::Doc)
    }
}

str_enum!(ClassStatus { Open = "open", Enforced = "enforced", Retired = "retired" });

str_enum!(
    /// `pre_existing`: the PR didn't bring it in; it never blocks the PR and links to an item or a class instead.
    FindingSeverity { Blocker = "blocker", Should = "should", Nit = "nit", PreExisting = "pre_existing" }
);

impl FindingSeverity {
    /// Blocks the PR, so it needs a repro and a rerun settles it.
    pub fn blocks(self) -> bool {
        matches!(self, FindingSeverity::Blocker | FindingSeverity::Should)
    }
}

str_enum!(
    /// `intentional` and `didnt_matter` measure review noise next to declined.
    FindingOutcome {
        Open = "open",
        Fixed = "fixed",
        Declined = "declined",
        Unproven = "unproven",
        Dup = "dup",
        Intentional = "intentional",
        DidntMatter = "didnt_matter",
    }
);

str_enum!(
    /// `quarantined`: kept out of the blocking run while it is fixed, so it is never just re-run.
    FlakeStatus { Open = "open", Quarantined = "quarantined", Fixed = "fixed" }
);

str_enum!(
    /// Who a mistake record's facts come from: a hook (or the harness transcript) saw them, a person wrote them, or an
    /// agent wrote them. Default views count `observed` and `human` only.
    Provenance { Observed = "observed", Human = "human", AgentClaim = "agent_claim" }
);

str_enum!(DetectedBy { Owner = "owner", Reviewer = "reviewer", Ci = "ci", Hook = "hook", Agent = "self" });

str_enum!(Source { Cli = "cli", Hook = "hook", Ui = "ui", Sync = "sync", Import = "import" });

#[allow(clippy::derivable_impls)]
impl Default for Source {
    fn default() -> Source {
        Source::Cli
    }
}

str_enum!(PrState { Draft = "draft", Open = "open", Merged = "merged", Closed = "closed" });

str_enum!(PrReview {
    None = "none",
    Requested = "requested",
    Approved = "approved",
    ChangesRequested = "changes_requested",
    Commented = "commented",
});

str_enum!(
    /// `Stale`: would wait on the owner, but nothing happened on it for `review.stale_days`; not owner load.
    PrAwaiting { None = "none", Owner = "owner", Team = "team", Stale = "stale" }
);

str_enum!(CiState { None = "none", Pending = "pending", Success = "success", Failure = "failure" });

str_enum!(DomainMode { Advisory = "advisory", Serialize = "serialize", Exclusive = "exclusive" });

str_enum!(LimitMode { Refuse = "refuse", Wait = "wait", Warn = "warn", Show = "show" });

str_enum!(LimitStatus { Ok = "ok", Full = "full", Warn = "warn", Unknown = "unknown" });

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Actor {
    pub id: String,
    pub kind: ActorKind,
    pub name: Option<String>,
    pub gh_login: Option<String>,
    pub linear_id: Option<String>,
    pub is_self: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockReason {
    Dep {
        work_id: String,
        state: WorkState,
        #[serde(default)]
        stage: Stage,
    },
    Gate {
        decision_id: String,
        gate_for: GateFor,
    },
    Note {
        text: String,
    },
    /// `work order --after`: held until that item merges, not until it ships.
    After {
        work_id: String,
        #[serde(default)]
        stage: Stage,
    },
}

impl BlockReason {
    /// One line a person or an agent reads: "waits on ITEM-4 (in pr)", "release gate D-9", the note.
    pub fn text(&self) -> String {
        match self {
            BlockReason::Dep { work_id, stage, .. } => format!("waits on {work_id} ({})", stage.words()),
            BlockReason::Gate { decision_id, gate_for } => format!("{} gate {decision_id}", gate_for.as_str()),
            BlockReason::Note { text } => text.clone(),
            BlockReason::After { work_id, stage } => format!("after {work_id} merges ({})", stage.words()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecSummary {
    pub worst: Option<ExecState>,
    pub counts: BTreeMap<ExecState, u32>,
}

/// A label `loom work rekey` gave an item (`store::label`): what loom shows in place of the id it was created with.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkLabel {
    pub label: String,
    pub work_id: String,
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Work {
    pub id: String,
    pub title: String,
    /// Omitted when empty, as in lists; `work show` and `/api/work/:id` carry it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body_md: String,
    #[serde(rename = "type")]
    pub kind: WorkType,
    pub repo: Option<String>,
    pub areas: Vec<String>,
    pub priority: Priority,
    pub risk: Risk,
    pub parent_id: Option<String>,
    pub accountable_id: Option<String>,
    pub created_by: String,
    pub created_at: Ts,
    pub ext_source: Option<ExtSource>,
    pub ext_ref: Option<String>,
    pub state: WorkState,
    /// The derived stage (schema v10); `state` is its coarse form, kept for older readers.
    #[serde(default)]
    pub stage: Stage,
    #[serde(default)]
    pub stage_since: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_cause: Option<StageCause>,
    #[serde(default)]
    pub horizon: Horizon,
    /// The owner's order within its horizon on the Planned page (lower first); None sorts after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_rank: Option<f64>,
    pub state_since: Option<Ts>,
    pub overridden: bool,
    pub block_note: Option<String>,
    pub blocked: bool,
    pub blocked_reasons: Vec<BlockReason>,
    pub exec_summary: ExecSummary,
    pub released_in: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkRef {
    pub id: String,
    pub title: String,
    pub state: WorkState,
    #[serde(default)]
    pub stage: Stage,
}

impl From<&Work> for WorkRef {
    fn from(w: &Work) -> WorkRef {
        WorkRef { id: w.id.clone(), title: w.title.clone(), state: w.state, stage: w.stage }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proof {
    pub n: u32,
    pub text: String,
    pub evidence_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: String,
    pub work_id: String,
    pub actor_id: String,
    pub body_md: String,
    pub created_at: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<Ts>,
    /// Set when the comment was also posted to GitHub (`--github`, "Also post to GitHub").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
}

str_enum!(MirrorState { Pending = "pending", Posted = "posted", Failed = "failed" });

/// A loom comment's copy on GitHub: posted by `loom serve`'s background work, never by the caller.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mirror {
    pub state: MirrorState,
    /// The issue ref (`owner/name#N`) or PR URL it goes to.
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrChip {
    pub url: String,
    pub number: i64,
    pub state: PrState,
    pub ci: CiState,
    pub review: PrReview,
    pub review_rounds: u32,
}

/// A board card and a `work list` row.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PushedBranch {
    pub branch: String,
    pub repo: Option<String>,
    pub at: Ts,
    /// Commits loom saw made for the item.
    pub commits: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkCard {
    #[serde(flatten)]
    pub work: Work,
    pub proofs_done: u32,
    pub proofs_total: u32,
    pub decisions_open: u32,
    pub gates_open: u32,
    /// Always 0 since merges stopped asking; kept until the apps stop reading it.
    #[serde(default)]
    pub gates_waiting: u32,
    pub prs: Vec<PrChip>,
    /// Domains another live run also claims.
    pub conflicts: Vec<String>,
    /// The live session that owns the item (board only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<crate::domain::ops::claim::Owner>,
    /// Sessions and subagents whose fresh facts name it now (board only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worked_by: Vec<String>,
    /// The item's newest event (board and Planned only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touched_at: Option<Ts>,
    /// Planned and untouched for `plan::STALE_AFTER` (Planned only).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// Branches pushed for it that no PR carries yet, with their commits, so work in flight shows before a PR.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pushed: Vec<PushedBranch>,
    /// Hours since its newest fact when the truth check found it past its stage's normal time: the one
    /// staleness rule the card, Home and the item page share (board only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_hours: Option<u64>,
    /// A report said the tests pass with no passing test run recorded since (board only): its words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_unproven: Option<String>,
    /// A commit deleted assertions or skipped tests in a test file (board only): the first finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests_weakened: Option<String>,
    /// The newest act by an agent or a person on the item: sync, usage and derived events left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acted_at: Option<Ts>,
    /// In PR: the review rounds on its open PRs (GitHub reviews, "Review round" headings, review evidence).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub round: u32,
    /// In prod on a QA repo with no passing QA verification after its last merge.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unverified: bool,
    /// Building with nothing running, and its newest handoff or run says paused (`ops::standing::paused`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    /// Its state was imported (Linear) and nothing has happened on it in loom since: it needs a look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<WorkState>,
    /// What blocks it, in the words every surface prints (`ops::standing::blocked_why`; board only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_why: Option<String>,
    /// How a finished item ended ("Done · in prod (REL-3)", "In prod · awaiting verification").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<String>,
    /// What carried a finished item ("by app#12", "no PR of its own: done under ITEM-9").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried_by: Option<String>,
    /// Its newest fact in words, and when (board only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_fact: Option<crate::domain::ops::card_truth::LastFact>,
    /// Quiet as Home counts it (`truth::is_quiet`): the board's Quiet filter (board only).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// Its children's PRs a parent shows, apart from its own `prs` so no PR counts twice (board only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_prs: Vec<PrChip>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunNode {
    #[serde(flatten)]
    pub run: Run,
    pub children: Vec<RunNode>,
    pub tail: Vec<Event>,
}

/// `work show` and `/api/work/:id`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkDetail {
    pub work: Work,
    pub blocked_by: Vec<WorkRef>,
    pub blocks: Vec<WorkRef>,
    pub children: Vec<WorkRef>,
    pub domains: Vec<String>,
    pub proofs: Vec<Proof>,
    pub runs: Vec<RunNode>,
    pub evidence: Vec<Evidence>,
    pub decisions: Vec<Decision>,
    pub prs: Vec<Pr>,
    pub comments: Vec<Comment>,
    pub events: Vec<Event>,
    /// The proof matrix (`ops::proof`), filled by `work show` and the item page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<crate::domain::ops::proof::Matrix>,
    /// Where it stands (`ops::standing`): stage, paused, children shipped.
    #[serde(default)]
    pub standing: crate::domain::ops::standing::Standing,
    /// The next step and who owns it (`ops::next_step`), filled with the matrix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<crate::domain::ops::next_step::NextStep>,
    /// PRs naming the item whose author may not link it: shown, not applied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub proposed_prs: Vec<crate::gh::sync::ProposedLink>,
    /// The ids it was shown with before `loom work rekey` moved it, newest first; each still names it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_known_as: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SimilarWork {
    pub id: String,
    pub title: String,
    pub state: WorkState,
    /// Title-token overlap, 0..=1.
    pub score: f64,
}

/// `work new` and `POST /api/work`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkCreated {
    pub work: Work,
    pub similar: Vec<SimilarWork>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub cwd: Option<String>,
    pub started_at: Ts,
    pub last_seen_at: Ts,
    pub ended_at: Option<Ts>,
    pub end_reason: Option<String>,
    pub is_orchestrator: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The Claude config dir the session runs under (v19), for pools bound to an account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Put to rest by the owner (v19): only direct and owner messages wake it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_since: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rest_by: Option<String>,
}

/// A guest's session id starts with this (`ops::guest`); Claude Code's are UUIDs.
pub const GUEST_SESSION_PREFIX: &str = "guest:";

impl Session {
    /// A guest (`loom room guest add`): a room member with no Claude Code process here, no runs and no hooks.
    pub fn is_guest(&self) -> bool {
        self.id.starts_with(GUEST_SESSION_PREFIX)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub id: String,
    pub work_id: Option<String>,
    pub parent_run_id: Option<String>,
    pub resumes_run_id: Option<String>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub actor_id: String,
    pub kind: RunKind,
    pub model: Option<String>,
    pub cc_version: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub transcript_path: Option<String>,
    pub started_at: Ts,
    pub last_seen_at: Ts,
    pub exec_state: ExecState,
    pub ended_at: Option<Ts>,
    pub end_reason: Option<String>,
    pub summary: Option<String>,
    pub resumed_by: Option<String>,
    /// Uncached input tokens. Each API response counts once, its prompt-cache reads and writes on their own.
    pub tokens_in: i64,
    pub tokens_out: i64,
    #[serde(default)]
    pub cache_read: i64,
    #[serde(default)]
    pub cache_write: i64,
    /// Counted from the transcript (`usage count`): the live per-turn counts no longer add.
    #[serde(default)]
    pub tokens_exact: bool,
    pub domains: Vec<String>,
}

impl Run {
    /// Every token the run's API responses report: input, output and cache reads and writes.
    pub fn tokens_total(&self) -> i64 {
        self.tokens_in + self.tokens_out + self.cache_read + self.cache_write
    }
}

/// `run resume`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResumeBrief {
    pub run: Run,
    pub resumes: Run,
    pub work: Option<WorkRef>,
    /// Markdown the next agent reads first.
    pub brief: String,
    pub last_events: Vec<Event>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub id: String,
    pub kind: DecisionKind,
    pub what: String,
    pub ask: String,
    pub unblocks: String,
    pub options: Vec<String>,
    pub gate_for: Option<GateFor>,
    pub work_id: Option<String>,
    pub run_id: Option<String>,
    pub asked_by_session: Option<String>,
    pub asked_by: String,
    pub opened_at: Ts,
    pub state: DecisionState,
    pub answer: Option<String>,
    pub answered_by: Option<String>,
    /// The full-access grant an agent answered under, on the owner's behalf.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_grant: Option<String>,
    pub answered_at: Option<Ts>,
    pub closed_at: Option<Ts>,
    /// Replayed history only: the stage (`awaiting_review`, `ready`) a merge gate the sync opened stood at before
    /// merges stopped asking. Nothing reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    /// The PR head the latest review was for (merge gates the sync opened before merges stopped asking).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_head: Option<String>,
    /// Where the standing answer came from (v13): who, through which surface, which session, the context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer_from: Option<AnswerFrom>,
}

str_enum!(AnswerVia {
    Board = "board",
    Terminal = "terminal",
    Session = "session",
    Council = "council",
    Import = "import",
    Rule = "rule",
    Prompt = "prompt",
});

/// An answer's provenance (`prompt`: the owner typing in an interactive session, LOOM-728; never a gate's pass):
/// the owner on the board or in a terminal, an agent in a session (maybe relaying the
/// owner's words), or the council passing a gate on its checks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AnswerFrom {
    pub via: AnswerVia,
    pub actor: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The session's room handle when it answered (`Kaze`, `Kaze/builder-2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handle: Option<String>,
    /// An agent recording what the owner said in its session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relayed: bool,
    /// Where the answer was given: a message (`M-n`), a URL, a transcript pointer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    /// The PR head a council answer was for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Set when this answer superseded another: the answer it replaced and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl AnswerFrom {
    /// The owner's own answer: given on the board, in a terminal or by his typed prompt, never relayed by an agent.
    pub fn is_owners_own(&self) -> bool {
        !self.relayed && matches!(self.via, AnswerVia::Board | AnswerVia::Terminal | AnswerVia::Prompt)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub id: String,
    pub work_id: String,
    pub run_id: Option<String>,
    pub proof_n: Option<u32>,
    pub kind: EvidenceKind,
    pub revision: Option<String>,
    #[serde(rename = "ref")]
    pub reference: Option<String>,
    pub body_md: String,
    pub ok: bool,
    pub created_by: String,
    pub created_at: Ts,
    /// What the evidence also attests, for council checks (`fails_without_fix`, `old_client_compat`, `ui_rubric`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pr {
    pub url: String,
    pub repo: String,
    pub number: i64,
    pub author_id: Option<String>,
    pub branch: Option<String>,
    /// The branch it merges into (`release`, `patch-release`, `main`); None for rows synced before it was read.
    pub base: Option<String>,
    pub work_id: Option<String>,
    /// The other items it delivers (`pr_link`, schema v10): a PR naming several items links each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_work: Vec<String>,
    pub title: Option<String>,
    pub state: PrState,
    pub review: PrReview,
    pub awaiting: PrAwaiting,
    pub review_rounds: u32,
    pub ci: CiState,
    pub checks: Value,
    pub head_sha: Option<String>,
    pub merge_sha: Option<String>,
    pub opened_at: Option<Ts>,
    pub merged_at: Option<Ts>,
    pub synced_at: Ts,
    #[serde(default, skip_serializing_if = "PrDetail::is_empty")]
    pub detail: PrDetail,
}

impl Pr {
    /// An open PR whose review the owner owes. The owner's own PRs (the agents write as the owner) wait on
    /// their gates, which count as decisions, so they are not owed here.
    pub fn owes_owner_review(&self, me: &str) -> bool {
        self.state == PrState::Open && self.awaiting == PrAwaiting::Owner && self.author_id.as_deref() != Some(me)
    }

    /// The PR as a list row shows it: without its check list and changed paths (the item page reads those).
    pub fn listed(mut self) -> Pr {
        self.checks = Value::Array(Vec::new());
        self.detail.files = Vec::new();
        self
    }
}

/// What a PR's lineage shows beyond its row's columns.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrDetail {
    /// Each reviewer's latest review, other than the author's.
    pub reviews: Vec<ReviewBy>,
    /// Logins (or `team:slug`) still asked to review.
    pub requested: Vec<String>,
    /// GitHub's `mergeable`, lowercased: mergeable, conflicting, unknown.
    pub mergeable: Option<String>,
    /// GitHub's `mergeStateStatus`, lowercased: clean, behind, blocked, dirty, unstable, has_hooks, draft, unknown.
    pub merge_state: Option<String>,
    pub updated_at: Option<Ts>,
    /// GitHub's `closedAt`: when a merged or closed PR finished (a file reservation taken after it outlives it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_at: Option<Ts>,
    /// Issues this PR closes, as `owner/name#N`.
    pub issues: Vec<String>,
    /// The author's GitHub login.
    pub author_login: Option<String>,
    /// A merged PR's changed paths (GitHub lists the first 100) and how many it changes, for `[deploy.no_qa]`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_files: Option<u32>,
    /// The old paths of the PR's renamed files, from GitHub's REST file list for this head: a path check counts them
    /// as touched too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub previous_files: Vec<String>,
    /// The list has a renamed file whose old path loom couldn't read for this head: a path check counts every path
    /// as touched.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub renamed: bool,
    /// GitHub's id for the PR's repo, so a grant by name holds only for the same repo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo_id: Option<i64>,
    /// GitHub's node id for the PR, so a handover or a look holds only for this PR, never one that took its URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_id: Option<String>,
    /// The base branch requires branches to be up to date before merging; None when GitHub didn't say (no rule, or
    /// the token may not read it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_strict: Option<bool>,
    /// How many commits the PR has (v11 sync).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commits: Option<u32>,
    /// The items its body's linking lines name, so a later relink weighs them without the body.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<String>,
    /// Check links attached to this commit by pushes on refs other than the PR head.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unrelated_check_urls: Vec<String>,
    /// The head commit's tree: what local proof is recorded against (`local_proof`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_tree: Option<String>,
    /// The base branch's tip as GitHub showed it: what an open PR's own commits are told from (read from GitHub,
    /// `gh::heads`), and where its base's migrations are read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    /// The head has more checks than the sync reads (`checks` holds the first page).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub more_checks: bool,
    /// Why the head's CI is held pending, or red, beyond its checks (`gh::ci::verdict`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ci_hold: Option<String>,
    /// The hold waits on something no running check will deliver: a person, or a check that may never report.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ci_blocked: bool,
    /// The blocked hold may end when a slow check reports (a required check not reported yet), not on a person.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ci_slow_check: bool,
    /// When loom first saw the head as this PR's head, after seeing another; the settle window runs from it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_seen_at: Option<Ts>,
    /// When GitHub was last asked for every field of the PR. The row's `synced_at` also moves when the sync's list
    /// shows the PR unchanged; which of two full reads is newer is decided by this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_at: Option<Ts>,
}

impl PrDetail {
    pub fn is_empty(&self) -> bool {
        *self == PrDetail::default()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewBy {
    pub login: String,
    pub state: PrReview,
    pub at: Ts,
}

str_enum!(IssueState { Open = "open", Closed = "closed" });

/// An issue snapshot from `gh`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GhIssue {
    #[serde(rename = "ref")]
    pub reference: String,
    pub url: String,
    pub repo: String,
    pub number: i64,
    pub title: String,
    pub state: IssueState,
    pub author: Option<String>,
    pub assignees: Vec<String>,
    pub labels: Vec<String>,
    pub work_id: Option<String>,
    pub updated_at: Ts,
    pub synced_at: Ts,
}

str_enum!(ThreadKind {
    IssueBody = "issue_body",
    IssueComment = "issue_comment",
    PrBody = "pr_body",
    PrComment = "pr_comment",
    Review = "review",
    ReviewComment = "review_comment",
    Commit = "commit",
});

/// One piece of GitHub conversation on a linked issue or PR, from the thread sync.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GhThread {
    /// GitHub's node id (a commit's oid for commits).
    pub id: String,
    pub work_id: Option<String>,
    /// The issue ref (`owner/name#N`) or the PR URL.
    pub parent: String,
    pub kind: ThreadKind,
    pub author: Option<String>,
    pub body_md: String,
    /// A review's state (approved, changes_requested, commented, dismissed).
    pub state: Option<String>,
    pub path: Option<String>,
    pub line: Option<i64>,
    pub url: Option<String>,
    pub created_at: Ts,
    pub updated_at: Ts,
    pub synced_at: Ts,
}

str_enum!(ViewLayout { Board = "board", List = "list" });

str_enum!(ThreadSource { Loom = "loom", Issue = "issue", Pr = "pr", Ci = "ci", Agent = "agent", Release = "release" });

str_enum!(EntryActor { Human = "human", Agent = "agent", Service = "service", Github = "github" });

/// One entry of a work item's thread (`ops::thread`): a loom comment, a piece of GitHub conversation, or an
/// event (a merge, a deploy, a run, a decision), merged oldest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadEntry {
    pub id: String,
    pub at: Ts,
    pub source: ThreadSource,
    pub kind: String,
    /// A loom actor id, or a GitHub login no actor carries.
    pub actor: Option<String>,
    pub actor_kind: EntryActor,
    /// One plain line.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_md: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The PR URL or issue ref the entry belongs to.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<i64>,
    /// A review's state, a run's outcome, ok or fail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited_at: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<Mirror>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_id: Option<String>,
}

/// A workflow run on a merge commit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deploy {
    pub id: String,
    pub repo: String,
    pub sha: String,
    pub workflow: String,
    pub event: Option<String>,
    /// The pushed branch; None for a tag push (a prod deploy).
    pub branch: Option<String>,
    pub status: String,
    pub conclusion: Option<String>,
    pub url: Option<String>,
    pub created_at: Option<Ts>,
    pub updated_at: Option<Ts>,
    pub synced_at: Ts,
}

impl Deploy {
    pub fn passed(&self) -> bool {
        self.status == "completed" && self.conclusion.as_deref() == Some("success")
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommitTags {
    pub repo: String,
    pub sha: String,
    pub tags: Vec<String>,
    pub checked_at: Ts,
}

str_enum!(ClaimKind { Pr = "pr", Work = "work", Branch = "branch" });

str_enum!(ClaimHow { Auto = "auto", Explicit = "explicit" });

/// A session's ownership of a PR, a work item or a branch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub kind: ClaimKind,
    pub target: String,
    pub session_id: String,
    pub how: ClaimHow,
    pub claimed_at: Ts,
}

str_enum!(HoldKind { Topic = "topic", Migration = "migration", Port = "port", Process = "process" });

/// What a session holds besides its PRs, items and branches (v15): a topic it works on, a migration number or a
/// port it reserved, a long-lived process it runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hold {
    /// `H-<n>`.
    pub id: String,
    pub kind: HoldKind,
    /// A migration's GitHub repo name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The topic's text, the migration number, the port, the process id.
    pub value: String,
    /// A process's name, what a port is for, a migration's file form (`V141`, `000180`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub session_id: Option<String>,
    /// The run a topic came from: it retires when the run ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<String>,
    /// The branch whose PR releases a migration number when it merges or closes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub held_at: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_at: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released_why: Option<String>,
}

/// A session's claim on a repo, or on the paths in it that `glob` matches (`session claim repo:NAME [glob]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AreaClaim {
    /// The GitHub repo name (`acme-landing`).
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glob: Option<String>,
    pub session_id: String,
    pub claimed_at: Ts,
}

/// Where a session sits on the room map (v28), by its handle so a resumed session keeps it. Metres on the floor.

/// A named resident of the town (`resident.named`): a session's or a subagent's persona, minted once.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resident {
    /// `a_<agent id>` for a subagent, `s_<session id>` for a session.
    pub id: String,
    pub kind: ResidentKind,
    /// The given name, unique among the living.
    pub name: String,
    /// Never used twice.
    pub full_name: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Its handle when it was named (`Haru/builder-22`): an alias forever.
    pub handle: String,
    pub born_at: Ts,
    /// The `resident.named` event.
    pub seq: i64,
}

str_enum!(ResidentKind { Session = "session", Helper = "helper" });

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomDesk {
    pub handle: String,
    pub x: f64,
    pub z: f64,
    /// Placed by the owner: loom never moves it.
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<Ts>,
    pub placed_at: Ts,
    /// When its session was last in the room: an away pin lapses a week after.
    pub seen_at: Ts,
}

impl AreaClaim {
    /// `repo:NAME` or `repo:NAME:GLOB`, as commands and the board show it.
    pub fn label(&self) -> String {
        match &self.glob {
            Some(g) => format!("repo:{} {g}", self.repo),
            None => format!("repo:{}", self.repo),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IssueLink {
    pub work_id: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub linked_by: String,
    pub linked_at: Ts,
    pub written: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Release {
    pub id: String,
    pub tags: BTreeMap<String, String>,
    pub recorded_at: Ts,
    pub verified_at: Option<Ts>,
    pub work_ids: Vec<String>,
    /// A duplicate `release merge` folded into that release; listings leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<String>,
    /// Per service key, the tag this release replaced and the steps back to it (`[rollback]`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rollback: BTreeMap<String, Rollback>,
}

/// How to put a service back on the tag a release replaced: `[rollback]` steps with `{prev}` and `{tag}` filled in.
/// loom only records and shows them; a person runs them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rollback {
    pub prev: String,
    pub steps: Vec<String>,
}

/// A mistake record (`MK-n`): facts and pointers, never a transcript copy or model text.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mistake {
    pub id: String,
    pub kind: MistakeKind,
    pub provenance: Provenance,
    /// What made a hook record it: `loom_guard`, `permission_denied`, `hook_denied`, `user_denied`,
    /// `repeated_failure`; `flagged` for one tool call recorded from its transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<String>,
    pub at: Ts,
    pub recorded_at: Ts,
    pub recorded_by: String,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub agent_id: Option<String>,
    pub work_id: Option<String>,
    pub repo: Option<String>,
    pub cwd: Option<String>,
    pub git_head: Option<String>,
    pub git_branch: Option<String>,
    pub tool: Option<String>,
    /// The call's input as JSON text, secrets masked, at most 4 KB.
    pub tool_input: Option<String>,
    pub exit_code: Option<i64>,
    pub is_error: Option<bool>,
    pub error_text: Option<String>,
    /// Instruction files (`instructions:<path>`) and skills (`skill:<name>`) the session had loaded.
    pub loaded: Vec<String>,
    pub context_tokens: Option<i64>,
    pub transcript_path: Option<String>,
    pub transcript_ref: Option<String>,
    pub detected_by: Option<DetectedBy>,
    pub fix_ref: Option<String>,
    pub impact_ref: Option<String>,
    /// v16: from its facts, never from anyone's words.
    pub outcome: Outcome,
    /// v16: its class, `MC-n`.
    pub class_id: Option<String>,
    /// v16: the merged PR that brought it in (`repo#N` or its URL).
    pub caused_by: Option<String>,
    /// v16: the files it is in (a code defect's).
    pub files: Vec<String>,
    /// v16: it joined its class while the class was enforced: the check exists and didn't stop it.
    pub leak: bool,
    /// The layer (`[[layer]]` id) that caught it, worked out from its facts when read; never stored.
    #[serde(default)]
    pub caught_at: Option<String>,
    /// v16: the earliest layer that could have caught it, set in the correct pass.
    #[serde(default)]
    pub should_catch_at: Option<String>,
    /// v24: what stopped or failed the call a hook recorded; a row from before it has none and counts as loom's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<MistakeSource>,
    pub notes: Vec<MistakeNote>,
}

impl Mistake {
    /// A refusal of loom's own (or a row from before sources): what mistake classes, briefs and subagent starts
    /// count, as opposed to the harness's refusals and repeated failures.
    pub fn by_loom(&self) -> bool {
        matches!(self.source, None | Some(MistakeSource::LoomGuard))
    }
}

str_enum!(
    /// What made a hook record a mistake: a loom guard's refusal; the harness's (a permission check, the auto-mode
    /// classifier, the user or another hook); or the same tool failing three times in a row.
    MistakeSource { LoomGuard = "loom_guard", Harness = "harness", RepeatedFailure = "repeated_failure" }
);

/// A mistake class (`MC-n`, v16): mistakes that are the same failure, and how it is made impossible.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MistakeClass {
    pub id: String,
    pub title: String,
    pub kind: MistakeKind,
    pub repo: Option<String>,
    /// An area or a path glob.
    pub scope: Option<String>,
    /// The exact key a hook-observed mistake joins it by: `guard:<signal>:<message>` or `ci:<repo>:<workflow>`.
    pub rule: Option<String>,
    pub level: EnforceLevel,
    /// The lowest level a new enforcement may take: one above the level that leaked.
    pub min_level: EnforceLevel,
    /// A commit, file or hook rule id.
    pub enforcement_ref: Option<String>,
    /// The past mistake the check is shown to fail on.
    pub proven_by: Option<String>,
    /// When the enforcement in place was recorded: a mistake after it is a leak, one before it isn't.
    pub enforced_at: Option<Ts>,
    pub status: ClassStatus,
    /// The item the repeat rule opened ("Make … impossible").
    pub work_id: Option<String>,
    pub created_by: String,
    pub created_at: Ts,
    pub updated_at: Ts,
}

/// A review finding (`F-n`, v16). A blocker or should without a repro is stored as a nit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub id: String,
    pub pr_url: String,
    /// The head it was found on.
    pub head: Option<String>,
    pub severity: FindingSeverity,
    /// What was asked for, before a missing repro made it a nit.
    pub asked: FindingSeverity,
    pub title: String,
    /// The bug class it is an instance of: MC-n or a short name. The fix covers every instance in the diff.
    pub bug_class: Option<String>,
    /// A pre-existing finding's item (ITEM-n) or mistake class (MC-n).
    pub link: Option<String>,
    /// The exact command, the output it printed and the output the intent requires.
    pub repro: Option<String>,
    pub files: Vec<String>,
    /// The reviewer's model (its run's), else what `--reviewer` named.
    pub reviewer: Option<String>,
    /// The review's tokens, when the reviewer reported them.
    #[serde(default)]
    pub tokens: Option<i64>,
    pub run_id: Option<String>,
    pub outcome: FindingOutcome,
    /// The rerun that settled it: a tool call (`toolu_… line n`) and its exit code.
    pub rerun_ref: Option<String>,
    pub rerun_exit: Option<i64>,
    /// The code defect a fixed blocker or should became.
    pub mistake_id: Option<String>,
    pub created_by: String,
    pub created_at: Ts,
    pub resolved_at: Option<Ts>,
}

/// A flaky test (`FL-n`, v16): failed, then passed on a rerun of the same commit. `test` is the test's name, or the
/// workflow when only that is known.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flake {
    pub id: String,
    pub repo: String,
    pub test: String,
    pub status: FlakeStatus,
    /// The commit, PR or file that quarantined it.
    pub quarantine_ref: Option<String>,
    pub fix_ref: Option<String>,
    pub work_id: Option<String>,
    pub created_at: Ts,
    pub hits: Vec<FlakeHit>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FlakeHit {
    /// The run that failed and then passed: its URL or id.
    pub run_ref: String,
    pub sha: Option<String>,
    pub at: Ts,
    pub provenance: Provenance,
    pub recorded_by: String,
}

/// A note on a mistake: the owner's or a reviewer's (`human`), or an agent's (`agent_claim`, shown as unverified).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MistakeNote {
    pub n: u32,
    pub provenance: Provenance,
    pub actor_id: String,
    pub at: Ts,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lock {
    pub domain: String,
    pub run_id: Option<String>,
    pub pid: i64,
    /// The command's process group; once it is set, the lease is held while the group is alive.
    pub child_pid: Option<i64>,
    pub host: String,
    pub command: Option<String>,
    pub acquired_at: Ts,
    pub lease_until: Ts,
    /// `qa borrow`: the PR the slot is lent to. A borrow is held by its lease alone (no process).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageSample {
    pub ts: Ts,
    pub window: String,
    pub pct: f64,
    pub resets_at: Option<Ts>,
    /// The Claude account the sample is of (its config dir's name, as `session.account`); empty when the caller's
    /// account is unknown (samples from before v20). One account's usage never stops another's builders.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
}

/// The newest sample of one account in one window, as `loom capacity` lists them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountUsage {
    pub account: String,
    pub window: String,
    pub pct: f64,
    pub at: Ts,
    pub resets_at: Option<Ts>,
    /// Newer than `model.stale_after`.
    pub fresh: bool,
    /// At or over the weekly stop: this account's builders wait.
    pub stopped: bool,
}

/// Token counts as the API reports them, for one turn or a whole transcript.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub model: Option<String>,
}

/// `usage add` and each run `usage count` counted: the run's totals after it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunTokens {
    pub run_id: String,
    pub tokens_in: i64,
    pub tokens_out: i64,
    pub cache_read: i64,
    pub cache_write: i64,
    pub model: Option<String>,
    pub exact: bool,
}

/// `usage count`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageCount {
    pub counted: Vec<RunTokens>,
    /// Runs left as they were, each with why.
    pub skipped: Vec<UsageSkipped>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UsageSkipped {
    pub run_id: String,
    pub why: String,
}

/// The event envelope: a row of the log, a `/api/stream` message and an element of `/api/events`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub id: String,
    pub ts: Ts,
    #[serde(rename = "type")]
    pub kind: String,
    pub actor_id: String,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub work_id: Option<String>,
    pub decision_id: Option<String>,
    pub subject: Option<String>,
    pub outcome: Option<String>,
    pub data: Value,
    pub source: Source,
    pub notify: bool,
    pub to_session: Option<String>,
    pub delivered_at: Option<Ts>,
    pub dedupe: Option<String>,
}

/// One owner action waiting for a session (`inbox --json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InboxItem {
    pub seq: i64,
    pub ts: Ts,
    #[serde(rename = "type")]
    pub kind: String,
    pub actor_id: String,
    pub work_id: Option<String>,
    pub decision_id: Option<String>,
    /// One line the hooks module puts in the prompt it submits.
    pub text: String,
    pub data: Value,
    /// The agent id of this session's subagent the item is for when that subagent isn't running: only its parent
    /// can resume it (SendMessage), so the item wakes the parent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_agent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InboxAck {
    pub acked: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InboxAdopt {
    pub session_id: String,
    pub adopted: Vec<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    pub name: String,
    pub load: u32,
    pub limit: Option<u32>,
    pub mode: LimitMode,
    pub status: LimitStatus,
    pub detail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DomainLoad {
    pub name: String,
    pub mode: DomainMode,
    pub runs: Vec<String>,
    pub lock: Option<Lock>,
    pub conflict: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QueuedRun {
    pub run_id: String,
    pub work_id: Option<String>,
    pub kind: RunKind,
    pub since: Ts,
}

/// `capacity --json` and `/api/capacity`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capacity {
    pub at: Ts,
    pub limits: Vec<Limit>,
    pub domains: Vec<DomainLoad>,
    pub queued: Vec<QueuedRun>,
    pub line: String,
    /// Each account's newest weekly sample (v20): `model.weekly` above is the caller's own account.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<AccountUsage>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NextItem {
    pub work_id: String,
    pub title: String,
    pub state: WorkState,
    pub priority: Priority,
    pub risk: Risk,
    pub created_at: Ts,
    /// "queued", "resume" or "ready".
    pub reason: String,
    /// The queued run `run start` promotes, or the run `run resume` continues.
    pub run_id: Option<String>,
}

/// `next --json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Next {
    pub items: Vec<NextItem>,
    pub free_slots: u32,
    /// Why nothing more can start now, when a limit is the reason.
    pub held_by: Option<String>,
    /// Low-priority items left out because the weekly usage forecast runs out before its reset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_hold: Option<String>,
}

/// `next --claim --json`: `Next` plus the work claim it took for the caller's session.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NextClaimed {
    #[serde(flatten)]
    pub next: Next,
    /// None when nothing can start now, or every startable item is another live session's.
    pub claimed: Option<Claim>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateCheck {
    pub work_id: Option<String>,
    pub pr: Option<String>,
    pub before: GateFor,
    pub ok: bool,
    pub open: Vec<Decision>,
    /// Before a merge: the other live session that owns the PR (not ok while it does).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by: Option<crate::domain::ops::claim::Owner>,
    /// Before a merge: where the PR stands on its current head, with what is still missing (not ok until ready).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<crate::domain::ops::merge::Readiness>,
    /// Before a merge: why this caller never merges the PR (someone else's PR, or the owner merges it); no wait clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// Before a merge: the PR's net change can't go in beside another live reservation or open PR on its files (not
    /// ok while it can't; a conflict won't clear by waiting).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claims: Option<ClaimsVerdict>,
}

/// The claims part of the merge gate: why the PR's net change is refused, on which path and against whom.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClaimsVerdict {
    /// `conflict`, `unreadable`, `unjudgeable` or `busy`.
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs: Option<serde_json::Value>,
    pub text: String,
}

/// `status --json`; `status --line` prints `line`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub at: Ts,
    pub builders_live: u32,
    /// None: no owner ceiling and no fresh measurement of the machine.
    pub builders_limit: Option<u32>,
    pub queued: u32,
    /// Open decisions the owner can act on.
    pub decisions_open: u32,
    pub gates_open: u32,
    /// Always 0 since merges stopped asking; kept until the apps stop reading it.
    #[serde(default)]
    pub gates_waiting: u32,
    pub runs_lost: u32,
    pub runs_interrupted: u32,
    pub review_owner: u32,
    pub model_weekly_pct: Option<f64>,
    /// The active full-access grant, if any.
    pub full_access: Option<Grant>,
    /// The GitHub sync's stall warning (`SyncHealth::stalled`), when PR data may be stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync_stalled: Option<String>,
    /// Full throttle, while it is on (`loom throttle`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle: Option<Throttle>,
    pub line: String,
}

/// Full throttle (`loom throttle full`): while on, agents carry the owner's ask through review, merge and QA with
/// no owner waits; only quality checks and critical acts hold. `id` is the `throttle.on` event's id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Throttle {
    pub id: String,
    pub by: String,
    pub since: Ts,
    pub until: Option<Ts>,
    /// The GitHub logins whose repos it covers, as the owner confirmed them.
    #[serde(default)]
    pub owners: Vec<String>,
    /// The organisations of those logins it covers, as the owner confirmed them.
    #[serde(default)]
    pub orgs: Vec<String>,
}

/// Full access for agents (`loom grant`): while it is active, agent callers pass the owner-only checks,
/// and what they do there is recorded with the grant. `id` is the `grant.given` event's id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub granted_by: String,
    pub granted_at: Ts,
    pub until: Option<Ts>,
    pub revoked_by: Option<String>,
    pub revoked_at: Option<Ts>,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanItem {
    pub key: String,
    pub id: String,
    pub title: String,
    pub repo: Option<String>,
    #[serde(rename = "type")]
    pub kind: WorkType,
    pub risk: Risk,
    pub priority: Priority,
    pub accountable_id: Option<String>,
    pub blocked_by: Vec<String>,
    pub domains: Vec<String>,
    pub proofs: Vec<String>,
    /// The plan item names a child the parent already has (`existing`): `--apply` keeps it instead of creating one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub existing: bool,
}

/// `work decompose` (dry run and `--apply`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Decomposition {
    pub parent_id: String,
    pub applied: bool,
    pub approved_by: Option<String>,
    pub items: Vec<PlanItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FindHit {
    pub id: String,
    pub title: String,
    pub state: WorkState,
    pub repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RebuildReport {
    pub events: i64,
    pub works: u32,
    pub runs: u32,
    pub decisions: u32,
    pub sessions: u32,
    /// Rows whose projection the replay corrected; 0 when the live columns were right.
    pub changed: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Doctor {
    pub db: String,
    pub config: String,
    pub schema_version: i64,
    pub journal_mode: String,
    pub integrity: String,
    pub events: i64,
    pub problems: Vec<String>,
    /// The caller's settings folder, the plugin there, each hook's last run and how loom is found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<Value>,
}

/// `/api/board`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub seq: i64,
    pub columns: Vec<BoardColumn>,
    pub team_prs: Vec<Pr>,
    /// The newest `synced_at` over all PRs: when GitHub data was last synced, if ever.
    pub gh_synced_at: Option<Ts>,
    /// Open decisions the owner can act on, oldest first.
    pub needs_you: Vec<Decision>,
    /// Always 0 since merges stopped asking; kept until the apps stop reading it.
    #[serde(default)]
    pub waiting_on_review: u32,
    pub capacity: Capacity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<crate::gh::pipeline::SyncHealth>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardColumn {
    pub state: WorkState,
    pub cards: Vec<WorkCard>,
}

/// One line of the activity feed (schema v11 `feed`, a projection): `domain::feed` writes it, `ops::feed` reads it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeedRow {
    pub id: String,
    pub at: Ts,
    pub seq: i64,
    pub upd_seq: i64,
    pub kind: String,
    pub verb: String,
    pub repo: Option<String>,
    pub branch: Option<String>,
    pub pr_url: Option<String>,
    pub person: Option<String>,
    pub actor_id: String,
    pub session_id: Option<String>,
    pub run_id: Option<String>,
    pub outcome: Option<String>,
    pub data: Value,
    pub works: Vec<String>,
}

str_enum!(RuleStatus { Proposed = "proposed", Active = "active", Retired = "retired" });

/// An owner rule (v19, `loom rule`): the owner's words, where it applies, and what it answers by itself.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// `R-<n>`; empty until stored.
    pub id: String,
    pub status: RuleStatus,
    /// `all`, `loom` or `repo:<key>`.
    pub scope: String,
    pub text: String,
    /// The owner's words, verbatim.
    pub source: String,
    /// Every one of these must be in a question for `answer` to answer it.
    #[serde(default)]
    pub when_words: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// A gate kind it passes once the council has nothing failing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<GateFor>,
    pub added_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_session: Option<String>,
    pub added_at: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_at: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_at: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retired_why: Option<String>,
}

/// A `lock run` waiting for a slot (v19): the heavy scheduler's queue.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LockWait {
    pub domain: String,
    pub pid: i64,
    pub host: String,
    pub run_id: Option<String>,
    pub session_id: Option<String>,
    /// 1 for release-blocking work, which goes first.
    pub priority: i64,
    pub command: Option<String>,
    pub queued_at: Ts,
    pub seen_at: Ts,
}

/// A heavy run that passed on an exact tree (v19).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedRun {
    pub key: String,
    pub tree: String,
    pub command: String,
    pub dir: String,
    pub ms: i64,
    pub at: Ts,
}
