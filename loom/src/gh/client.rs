//! The PR `gh api graphql` call of each sync. Read-only; the one GitHub write is `writeback`.

use super::GhConfig;
use super::node::Response;
use crate::clock::Ts;
use crate::error::{Error, Result};

const OPEN_LIMIT: u32 = 100;
const DONE_LIMIT: u32 = 30;
const PR_FIELDS: &str =
    "id number title url state isDraft createdAt updatedAt mergedAt closedAt body headRefName headRefOid headRepository { nameWithOwner } baseRefName baseRefOid
    baseRef { branchProtectionRule { requiresStrictStatusChecks requiredStatusCheckContexts }
      rules(first: 20) { pageInfo { hasNextPage }
        nodes { parameters { ... on RequiredStatusChecksParameters { requiredStatusChecks { context } } } } } }
    baseRepository { viewerPermission }
    restarts: timelineItems(last: 1, itemTypes: [HEAD_REF_FORCE_PUSHED_EVENT, REOPENED_EVENT, READY_FOR_REVIEW_EVENT]) {
      nodes { ... on HeadRefForcePushedEvent { createdAt afterCommit { oid } } ... on ReopenedEvent { createdAt }
        ... on ReadyForReviewEvent { createdAt } } }
    author { login __typename } mergeCommit { oid } reviewDecision mergeable mergeStateStatus
    closingIssuesReferences(first: 10) { nodes { number repository { nameWithOwner } } }
    reviews(first: 50) { nodes { id state submittedAt author { login } } }
    commits(last: 1) { nodes { commit { oid tree { oid } statusCheckRollup { state contexts(first: 50) { pageInfo { hasNextPage } nodes {
      ... on CheckRun { name status conclusion startedAt completedAt detailsUrl steps(first: 1) { totalCount }
        annotations(first: 5) { nodes { message } } checkSuite { app { slug } branch { name } workflowRun { event } } }
      ... on StatusContext { context state createdAt targetUrl } } } }
      checkSuites(first: 50) { pageInfo { hasNextPage }
        nodes { status conclusion createdAt app { slug } branch { name } workflowRun { event } } } } } }
    recent: commits(last: 10) { totalCount nodes { commit { oid messageHeadline committedDate
      author { name user { login } } } } }
    changedFiles files(first: 100) { nodes { path changeType } }";

const OPEN_FIELDS: &str = "reviewRequests(first: 20) { nodes { requestedReviewer {
      ... on User { login } ... on Team { slug } ... on Bot { login } } } }";

fn fragments() -> String {
    format!("fragment pr on PullRequest {{ {PR_FIELDS} }}\nfragment openPr on PullRequest {{ ...pr {OPEN_FIELDS} }}\n")
}

/// Two searches over every configured repo in one call: the open PRs with their review requests,
/// and the PRs closed or merged since `done_since` (which is how a merge is seen). One `repository` alias
/// per repo made GitHub time out (HTTP 502) at eleven repos; the searches answer in about six seconds.
/// What a sync says before the user's config names a GitHub owner and repos.
pub const NOT_SET_UP: &str = "no GitHub repos to sync yet: run `loom config init` in a clone (or `loom config set gh.owner <org>` and `loom config set gh.repos.<key> <repo>`)";

pub fn repos_query(cfg: &GhConfig, done_since: Ts) -> Result<String> {
    let repos = repo_qualifiers(cfg)?;
    let since = done_since.to_string();
    let since = since.split('.').next().unwrap_or(&since);
    Ok(format!(
        "query {{\n  open: search(query: \"is:pr is:open sort:updated-desc {repos}\", type: ISSUE, first: {OPEN_LIMIT}) {{ nodes {{ ... on PullRequest {{ repository {{ nameWithOwner databaseId }} ...openPr }} }} }}\n  \
         done: search(query: \"is:pr is:closed sort:updated-desc updated:>={since}Z {repos}\", type: ISSUE, first: {DONE_LIMIT}) {{ nodes {{ ... on PullRequest {{ repository {{ nameWithOwner databaseId }} ...pr }} }} }}\n}}\n{}",
        fragments()
    ))
}

pub(super) fn repo_qualifiers(cfg: &GhConfig) -> Result<String> {
    if cfg.repos.is_empty() {
        return Err(Error::usage(NOT_SET_UP));
    }
    Ok(cfg.full_repos()?.iter().map(|repo| format!("repo:{repo}")).collect::<Vec<_>>().join(" "))
}

pub fn pr_query(owner: &str, name: &str, number: i64) -> String {
    format!(
        "query {{ r0: repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner databaseId pullRequest(number: {number}) {{ ...openPr }} }} }}\n{}",
        fragments()
    )
}

pub fn run(query: &str, deadline: std::time::Duration) -> Result<Response> {
    let body = super::host::graphql(query, deadline).map_err(Error::internal)?;
    match serde_json::from_slice::<Response>(&body) {
        Ok(r) if r.data.is_some() => Ok(r),
        Ok(r) if !r.errors.is_empty() => Err(Error::internal(format!(
            "gh graphql: {}",
            r.errors.iter().map(|e| e.message.as_str()).collect::<Vec<_>>().join("; ")
        ))),
        _ => Err(Error::internal(format!(
            "gh api graphql: not a GraphQL answer: {}",
            String::from_utf8_lossy(&body).chars().take(200).collect::<String>()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_searches_every_repo_and_refuses_unsafe_names() {
        let mut c = GhConfig { owner: "acme".into(), ..Default::default() };
        c.repos.insert("app".into(), "acme-app".into());
        c.repos.insert("cm".into(), "acme-cert-manager".into());
        let since: Ts = "2026-11-03T10:00:00.250Z".parse().unwrap();
        let q = repos_query(&c, since).unwrap();
        assert!(q.contains("repository { nameWithOwner databaseId }"), "{q}");
        assert!(q.contains("files(first: 100) { nodes { path changeType } }"));
        assert!(
            q.contains("baseRef { branchProtectionRule { requiresStrictStatusChecks requiredStatusCheckContexts }")
        );
        assert!(q.contains("requiredStatusChecks { context }"), "{q}");
        assert!(q.contains("checkSuites(first: 50) { pageInfo { hasNextPage }"), "{q}");
        assert!(q.contains("nodes { status conclusion createdAt app { slug }"), "{q}");
        assert!(q.contains("baseRepository { viewerPermission }"), "{q}");
        assert!(q.contains("restarts: timelineItems(last: 1, itemTypes: [HEAD_REF_FORCE_PUSHED_EVENT"), "{q}");
        assert!(q.contains("\"is:pr is:open sort:updated-desc repo:acme/acme-app repo:acme/acme-cert-manager\""));
        assert!(q.contains("is:pr is:closed sort:updated-desc updated:>=2026-11-03T10:00:00Z repo:"));
        c.repos.insert("loom".into(), "otherowner/loom".into());
        let q = repos_query(&c, since).unwrap();
        assert_eq!(q.matches("repo:otherowner/loom").count(), 2);
        c.repos.insert("x".into(), "a\") { evil }".into());
        assert!(repos_query(&c, since).is_err());
    }
}
