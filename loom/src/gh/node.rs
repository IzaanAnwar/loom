//! The GraphQL response shapes `client` asks for.

use serde::Deserialize;

use crate::clock::Ts;

#[derive(Debug, Deserialize)]
pub struct Response {
    pub data: Option<Data>,
    #[serde(default)]
    pub errors: Vec<GqlError>,
}

#[derive(Debug, Deserialize)]
pub struct GqlError {
    pub message: String,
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

    /// Final review S1: what GitHub reported about `repo`'s trunks (its default branch and each `[gate.merge]
    /// trunks` branch that exists); the first time the repo appears says it.
    pub fn trunks(&self, repo: &str) -> Option<&Trunks> {
        self.open
            .iter()
            .chain(self.done.iter())
            .flat_map(|n| n.iter())
            .map(|s| (&s.repository.name_with_owner, &s.repository.trunks))
            .chain(self.r0.iter().map(|r| (&r.name_with_owner, &r.trunks)))
            .find(|(name, _)| name.as_str() == repo)
            .map(|(_, t)| t)
    }
}

/// A repository's `...trunks` fields: its default branch and the trunk refs, each aliased `t<n>`.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Trunks {
    pub default_branch_ref: Option<RefNode>,
    #[serde(flatten)]
    pub refs: std::collections::BTreeMap<String, serde_json::Value>,
}

impl Trunks {
    /// Default branch first, then each trunk ref GitHub found, as (branch, commit id); none twice.
    pub fn tips(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let more = self.refs.values().filter_map(|v| serde_json::from_value::<RefNode>(v.clone()).ok());
        for r in self.default_branch_ref.iter().cloned().chain(more) {
            if let Some(oid) = r.target.and_then(|t| t.oid)
                && !out.iter().any(|(n, _)| *n == r.name)
            {
                out.push((r.name, oid));
            }
        }
        out
    }

    /// The default branch's name, when GitHub said it.
    pub fn default_branch(&self) -> Option<&str> {
        self.default_branch_ref.as_ref().map(|r| r.name.as_str())
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct RefNode {
    pub name: String,
    pub target: Option<RefTarget>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RefTarget {
    pub oid: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SearchPr {
    pub repository: RepoName,
    #[serde(flatten)]
    pub pr: PrNode,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoNode {
    pub name_with_owner: String,
    pub pull_request: Option<PrNode>,
    #[serde(flatten)]
    pub trunks: Trunks,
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
    pub base_ref_name: Option<String>,
    /// The base branch's tip as GitHub has it.
    #[serde(default)]
    pub base_ref_oid: Option<String>,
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
    #[serde(flatten)]
    pub trunks: Trunks,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileNode {
    pub path: String,
    /// ADDED, MODIFIED, DELETED, RENAMED, COPIED or CHANGED; a RENAMED or COPIED path's source isn't listed.
    #[serde(default)]
    pub change_type: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CommitNode {
    pub commit: Commit,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub oid: String,
    pub status_check_rollup: Option<Rollup>,
}

#[derive(Debug, Deserialize)]
pub struct Rollup {
    /// SUCCESS, FAILURE, ERROR, PENDING or EXPECTED.
    pub state: String,
    #[serde(default)]
    pub contexts: CheckContexts,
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
    pub branch: Option<CheckBranch>,
    pub workflow_run: Option<CheckWorkflowRun>,
}

#[derive(Debug, Deserialize)]
pub struct CheckBranch {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct CheckWorkflowRun {
    pub event: Option<String>,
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
    pub check_suite: Option<CheckSuite>,
    pub context: Option<String>,
    pub state: Option<String>,
    pub created_at: Option<Ts>,
    pub target_url: Option<String>,
}
