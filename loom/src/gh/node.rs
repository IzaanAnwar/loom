//! The GraphQL response shapes `client` asks for.

use serde::Deserialize;

use crate::clock::Ts;

#[derive(Debug, Default, Deserialize)]
pub struct Response {
    pub data: Option<Data>,
    #[serde(default)]
    pub errors: Vec<GqlError>,
}

#[derive(Debug, Deserialize)]
pub struct GqlError {
    pub message: String,
    /// GitHub's error kind, such as `RATE_LIMITED` or `RESOURCE_LIMITS_EXCEEDED`.
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// The fields it failed on; the first is the alias.
    #[serde(default)]
    pub path: Vec<serde_json::Value>,
}

impl GqlError {
    /// The alias the error belongs to, when it names one.
    pub fn alias(&self) -> Option<&str> {
        self.path.first().and_then(serde_json::Value::as_str)
    }

    /// GitHub refused the query as too big for one call.
    pub fn too_big(&self) -> bool {
        self.kind.as_deref() == Some("RESOURCE_LIMITS_EXCEEDED")
            || self.message.contains("Resource limits for this query exceeded")
    }

    /// GitHub gave up on the query as taking too long.
    pub fn too_slow(&self) -> bool {
        self.message.contains(super::prs::TIMEOUT_MESSAGE)
    }

    /// GitHub's rate limit for this sign-in is spent.
    pub fn rate_limited(&self) -> bool {
        matches!(self.kind.as_deref(), Some("RATE_LIMIT" | "RATE_LIMITED"))
            || self.message.to_ascii_lowercase().contains("rate limit")
    }
}

/// An answer whose fields are aliases (`r0`, `p3`), read one by one.
#[derive(Debug, Deserialize)]
pub struct Aliased {
    pub data: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub errors: Vec<GqlError>,
}

/// What a call cost against GitHub's hourly rate limit, and what is left.
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimit {
    pub cost: u32,
    pub remaining: u32,
    pub reset_at: Option<Ts>,
}

/// One PR as the light list reads it: enough to tell whether it changed.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LightPr {
    pub number: i64,
    pub url: String,
    /// OPEN, CLOSED or MERGED.
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
    pub updated_at: Option<Ts>,
    pub head_ref_oid: Option<String>,
    pub base_ref_name: Option<String>,
    pub base_ref_oid: Option<String>,
    pub merged_at: Option<Ts>,
    pub closed_at: Option<Ts>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    pub has_next_page: bool,
    pub end_cursor: Option<String>,
}

/// One page of a repo's PR list.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LightPage {
    #[serde(default)]
    pub page_info: PageInfo,
    #[serde(default)]
    pub nodes: Vec<Option<LightPr>>,
}

/// One repo's answer to the list query: its open and done pages, and its base branches' tips (`b0`, `b1`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoList {
    pub name_with_owner: String,
    pub database_id: Option<i64>,
    pub open: Option<LightPage>,
    pub done: Option<LightPage>,
    #[serde(flatten)]
    pub refs: std::collections::BTreeMap<String, serde_json::Value>,
}

/// `open` and `done` answer the sync of every repo; `r0` answers `--pr`.
#[derive(Debug, Default, Deserialize)]
pub struct Data {
    pub open: Option<Nodes<SearchPr>>,
    pub done: Option<Nodes<SearchPr>>,
    pub r0: Option<RepoNode>,
}

impl Data {
    /// Every PR with its `owner/name`.
    pub fn prs(&self) -> Vec<(&str, &PrNode)> {
        let mut out: Vec<(&str, &PrNode)> = self
            .open
            .iter()
            .chain(self.done.iter())
            .flat_map(|n| n.iter())
            .map(|s| (s.repository.name_with_owner.as_str(), &s.pr))
            .collect();
        if let Some(r) = &self.r0 {
            out.extend(r.pull_request.iter().map(|p| (r.name_with_owner.as_str(), p)));
        }
        out
    }

    /// GitHub's id for each repo the response names.
    pub fn repo_ids(&self) -> std::collections::BTreeMap<String, i64> {
        let searched = self.open.iter().chain(self.done.iter()).flat_map(|n| n.iter()).map(|s| &s.repository);
        let mut out: std::collections::BTreeMap<String, i64> =
            searched.filter_map(|r| Some((r.name_with_owner.clone(), r.database_id?))).collect();
        if let Some(r) = &self.r0
            && let Some(id) = r.database_id
        {
            out.insert(r.name_with_owner.clone(), id);
        }
        out
    }
}

#[derive(Debug, Deserialize)]
pub struct SearchPr {
    pub repository: RepoName,
    #[serde(flatten)]
    pub pr: PrNode,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadRepo {
    pub name_with_owner: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoNode {
    pub name_with_owner: String,
    /// GitHub's id for the repo, which a rename or a new repo with the old name doesn't take over.
    #[serde(default)]
    pub database_id: Option<i64>,
    pub pull_request: Option<PrNode>,
}

#[derive(Debug, Deserialize)]
pub struct Nodes<T> {
    #[serde(default = "Vec::new")]
    pub nodes: Vec<Option<T>>,
}

impl<T> Default for Nodes<T> {
    fn default() -> Self {
        Nodes { nodes: Vec::new() }
    }
}

impl<T> Nodes<T> {
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.nodes.iter().flatten()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrNode {
    /// GitHub's node id for the PR: another repo that takes its name and number never has it.
    #[serde(default)]
    pub id: Option<String>,
    pub number: i64,
    pub title: String,
    pub url: String,
    /// OPEN, CLOSED or MERGED.
    pub state: String,
    pub is_draft: bool,
    pub created_at: Ts,
    /// Moves on commits, reviews and comments: the activity `review.stale_days` measures.
    pub updated_at: Option<Ts>,
    pub merged_at: Option<Ts>,
    pub closed_at: Option<Ts>,
    pub body: Option<String>,
    pub head_ref_name: String,
    pub head_ref_oid: Option<String>,
    /// Where the head branch lives: the fork, for a fork's PR; none once that repository is gone.
    #[serde(default)]
    pub head_repository: Option<HeadRepo>,
    pub base_ref_name: Option<String>,
    /// The base branch's tip as GitHub has it.
    #[serde(default)]
    pub base_ref_oid: Option<String>,
    #[serde(default)]
    pub base_ref: Option<BaseRef>,
    /// The latest event that starts the PR's workflows again on an unchanged head: a force push, a reopen or a
    /// draft marked ready.
    #[serde(default)]
    pub restarts: Option<Nodes<Restart>>,
    pub author: Option<Login>,
    pub merge_commit: Option<Oid>,
    pub review_decision: Option<String>,
    /// MERGEABLE, CONFLICTING or UNKNOWN.
    pub mergeable: Option<String>,
    /// CLEAN, BEHIND, BLOCKED, DIRTY, UNSTABLE, HAS_HOOKS, DRAFT or UNKNOWN.
    pub merge_state_status: Option<String>,
    #[serde(default)]
    pub review_requests: Nodes<ReviewRequest>,
    #[serde(default)]
    pub reviews: Nodes<ReviewNode>,
    #[serde(default)]
    pub closing_issues_references: Nodes<IssueNode>,
    /// `files` holds the first 100 of `changed_files`.
    pub files: Option<Nodes<FileNode>>,
    pub changed_files: Option<u32>,
    #[serde(default)]
    pub commits: Nodes<CommitNode>,
    /// The head's last 10 commits, oldest first, and how many the PR has.
    pub recent: Option<History>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub total_count: u32,
    #[serde(default)]
    pub nodes: Vec<Option<HistoryNode>>,
}

#[derive(Debug, Deserialize)]
pub struct HistoryNode {
    pub commit: HistoryCommit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryCommit {
    pub oid: String,
    #[serde(default)]
    pub message_headline: String,
    pub committed_date: Option<Ts>,
    pub author: Option<GitAuthor>,
}

#[derive(Debug, Deserialize)]
pub struct GitAuthor {
    pub name: Option<String>,
    pub user: Option<UserLogin>,
}

#[derive(Debug, Deserialize)]
pub struct UserLogin {
    pub login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Login {
    pub login: String,
    #[serde(rename = "__typename", default)]
    pub typename: String,
}

#[derive(Debug, Deserialize)]
pub struct Oid {
    pub oid: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRequest {
    pub requested_reviewer: Option<Reviewer>,
}

#[derive(Debug, Deserialize)]
pub struct Reviewer {
    pub login: Option<String>,
    pub slug: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewNode {
    pub id: String,
    /// APPROVED, CHANGES_REQUESTED, COMMENTED, DISMISSED or PENDING.
    pub state: String,
    pub submitted_at: Option<Ts>,
    pub author: Option<Login>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueNode {
    pub number: i64,
    pub repository: RepoName,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoName {
    pub name_with_owner: String,
    #[serde(default)]
    pub database_id: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileNode {
    pub path: String,
    /// ADDED, MODIFIED, DELETED, RENAMED, COPIED or CHANGED; a RENAMED or COPIED path's source isn't listed.
    #[serde(default)]
    pub change_type: Option<String>,
}

/// A timeline event after which GitHub runs the PR's workflows again: a force push names the head it pushed.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Restart {
    pub created_at: Option<Ts>,
    #[serde(default)]
    pub after_commit: Option<Oid>,
}

/// The PR's base branch, with its protection rule when the token may read it.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaseRef {
    pub branch_protection_rule: Option<ProtectionRule>,
    /// The repository rules (rulesets) on the branch that GitHub shows to anyone who may read the repo.
    #[serde(default)]
    pub rules: Option<Paged<BranchRule>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionRule {
    /// GitHub's "Require branches to be up to date before merging".
    #[serde(default)]
    pub requires_strict_status_checks: bool,
    /// The checks the rule requires to pass, by name.
    #[serde(default)]
    pub required_status_check_contexts: Option<Vec<Option<String>>>,
}

/// One ruleset rule on the base branch; only a required-checks rule has `required_status_checks`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchRule {
    #[serde(default)]
    pub parameters: Option<RuleParameters>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleParameters {
    #[serde(default)]
    pub required_status_checks: Option<Vec<RequiredCheck>>,
}

#[derive(Debug, Deserialize)]
pub struct RequiredCheck {
    pub context: String,
}

#[derive(Debug, Deserialize)]
pub struct CommitNode {
    pub commit: Commit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub oid: String,
    /// The commit's tree: the code itself, whatever commit or branch carries it.
    pub tree: Option<Oid>,
    pub status_check_rollup: Option<Rollup>,
    /// The head's check suites, which GitHub makes at the push before their checks exist.
    #[serde(default)]
    pub check_suites: Option<Paged<HeadSuite>>,
}

/// One page of a connection, and whether GitHub has more.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paged<T> {
    #[serde(default = "Vec::new")]
    pub nodes: Vec<Option<T>>,
    pub page_info: Option<CheckPage>,
}

impl<T> Paged<T> {
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.nodes.iter().flatten()
    }

    /// GitHub has more than this page.
    pub fn truncated(&self) -> bool {
        self.page_info.as_ref().is_some_and(|p| p.has_next_page)
    }
}

/// A check suite on the head commit.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeadSuite {
    /// REQUESTED, QUEUED, IN_PROGRESS, WAITING, PENDING or COMPLETED.
    pub status: String,
    /// How a completed suite ended: SUCCESS, FAILURE, STARTUP_FAILURE, ACTION_REQUIRED, CANCELLED and so on.
    pub conclusion: Option<String>,
    pub created_at: Option<Ts>,
    pub app: Option<CheckApp>,
    pub branch: Option<CheckBranch>,
    pub workflow_run: Option<CheckWorkflowRun>,
}

#[derive(Debug, Deserialize)]
pub struct Rollup {
    /// SUCCESS, FAILURE, ERROR, PENDING or EXPECTED.
    pub state: String,
    #[serde(default)]
    pub contexts: CheckContexts,
}

impl Rollup {
    /// The head has more checks than the first page loom reads.
    pub fn truncated(&self) -> bool {
        self.contexts.page_info.as_ref().is_some_and(|p| p.has_next_page)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckContexts {
    #[serde(flatten)]
    pub checks: Nodes<CheckContext>,
    pub page_info: Option<CheckPage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckPage {
    pub has_next_page: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckSuite {
    /// The app that runs the suite: `github-actions` for a workflow's jobs.
    pub app: Option<CheckApp>,
    pub branch: Option<CheckBranch>,
    pub workflow_run: Option<CheckWorkflowRun>,
}

#[derive(Debug, Deserialize)]
pub struct CheckApp {
    pub slug: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepCount {
    pub total_count: u32,
}

#[derive(Debug, Deserialize)]
pub struct Annotations {
    pub nodes: Vec<Annotation>,
}

#[derive(Debug, Deserialize)]
pub struct Annotation {
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CheckBranch {
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckWorkflowRun {
    pub event: Option<String>,
    /// The run's id: a later run of the same workflow has a higher one.
    pub database_id: Option<i64>,
    pub workflow: Option<WorkflowRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRef {
    pub database_id: Option<i64>,
}

/// A CheckRun (name, status, conclusion) or a StatusContext (context, state).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckContext {
    pub name: Option<String>,
    pub status: Option<String>,
    pub conclusion: Option<String>,
    pub started_at: Option<Ts>,
    pub completed_at: Option<Ts>,
    pub details_url: Option<String>,
    /// How many steps a job ran: none for a job GitHub never started on a runner.
    pub steps: Option<StepCount>,
    /// What GitHub noted on a job: why it never started, for one it refused.
    pub annotations: Option<Annotations>,
    pub check_suite: Option<CheckSuite>,
    pub context: Option<String>,
    pub state: Option<String>,
    pub created_at: Option<Ts>,
    pub target_url: Option<String>,
}
