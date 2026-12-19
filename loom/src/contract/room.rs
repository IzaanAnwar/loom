//! What the apps' Room, Today ask card and Brief read and send (LOOM-901). The Room shows state worked out from
//! facts (`room.now`), the four kinds of message that need someone (`room.talk`) and what ran out (`room.ended`);
//! nothing an agent wrote about itself. A brief keeps the owner's words exactly as said beside loom's reading of
//! them. Names follow Weft (`item-859`): asks, waits, claims, handoffs with readback.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::clock::Ts;

/// The operations the Room, the ask card and the Brief call, each with an args and a result fixture in
/// `fixtures/contract/room/`.
pub const ROOM_OPERATIONS: &[&str] = &[
    "room.now",
    "room.talk",
    "room.ended",
    "ask.answer",
    "ask.confirm",
    "brief.draft",
    "brief.read",
    "brief.start",
    "brief.steer.preview",
    "brief.steer.apply",
];

/// Every ask says what its asker does while it waits, when it ends, and what happens then. Nothing outlives
/// `ends`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskLife {
    /// The work that does not depend on the answer, which the asker does now; empty when it parks instead.
    pub meanwhile: String,
    pub ends: Ts,
    pub on_end: OnEnd,
}

/// What happens when an ask reaches its end unanswered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "then", rename_all = "snake_case", deny_unknown_fields)]
pub enum OnEnd {
    /// The asker goes on with this option or assumption, and the person sees it once in the digest.
    Default { option: String },
    /// The ask moves one step up its route; gates and permissions only ever do this.
    Escalate { to: String },
    /// The asker no longer needs it.
    Withdraw,
}

/// Something that ran out, with why, told once (Room → Ended, the "ended on their own" line on Today).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Ended {
    /// The object that ended: `D-n`, `M-n`, `W-n`, or a claim's target.
    pub id: String,
    pub object: EndedObject,
    /// What it was, in plain words.
    pub what: String,
    pub why: EndReason,
    /// What happened at its end, in plain words: "Kai plans as if the credit is cash".
    pub then: String,
    pub at: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EndedObject {
    Ask,
    Gate,
    Wait,
    Message,
    Request,
    Claim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The ask's end passed and its default ran.
    Defaulted,
    /// The ask's end passed and it moved up its route.
    Escalated,
    Withdrawn,
    /// A wait's deadline passed before its trigger.
    TimedOut,
    /// A message's session had ended, so it went to the parent.
    Forwarded,
    /// A claim's holder went quiet past its lease.
    Lapsed,
    /// A merge gate ended because the brief's agreed checks passed on the head.
    ChecksPassed,
    /// An answer an agent gave in the owner's name: read as never created.
    NeverCreated,
}

/// `room.now`: every outcome in flight and its lanes, worked out from claims, checks, waits and stage facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoomNow {
    /// "No two agents hold the same files. 3 waits armed, 0 model calls spent on them."
    pub summary: String,
    pub outcomes: Vec<Outcome>,
    /// Repos with commits loom has yet to judge (made outside any agent's command, or a branch moved with no
    /// entry): judged late against the reserved files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub late: Vec<String>,
    /// Facts that name no item, from members on several items (or none): shown once, for the member, never copied
    /// into each of its lanes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub members: Vec<MemberFacts>,
}

/// A member's waits and files that name no item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberFacts {
    pub holder: String,
    pub waits: Vec<WaitLine>,
    pub files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Outcome {
    pub work: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    pub lanes: Vec<Lane>,
}

/// One slice of an outcome held by one agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Lane {
    pub work: String,
    /// The session or subagent that holds it, as the room names it: `Kaze/builder-50`.
    pub holder: String,
    pub state: LaneState,
    /// One line in plain words, computed: "Building slice 3 of 5 since 09:40". Never agent text.
    pub line: String,
    pub since: Ts,
    pub checks: Vec<CheckDot>,
    pub waits: Vec<WaitLine>,
    /// The files its claim holds.
    pub files: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaneState {
    Building,
    Waiting,
    Blocked,
    Idle,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckDot {
    pub text: String,
    pub state: CheckState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Unproven,
    Running,
    Passing,
    Failing,
}

/// A wait the lane armed: what it waits on, and the model calls it cost (none on a mechanical outcome).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WaitLine {
    pub id: String,
    pub on: String,
    pub since: Ts,
    pub model_calls: u32,
}

/// `room.talk`: asks, objections, handoffs with readback and requests with a deadline; nothing else is a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoomTalk {
    pub items: Vec<Talk>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Talk {
    pub id: String,
    pub kind: TalkKind,
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    pub text: String,
    /// What answering it takes: "a review by 14:00, else it moves to the next reviewer".
    pub expects: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Ts>,
    /// Its states so far, oldest first: Sent, Accepted, Running; Raised, Disagreed, Check ran, Upheld.
    pub track: Vec<Step>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readback: Option<Readback>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TalkKind {
    Ask,
    Objection,
    Handoff,
    Request,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub what: String,
    pub at: Ts,
}

/// The receiver's synthesis of a handoff or a brief in its own words, beside what it was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Readback {
    pub text: String,
    pub verdict: ReadbackVerdict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReadbackVerdict {
    Pending,
    Understood,
    Mismatch,
}

/// `room.ended`: what ran out, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoomEnded {
    pub items: Vec<Ended>,
}

/// `ask.answer`: the person's words exactly as typed or said, or the option they tapped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskAnswerArgs {
    pub id: String,
    pub words: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picked: Option<String>,
    pub channel: AnswerChannel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnswerChannel {
    Desktop,
    Phone,
    Voice,
}

/// What `ask.answer` returns: the words kept as said, and the asker's reading of them to confirm when it is more
/// than a pick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskAnswered {
    pub id: String,
    pub words: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<String>,
    pub needs_confirm: bool,
}

/// `ask.confirm`: the person confirms the reading, or says it again in new words.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskConfirmArgs {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<String>,
}

/// A brief: the owner's words as said, loom's reading of them, and every version since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    /// `B-n`.
    pub id: String,
    pub version: u32,
    pub words: String,
    pub reading: Reading,
    pub state: BriefState,
    /// The outcome item Start created.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    pub versions: Vec<BriefVersion>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BriefState {
    Draft,
    Started,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BriefVersion {
    pub version: u32,
    pub at: Ts,
    /// The words that made this version: the brief's own, then each steer's.
    pub words: String,
}

/// How loom reads the owner's words: what should be true when the work is done, and how that is proven.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reading {
    pub outcome: String,
    pub done_when: Vec<Check>,
    /// The owner's earlier rules that apply, shown with their date and never applied unseen.
    pub rules: Vec<RuleChip>,
    /// At most two.
    pub questions: Vec<Question>,
    pub plan: Plan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub n: u32,
    pub text: String,
    pub removed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleChip {
    /// `R-n`.
    pub id: String,
    pub text: String,
    pub said_at: Ts,
    pub left_out: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub n: u32,
    pub text: String,
    pub call: Call,
    pub options: Vec<String>,
    /// Only on a technical call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Call {
    Technical,
    Value,
    Taste,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub lanes: Vec<PlanLane>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub likely: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<Ts>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanLane {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<String>,
    pub slices: Vec<Slice>,
}

/// One planned PR or step of a lane. Its id stays the same across brief versions, so a steer can name it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Slice {
    /// `S-n`, unique within the brief.
    pub id: String,
    pub title: String,
    /// The checks (`Check::n`) this slice proves; a steer reopens the slices whose checks change.
    pub proves: Vec<u32>,
}

/// `brief.draft`: new words for a new brief, or more words for a draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BriefDraftArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub words: String,
}

/// `brief.start`: the reading as the owner left it, with the questions answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BriefStartArgs {
    pub id: String,
    pub version: u32,
    pub reading: Reading,
}

/// `brief.steer.preview` and `brief.steer.apply`: a change to what "done" means, in words, with a picture saved
/// outside any worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SteerArgs {
    pub id: String,
    pub words: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
}

/// What a steer changes before it is applied: checks added and dropped, the slices it reopens, what it keeps, and
/// the lanes that must read it back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SteerImpact {
    pub id: String,
    pub from_version: u32,
    pub adds: Vec<Check>,
    pub drops: Vec<u32>,
    /// Slice ids whose checks change.
    pub reopens: Vec<String>,
    /// Slice ids that stay as they are.
    pub keeps: Vec<String>,
    /// The lanes (holders) that must read the change back.
    pub reaches: Vec<String>,
}

/// The JSON Schema of every Room and Brief contract type, by type name, generated from the types above: what
/// `fixtures/contract/room/schemas/` holds for apps that don't read Rust.
pub fn room_schemas() -> Vec<(&'static str, serde_json::Value)> {
    macro_rules! schemas {
        ($($t:ty),+) => { vec![$((stringify!($t), schemars::schema_for!($t).to_value())),+] };
    }
    schemas!(
        AskLife,
        Ended,
        RoomNow,
        RoomTalk,
        RoomEnded,
        AskAnswerArgs,
        AskAnswered,
        AskConfirmArgs,
        Brief,
        BriefDraftArgs,
        BriefStartArgs,
        SteerArgs,
        SteerImpact
    )
}
