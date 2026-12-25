use serde::{Deserialize, Serialize};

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
    WorkSince => "work.since",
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
    GithubCloneSet => "github.clone.set",
    // The web board's pages, native: Now and Decisions.
    TownSnapshot => "town.snapshot",
    TownNext => "town.next",
    TownPin => "town.pin",
    TownUnpin => "town.unpin",
    TownHold => "town.hold",
    TownRoute => "town.route",
    TownSay => "town.say",
    TownReceipts => "town.receipts",
    TownPlaque => "town.plaque",
    TownLaws => "town.laws",
    TownLawMake => "town.law.make",
    TownLawRevoke => "town.law.revoke",
    TownYard => "town.yard",
    TownAnswer => "town.answer",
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
    // Needs you: what the owner can act on now, and the Merge button of a ready PR.
    NeedsYouGet => "needs_you.get",
    NeedsYouMerge => "needs_you.merge",
    NeedsYouHold => "needs_you.hold",
    NeedsYouBatch => "needs_you.batch",
    NeedsYouRemind => "needs_you.remind",
    NeedsYouRun => "needs_you.run",
    NeedsYouApply => "needs_you.apply",
    // Room.
    RoomWho => "room.who",
    RoomNow => "room.now",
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
    RoomSnapshot => "room.snapshot",
    RoomEvents => "room.events",
    RoomDeskPin => "room.desk.pin",
    RoomDeskUnpin => "room.desk.unpin",
    RoomDeskHold => "room.desk.hold",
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
    SearchPreview => "search.preview",
    SearchChat => "search.chat",
    SearchRecent => "search.recent",
    SearchLog => "search.log",
    FeedGet => "feed.get",
    DigestGet => "digest.get",
    SettingsGet => "settings.get",
    SettingsList => "settings.list",
    CapacitySet => "capacity.set",
    // This Mac's health: the strip, freeing disk, and stopping loom's leftover processes.
    HealthGet => "health.get",
    CleanPreview => "clean.preview",
    CleanApply => "clean.apply",
    IdleList => "idle.list",
    IdleStop => "idle.stop",
    // Sessions: resume one in a terminal, or restore every one cut off.
    SessionsList => "sessions.list",
    SessionResume => "session.resume",
    SessionsRestore => "sessions.restore",
    SessionDescribe => "session.describe",
    // Full throttle: the owner turns it on with his system check; off needs none.
    ThrottleOn => "throttle.on",
    ThrottleOff => "throttle.off",
    // The owner's levers: stop, rest and wake agents; an item's lifecycle.
    SessionRest => "session.rest",
    SessionWake => "session.wake",
    SessionStop => "session.stop",
    RunStop => "run.stop",
    RunResume => "run.resume",
    WorkNew => "work.new",
    WorkStart => "work.start",
    WorkCancel => "work.cancel",
    WorkSnooze => "work.snooze",
    WorkHorizon => "work.horizon",
    WorkBlock => "work.block",
    WorkUnblock => "work.unblock",
    WorkDone => "work.done",
    WorkDoneCheck => "work.done.check",
    EvidenceQa => "evidence.qa",
    SharedArchiveMany => "shared.archive.many",
}

/// The agent board: work still going, or with `done` the newest finished items.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentListArgs {
    #[serde(default)]
    pub done: bool,
}

/// `work.since`: what moved after `since` (when the owner last looked at Work), and what is stuck.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkSinceArgs {
    pub since: crate::clock::Ts,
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

/// `sessions.restore`: the session ids the page showed in its restore banner; only those still due are opened.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionsRestoreArgs {
    pub ids: Vec<String>,
}

/// `session.describe`: a session's description; `refresh` asks a small model, `text` writes it by hand.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionDescribeArgs {
    pub id: String,
    #[serde(default)]
    pub refresh: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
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
    /// The local clone loom reads the repo's commits in, when it has one.
    #[serde(default)]
    pub clone: Option<String>,
    /// Whether loom found that clone by itself, rather than from `[gh] clones` or `clone_dirs`.
    #[serde(default)]
    pub clone_found: bool,
}

/// `github.clone.set`: the checkout `dir` becomes repo `key`'s clone, as `[gh.clone_dirs]` in loom.toml.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloneSetArgs {
    pub key: String,
    pub dir: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAnswerArgs {
    pub id: String,
    pub answer: String,
    /// The ask as the owner saw it when he answered: refused if it has been reworded since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<AskSeen>,
}

/// All the owner read of an ask, as its card showed it: the question, its options and what each does, the situation
/// and why it matters.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AskSeen {
    pub what: String,
    pub ask: String,
    pub options: Vec<String>,
    pub does: Vec<String>,
    pub situation: Option<String>,
    pub why: Option<String>,
}

/// `settings.set`: a new value, or null to go back to the default.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingArgs {
    pub key: String,
    pub value: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangesArgs {
    pub after_seq: i64,
    pub limit: usize,
}

/// One `changes.poll`: where the cursor is now and whether anything changed since it.
#[derive(Debug, Serialize, Deserialize)]
pub struct ChangesPage {
    pub next_seq: i64,
    pub changed: bool,
    pub has_more: bool,
    /// Something a page shows happened (`event::refreshes_pages`): an app reads its pages again for these, and only
    /// for these.
    pub has_facts: bool,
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
