//! Arguments of the desktop's page operations: one native screen for each page of the retired web board. Results
//! are the same domain types the board's JSON API returned; `CONTRACT.md` lists each operation.

use serde::{Deserialize, Serialize};

use crate::domain::model::{ClaimKind, Decision, DecisionState, DetectedBy, Horizon};

/// `decision.list`: the decisions in one state, open by default.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionListArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<DecisionState>,
    /// Only the latest this many, by when each was last answered or closed, latest first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// A decision as `decision.list` and the item page send it: the record, and who answered it in the owner's words
/// (`decide::answered_words`), which the apps show as they are.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DecisionRow {
    #[serde(flatten)]
    pub decision: Decision,
    pub answered_words: String,
}

/// `decision.explain`: "Explain more", with the owner's note for the asker.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExplainArgs {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `decision.supersede`: a new answer to an answered decision, and why.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupersedeArgs {
    pub id: String,
    pub answer: String,
    pub reason: String,
}

/// `needs_you.merge`: the Merge button of a ready PR's row: the PR, and the head the row showed, so only that head
/// merges.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsYouMergeArgs {
    pub pr: String,
    pub head: String,
}

/// `needs_you.hold`: puts a row's decision or PR (`subject`) on hold with why, or takes it off (`on` false, the "Off
/// hold" button).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsYouHoldArgs {
    pub subject: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `needs_you.batch`: a bulk button ("Merge 8 ready PRs", "Approve Kai's 4 gates"): exactly the rows it listed, each
/// at the head it showed. One system check covers them all; if any changed, nothing is done.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsYouBatchArgs {
    pub kind: crate::domain::ops::needs_you::BulkKind,
    pub items: Vec<crate::domain::ops::needs_you::BulkItem>,
}

/// `needs_you.remind`: a chore's "Remind me": it leaves Needs you for `hours` (a day by default).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsYouRemindArgs {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<u64>,
}

/// `needs_you.run`: a Run ask's button: the script runs only while it holds what the row showed (`sha256`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NeedsYouRunArgs {
    pub id: String,
    pub sha256: String,
}

/// `plan.approve`: "Approve and create" on a proposed plan: its parent item and the plan's approval decision.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanApproveArgs {
    pub id: String,
    pub decision: String,
}

/// `presence.set`: away for a duration (`12h`), or back at the desk when left out.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AwayArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub away_for: Option<String>,
}

/// `throttle.on`: full throttle for a duration (`12h`) or until a time (to keep the end when turning it on again
/// with new logins); 24h when both are left out, 7 days at most.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThrottleOnArgs {
    #[serde(default, rename = "for", skip_serializing_if = "Option::is_none")]
    pub span: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<crate::clock::Ts>,
}

/// `room.stream`: one channel's messages (`all` when left out), older than `before`; loom's notices only with
/// `notices` (agent chatter stays muted by default).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<i64>,
    #[serde(default)]
    pub notices: bool,
}

/// `room.read`: the owner read a channel up to a message seq (its end when left out); `all` marks every channel.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadArgs {
    pub channel: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upto: Option<i64>,
}

/// `room.post`: the owner speaks to a person or session (`to`), in an item's thread (`work`), or in answer to a
/// message (`reply_to`). `kind` is `fyi` (default), `request` or `handoff`; `by` a request's deadline (`30m`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `to` is a teammate on another laptop (`person` or `person/session`), as the hub lists them: it must be on this
    /// laptop's team, never a local session or mailbox of the same name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub teammate: bool,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// `room.search`: messages with these words, in one item's thread when `work` is set.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomSearchArgs {
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
}

/// `room.events`: the room map's feed after `since_seq`, at most `limit` events (500).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomEventsArgs {
    pub since_seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `room.desk.pin`: the owner dropped a roommate at (x, z) metres on the floor.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeskPinArgs {
    pub session: String,
    pub x: f64,
    pub z: f64,
}

/// `room.desk.unpin`: "Let loom place it".
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeskArgs {
    pub session: String,
}

/// `room.desk.hold`: a drag began or the pointer is over the map: loom moves no desk for `secs` (at most 600).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeskHoldArgs {
    pub secs: u64,
}

/// `room.threads` and `room.digest`: the last `hours` (a week and a day by default).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoursArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<u64>,
}

/// `secret.send`: text end-to-end encrypted to each linked laptop of one teammate (`loom room secret send`). The
/// value never reaches a log, the room or another person.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSendArgs {
    pub to: String,
    pub label: String,
    pub value: String,
}

impl std::fmt::Debug for SecretSendArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretSendArgs").field("to", &self.to).field("label", &self.label).finish_non_exhaustive()
    }
}

/// `session.message`: the owner messages a session; it reads it on its next turn.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageArgs {
    pub id: String,
    pub text: String,
}

/// `claim.release`: the owner frees a session's claim on a PR, item or branch.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimArgs {
    pub kind: ClaimKind,
    pub target: String,
}

/// `area.release`: the owner frees a session's area claim in a repo.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaArgs {
    pub repo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glob: Option<String>,
}

/// `session.name`: a session's display name.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameArgs {
    pub id: String,
    pub name: String,
}

/// `work.comment`: a comment on an item; `mirror` also posts it on the item's linked issue.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommentArgs {
    pub id: String,
    pub body_md: String,
    #[serde(default)]
    pub mirror: bool,
}

/// `work.handoff.set`: a new version of the item's pinned handoff note.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffArgs {
    pub id: String,
    pub body_md: String,
}

/// `work.pr.link` and `work.pr.dismiss`: accept or dismiss a proposed PR link (a PR URL).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrLinkArgs {
    pub id: String,
    pub pr: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `work.plan`: an item's horizon and rank. A plan, never a stage.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanArgs {
    pub id: String,
    pub horizon: Horizon,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rank: Option<f64>,
}

/// `roadmap.promote`: the owner puts an epic and its waiting children on now.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromoteArgs {
    pub id: String,
}

/// `roadmap.get`: with finished epics since a time.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoadmapArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_since: Option<String>,
}

/// `roadmap.seen`: the plan changes the owner has seen, up to an event seq.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeenArgs {
    pub seq: i64,
}

/// `planned.issue`: plan a GitHub issue (`owner/name#n`) as an item.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueArgs {
    pub issue: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon: Option<Horizon>,
}

/// `planned.park`: park untriaged issues (every one when `refs` is empty).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParkArgs {
    #[serde(default)]
    pub refs: Vec<String>,
}

/// `progress.get` and `flow.get`: how many weeks back.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeeksArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weeks: Option<u32>,
}

/// `team.get`: how many days back (default 14).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DaysArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
}

/// `insights.get` and `kpi.get`: a window (`90d`) and, for KPIs, a grouping (`repo`, `kind`).
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// `insights.team`: the hub's team insights over `days` and its weekly charts over `weeks`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamInsightsArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weeks: Option<u32>,
}

/// `train.get`: one service's train, or every service's.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrainArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

/// `review.set`: the owner's review profile layer for a repo with no REVIEW.md.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewSetArgs {
    pub repo: String,
    pub body_md: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// `rule.retire`: reject a proposed rule or retire a confirmed one, and why.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetireArgs {
    pub id: String,
    pub why: String,
}

/// `mistake.note`: the owner's note on a mistake, with the fields it sets.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MistakeNoteArgs {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_by: Option<DetectedBy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impact: Option<String>,
}

/// `doc.view`: one local document by its absolute path (`loom doc open`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocArgs {
    pub path: String,
}

/// `search.query`: loom's search, as the owner sees it. `quick` is the as-you-type pass (words only); `kinds`
/// keeps those kinds (`item`, `pr`, `message`, `session`, `prompt`, `answer`, `doc`, ...).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchArgs {
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quick: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
    /// The words as typed: no search of a spelling nearby when they match nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

/// `search.preview`: one search doc's text, by its id (a prompt, an answer, a report or a doc section).
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchPreviewArgs {
    pub id: String,
}

/// `search.chat`: the conversation around transcript line `at` of a session.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchChatArgs {
    pub session: String,
    pub at: i64,
}

/// `search.log`: one palette search, logged when a row opens or the palette closes on a query.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchLogArgs {
    pub q: String,
    pub results: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clicked_rank: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms_to_click: Option<i64>,
}

/// `feed.get`: the activity feed, filtered; `before` is the previous page's `next`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeedArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// `capacity.set`: the owner's builder and heavy-run limits, in force at the next admit.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapacityArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builders: Option<u32>,
    /// Drops the owner's builder ceiling: builders follow the machine again (the Settings page's "Follow the machine").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_builders: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heavy: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// `clean.apply`: removes the items a preview listed, by their `what`, and nothing else.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanApplyArgs {
    pub only: Vec<String>,
}

/// `idle.stop`: stops these of loom's leftover processes, each with what runs under it.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdleStopArgs {
    pub pids: Vec<u32>,
}
