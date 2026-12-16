//! The PR `gh api graphql` call of each sync. Read-only; the one GitHub write is `writeback`.

use super::node::Response;
use super::{GhConfig, is_slug};
use crate::clock::Ts;
use crate::error::{Error, Result};

const OPEN_LIMIT: u32 = 100;
const DONE_LIMIT: u32 = 30;
const PR_FIELDS: &str =
    "number title url state isDraft createdAt updatedAt mergedAt closedAt body headRefName headRefOid baseRefName baseRefOid
    author { login __typename } mergeCommit { oid } reviewDecision mergeable mergeStateStatus
    closingIssuesReferences(first: 10) { nodes { number repository { nameWithOwner } } }
    reviews(first: 50) { nodes { id state submittedAt author { login } } }
    commits(last: 1) { nodes { commit { oid statusCheckRollup { state contexts(first: 50) { pageInfo { hasNextPage } nodes {
      ... on CheckRun { name status conclusion startedAt completedAt detailsUrl checkSuite { branch { name } workflowRun { event } } }
      ... on StatusContext { context state createdAt targetUrl } } } } } } }
    recent: commits(last: 10) { totalCount nodes { commit { oid messageHeadline committedDate
      author { name user { login } } } } }
    changedFiles files(first: 100) { nodes { path changeType } }";

const OPEN_FIELDS: &str = "reviewRequests(first: 20) { nodes { requestedReviewer {
      ... on User { login } ... on Team { slug } ... on Bot { login } } } }";

fn fragments(trunks: &[String]) -> String {
    format!(
        "fragment pr on PullRequest {{ {PR_FIELDS} }}\nfragment openPr on PullRequest {{ ...pr {OPEN_FIELDS} }}\n{}",
        trunk_fragment(trunks)
    )
}

/// Final review S1: the repo's default branch and each trunk's tip as GitHub has them, so the local clone's refs
/// are never taken on trust. A trunk name that isn't a plain branch name is left out of the query text.
fn trunk_fragment(trunks: &[String]) -> String {
    let refs: Vec<String> = trunks
        .iter()
        .filter(|t| is_branch(t))
        .enumerate()
        .map(|(i, t)| format!("t{i}: ref(qualifiedName: \"refs/heads/{t}\") {{ name target {{ oid }} }}"))
        .collect();
    format!("fragment trunks on Repository {{ defaultBranchRef {{ name target {{ oid }} }} {} }}", refs.join(" "))
}

/// A branch name safe in the query text: slug characters and `/`, no `..`, no leading or trailing `/`.
fn is_branch(s: &str) -> bool {
    s.split('/').all(is_slug) && !s.contains("..")
}

/// Two searches over every configured repo in one call: the open PRs with their review requests,
/// and the PRs closed or merged since `done_since` (which is how a merge is seen). One `repository` alias
/// per repo made GitHub time out (HTTP 502) at eleven repos; the searches answer in about six seconds.
/// What a sync says before the user's config names a GitHub owner and repos.
pub const NOT_SET_UP: &str = "no GitHub repos to sync yet: run `loom config init` in a clone (or `loom config set gh.owner <org>` and `loom config set gh.repos.<key> <repo>`)";

pub fn repos_query(cfg: &GhConfig, trunks: &[String], done_since: Ts) -> Result<String> {
    let repos = repo_qualifiers(cfg)?;
    let since = done_since.to_string();
    let since = since.split('.').next().unwrap_or(&since);
    Ok(format!(
        "query {{\n  open: search(query: \"is:pr is:open sort:updated-desc {repos}\", type: ISSUE, first: {OPEN_LIMIT}) {{ nodes {{ ... on PullRequest {{ repository {{ nameWithOwner ...trunks }} ...openPr }} }} }}\n  \
         done: search(query: \"is:pr is:closed sort:updated-desc updated:>={since}Z {repos}\", type: ISSUE, first: {DONE_LIMIT}) {{ nodes {{ ... on PullRequest {{ repository {{ nameWithOwner ...trunks }} ...pr }} }} }}\n}}\n{}",
        fragments(trunks)
    ))
}

pub(super) fn repo_qualifiers(cfg: &GhConfig) -> Result<String> {
    if cfg.repos.is_empty() {
        return Err(Error::usage(NOT_SET_UP));
    }
    Ok(cfg.full_repos()?.iter().map(|repo| format!("repo:{repo}")).collect::<Vec<_>>().join(" "))
}

pub fn pr_query(owner: &str, name: &str, number: i64, trunks: &[String]) -> String {
    format!(
        "query {{ r0: repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner ...trunks pullRequest(number: {number}) {{ ...openPr }} }} }}\n{}",
        fragments(trunks)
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
        let trunks = vec!["main".to_string(), "release/v2".to_string(), "x\") { evil }".to_string()];
        let q = repos_query(&c, &trunks, since).unwrap();
        assert!(q.contains("t1: ref(qualifiedName: \"refs/heads/release/v2\")"), "{q}");
        assert!(!q.contains("evil"), "an unsafe trunk name stays out of the query");
        assert!(q.contains("repository { nameWithOwner ...trunks }") && q.contains("baseRefOid"));
        assert!(q.contains("files(first: 100) { nodes { path changeType } }"));
        assert!(q.contains("\"is:pr is:open sort:updated-desc repo:acme/acme-app repo:acme/acme-cert-manager\""));
        assert!(q.contains("is:pr is:closed sort:updated-desc updated:>=2026-11-03T10:00:00Z repo:"));
        c.repos.insert("loom".into(), "otherowner/loom".into());
        let q = repos_query(&c, &trunks, since).unwrap();
        assert_eq!(q.matches("repo:otherowner/loom").count(), 2);
        c.repos.insert("x".into(), "a\") { evil }".into());
        assert!(repos_query(&c, &trunks, since).is_err());
    }
}
