use serde::{Deserialize, Serialize};

use crate::domain::event::ty;
use crate::domain::model::Event;

macro_rules! operations {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Operation {
            $(#[serde(rename = $name)] $variant,)+
        }

        impl Operation {
            pub const ALL: &[Self] = &[$(Self::$variant,)+];

            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $name,)+ }
            }

            pub fn parse(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|operation| operation.name() == name)
            }
        }
    };
}

operations! {
    Today => "today.get",
    AgentList => "agent.list",
    TeamList => "team.list",
    AgentGet => "agent.get",
    SharedList => "shared.list",
    SharedCreate => "shared.create",
    SharedOrder => "shared.order",
    SharedJira => "shared.jira",
    SharedEdit => "shared.edit",
    SharedComment => "shared.comment",
    SharedArchive => "shared.archive",
    SharedLinks => "shared.links",
    AgentOrder => "agent.order",
    AgentEdit => "agent.edit",
    AgentLink => "agent.link",
    SpacesList => "spaces.list",
    DecisionAnswer => "decision.answer",
    SettingsSet => "settings.set",
    ChangesPoll => "changes.poll",
    GithubStatus => "github.status",
    GithubConnectStart => "github.connect.start",
    GithubConnectPoll => "github.connect.poll",
    GithubDisconnect => "github.disconnect",
    GithubRepos => "github.repos",
    GithubReposPick => "github.repos.pick",
    // The web board's pages, native: Now and Decisions.
    NowGet => "now.get",
    HomeGet => "home.get",
    CardsList => "cards.list",
    BoardGet => "board.get",
    DecisionList => "decision.list",
    DecisionGet => "decision.get",
    DecisionCard => "decision.card",
    DecisionDone => "decision.done",
    DecisionDrop => "decision.drop",
    DecisionExplain => "decision.explain",
    DecisionSupersede => "decision.supersede",
    PlanApprove => "plan.approve",
    PresenceSet => "presence.set",
    // Room.
    RoomWho => "room.who",
    RoomChannels => "room.channels",
    RoomStream => "room.stream",
    RoomRead => "room.read",
    RoomMessage => "room.message",
    RoomPost => "room.post",
    RoomThreads => "room.threads",
    RoomThread => "room.thread",
    RoomDigest => "room.digest",
    RoomSearch => "room.search",
    RoomOwner => "room.owner",
    SecretSend => "secret.send",
    SecretWaiting => "secret.waiting",
    SecretOpen => "secret.open",
    // Agents and runs.
    AgentsList => "agents.list",
    RunGet => "run.get",
    SessionGet => "session.get",
    SessionMessage => "session.message",
    SessionName => "session.name",
    CoordGet => "coord.get",
    TeamGet => "team.get",
    CapacityGet => "capacity.get",
    ClaimRelease => "claim.release",
    AreaRelease => "area.release",
    // The item page.
    WorkGet => "work.get",
    WorkWhy => "work.why",
    WorkComment => "work.comment",
    WorkHandoffSet => "work.handoff.set",
    WorkPlan => "work.plan",
    WorkPlanLive => "work.plan.live",
    WorkPlanReport => "work.plan.report",
    WorkBurnUp => "work.burnup",
    WorkPrLink => "work.pr.link",
    WorkPrDismiss => "work.pr.dismiss",
    // Roadmap and plans.
    RoadmapGet => "roadmap.get",
    RoadmapSeen => "roadmap.seen",
    RoadmapPromote => "roadmap.promote",
    EpicsList => "epics.list",
    PlannedGet => "planned.get",
    PlannedIssue => "planned.issue",
    PlannedPark => "planned.park",
    OverviewGet => "overview.get",
    ProgressGet => "progress.get",
    FlowGet => "flow.get",
    // Insights and KPIs.
    InsightsGet => "insights.get",
    InsightsTeam => "insights.team",
    KpiGet => "kpi.get",
    // Releases, reviews, rules, mistakes and learning.
    ReleasesGet => "releases.get",
    TrainGet => "train.get",
    ReviewList => "review.list",
    ReviewSet => "review.set",
    RulesList => "rules.list",
    RuleConfirm => "rule.confirm",
    RuleRetire => "rule.retire",
    MistakesList => "mistakes.list",
    MistakeNote => "mistake.note",
    LearningGet => "learning.get",
    // Docs, search, feed, digest and settings.
    DocView => "doc.view",
    DocsRecent => "docs.recent",
    SearchQuery => "search.query",
    FeedGet => "feed.get",
    DigestGet => "digest.get",
    SettingsGet => "settings.get",
    SettingsList => "settings.list",
    CapacitySet => "capacity.set",
}

/// The agent board: work still going, or with `done` the newest finished items.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentListArgs {
    #[serde(default)]
    pub done: bool,
}

/// A person on the hub, as the new shared item dialog offers them for assignee.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Teammate {
    pub id: String,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemArgs {
    pub id: String,
}

/// `agent.order`: moves a local item to a plan lane (`now`, `next`, `later`), before `before` or at the lane's end.
/// It changes the plan and the order only; the stage stays what the facts say.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentOrder {
    pub id: String,
    pub before: Option<String>,
    pub horizon: crate::domain::model::Horizon,
}

/// `agent.edit`: renames a local item.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentEdit {
    pub id: String,
    pub title: String,
}

/// `agent.link`: this laptop's item `id` carries out the shared item `shared` on the hub it is linked to. Owner only.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentLinkArgs {
    pub id: String,
    pub shared: super::board::SharedId,
}

/// A space in the desktop app: one configured repo (`[gh.repos] key = "owner/name"`). An item belongs to it when
/// its repo is the key, the bare name or the `owner/name` slug.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub key: String,
    /// `owner/name`, or the entry as configured when it names no owner and `[gh] owner` is unset.
    pub repo: String,
    pub name: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAnswerArgs {
    pub id: String,
    pub answer: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingArgs {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangesArgs {
    pub after_seq: i64,
    pub limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChangesPage {
    pub events: Vec<Event>,
    pub next_seq: i64,
    pub changed: bool,
    pub has_more: bool,
    /// Something a page shows happened: an app reads its pages again for these, and only for these.
    pub has_facts: bool,
}

/// Events that record loom's own work: what a run used, the tools it called, the files it touched, locks, presence
/// and the like. A page shows none of them, so they never make an app read its pages again.
const BOOKKEEPING: &[&str] = &[
    ty::RUN_USAGE,
    ty::RUN_CHECK_STARTED,
    ty::RUN_CHECK_FINISHED,
    ty::TOOL_BASH,
    ty::FILE_CHANGED,
    ty::GIT_COMMIT,
    ty::GIT_PUSH,
    ty::WORKTREE_ADDED,
    ty::TEST_RAN,
    ty::JOB_STARTED,
    ty::JOB_ENDED,
    ty::SKILL_INVOKED,
    ty::INSTRUCTIONS_LOADED,
    ty::INSTRUCTIONS_READ,
    ty::COMMIT_SEEN,
    ty::JIRA_SEEN,
    ty::FLAKE_SEEN,
    ty::OWNER_PRESENCE,
    ty::LOCK_ACQUIRED,
    ty::LOCK_RELEASED,
    ty::LOCK_WAITED,
    ty::LOCK_RECLAIMED,
    ty::SECRET_USED,
    ty::GRANT_USED,
    ty::DOC_OPENED,
    ty::SESSION_PROCESS,
];

/// Whether an event of this kind is something a page shows.
pub fn is_fact(kind: &str) -> bool {
    !BOOKKEEPING.contains(&kind)
}

impl ChangesPage {
    pub fn new(events: Vec<Event>, next_seq: i64, changed: bool, has_more: bool) -> Self {
        let has_facts = events.iter().any(|event| is_fact(&event.kind));
        Self { events, next_seq, changed, has_more, has_facts }
    }
}

/// How loom reaches GitHub. `via` is `api` (Connect GitHub's token), `gh` (the gh CLI, until then) or `none`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GithubStatus {
    pub host: String,
    pub via: String,
    pub login: Option<String>,
    pub error: Option<String>,
    /// Whether `gh.client_id` names the OAuth app Connect GitHub signs in with.
    pub client_id_set: bool,
    /// The configured repos, as `owner/name`.
    pub repos: Vec<String>,
}

/// The code to enter on GitHub, and where.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GithubSignIn {
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    /// Seconds between `github.connect.poll` calls.
    pub interval: u64,
}

/// One `github.connect.poll`: `pending` (poll again after `interval`) or `connected`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GithubPoll {
    pub state: String,
    pub login: Option<String>,
    pub interval: u64,
}

/// A repo the signed-in person can pick; `key` when it is in `[gh.repos]` already.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GithubRepo {
    pub full_name: String,
    pub private: bool,
    pub archived: bool,
    pub key: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoPickArgs {
    /// `owner/name` of each repo to add to `[gh.repos]`.
    pub repos: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a run used or a lock taken is bookkeeping; an item, a decision or a message moving is a fact, and so is a
    /// kind this list has never heard of.
    #[test]
    fn only_what_a_page_shows_is_a_fact() {
        for kind in ["run.usage", "tool.bash", "lock.acquired", "owner.presence", "doc.opened"] {
            assert!(!is_fact(kind), "{kind}");
        }
        for kind in ["work.created", "work.stage_changed", "decision.asked", "msg.sent", "pr.opened", "kind.unheard_of"]
        {
            assert!(is_fact(kind), "{kind}");
        }
    }
}
