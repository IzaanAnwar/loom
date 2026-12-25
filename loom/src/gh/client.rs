//! The PR `gh api graphql` queries: the sync's light list and detail reads, and one PR by number. Read-only; the
//! one GitHub write is `writeback`.

use super::GhConfig;
use super::node::Response;
use crate::error::{Error, Result};

const PR_FIELDS: &str =
    "id number title url state isDraft createdAt updatedAt mergedAt closedAt body headRefName headRefOid headRepository { nameWithOwner } baseRefName baseRefOid
    baseRef { branchProtectionRule { requiresStrictStatusChecks requiredStatusCheckContexts }
      rules(first: 20) { pageInfo { hasNextPage }
        nodes { parameters { ... on RequiredStatusChecksParameters { requiredStatusChecks { context } } } } } }
    restarts: timelineItems(last: 1, itemTypes: [HEAD_REF_FORCE_PUSHED_EVENT, REOPENED_EVENT, READY_FOR_REVIEW_EVENT]) {
      nodes { ... on HeadRefForcePushedEvent { createdAt afterCommit { oid } } ... on ReopenedEvent { createdAt }
        ... on ReadyForReviewEvent { createdAt } } }
    author { login __typename } mergeCommit { oid } reviewDecision mergeable mergeStateStatus
    closingIssuesReferences(first: 10) { nodes { number repository { nameWithOwner } } }
    reviews(first: 50) { nodes { id state submittedAt author { login } } }
    commits(last: 1) { nodes { commit { oid tree { oid } statusCheckRollup { state contexts(first: 50) { pageInfo { hasNextPage } nodes {
      ... on CheckRun { name status conclusion startedAt completedAt detailsUrl steps(first: 1) { totalCount }
        annotations(first: 5) { nodes { message } } checkSuite { app { slug } branch { name }
          workflowRun { event databaseId workflow { databaseId } } } }
      ... on StatusContext { context state createdAt targetUrl } } } }
      checkSuites(first: 50) { pageInfo { hasNextPage }
        nodes { status conclusion createdAt app { slug } branch { name }
          workflowRun { event databaseId workflow { databaseId } } } } } } }
    recent: commits(last: 10) { totalCount nodes { commit { oid messageHeadline committedDate
      author { name user { login } } } } }
    changedFiles files(first: 100) { nodes { path changeType } }";

const OPEN_FIELDS: &str = "reviewRequests(first: 20) { nodes { requestedReviewer {
      ... on User { login } ... on Team { slug } ... on Bot { login } } } }";

fn fragments() -> String {
    format!("fragment pr on PullRequest {{ {PR_FIELDS} }}\nfragment openPr on PullRequest {{ ...pr {OPEN_FIELDS} }}\n")
}

/// What a sync says before the user's config names a GitHub owner and repos.
pub const NOT_SET_UP: &str = "no GitHub repos to sync yet: run `loom config init` in a clone (or `loom config set gh.owner <org>` and `loom config set gh.repos.<key> <repo>`)";

/// Open PRs per page of a repo's list, read oldest first to the end.
pub const OPEN_PAGE: u32 = 100;
/// Closed and merged PRs per page, read newest first back to the repo's last full read.
pub const DONE_PAGE: u32 = 50;

const RATE: &str = "rateLimit { cost remaining resetAt }";
const LIGHT_PAGE: &str = "fragment lightPage on PullRequestConnection { pageInfo { hasNextPage endCursor } nodes { \
    number url state isDraft updatedAt headRefOid baseRefName baseRefOid mergedAt closedAt } }";

/// Where a repo's list reads next: its first page, or after GitHub's cursor.
#[derive(Clone, Debug, PartialEq)]
pub enum Page {
    First,
    After(String),
}

/// One repo's next list pages; `None` for a list read to its end.
pub struct ListAsk<'a> {
    /// `owner/name`.
    pub repo: &'a str,
    pub open: Option<&'a Page>,
    pub done: Option<&'a Page>,
    /// Base branches whose tips to read, as `b0`, `b1`.
    pub bases: &'a [String],
}

/// The light list of each repo, one `r<i>` alias per ask: the PRs' state, head, base and last update, and the tips
/// of the asked base branches. Repo pull request lists page by GitHub's own cursors, which a search does not
/// promise beyond 1000 results.
pub fn list_query(asks: &[ListAsk]) -> Result<String> {
    let mut q = format!("query {{\n  {RATE}\n");
    for (i, a) in asks.iter().enumerate() {
        let (owner, name) = split_repo(a.repo)?;
        q.push_str(&format!("  r{i}: repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner databaseId"));
        if let Some(page) = a.open {
            let after = after(page)?;
            q.push_str(&format!(
                " open: pullRequests(states: OPEN, first: {OPEN_PAGE}, orderBy: {{field: CREATED_AT, direction: ASC}}{after}) {{ ...lightPage }}"
            ));
        }
        if let Some(page) = a.done {
            let after = after(page)?;
            q.push_str(&format!(
                " done: pullRequests(states: [CLOSED, MERGED], first: {DONE_PAGE}, orderBy: {{field: UPDATED_AT, direction: DESC}}{after}) {{ ...lightPage }}"
            ));
        }
        for (k, base) in a.bases.iter().enumerate() {
            if !safe_ref(base) {
                return Err(Error::internal(format!("not a branch name loom asks GitHub about: {base:?}")));
            }
            q.push_str(&format!(" b{k}: ref(qualifiedName: \"refs/heads/{base}\") {{ target {{ oid }} }}"));
        }
        q.push_str(" }\n");
    }
    q.push_str("}\n");
    q.push_str(LIGHT_PAGE);
    Ok(q)
}

/// Every field of each PR, one `p<i>` alias per `(owner/name, number)`.
pub fn detail_query(prs: &[(&str, i64)]) -> Result<String> {
    let mut q = format!("query {{\n  {RATE}\n");
    for (i, (repo, number)) in prs.iter().enumerate() {
        let (owner, name) = split_repo(repo)?;
        q.push_str(&format!(
            "  p{i}: repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner databaseId pullRequest(number: {number}) {{ ...openPr }} }}\n"
        ));
    }
    q.push_str("}\n");
    q.push_str(&fragments());
    Ok(q)
}

/// GitHub's node count for one PR read in full, from the page sizes in its fields.
pub fn detail_nodes() -> u32 {
    node_estimate(PR_FIELDS) + node_estimate(OPEN_FIELDS)
}

/// The nodes `fields` can return: each connection's `first` or `last` times those of the connections around it.
fn node_estimate(fields: &str) -> u32 {
    let mut total = 0;
    let mut scale = vec![1u32];
    let mut next: Option<u32> = None;
    let mut rest = fields;
    while let Some(c) = rest.chars().next() {
        match c {
            '(' => {
                let end = rest.find(')').unwrap_or(rest.len());
                next = page_size(&rest[..end]);
                rest = &rest[end..];
                continue;
            }
            '{' => {
                let outer = *scale.last().unwrap_or(&1);
                let inner = next.take().map_or(outer, |n| outer * n);
                if inner != outer {
                    total += inner;
                }
                scale.push(inner);
            }
            '}' => {
                scale.pop();
            }
            _ => {}
        }
        rest = &rest[c.len_utf8()..];
    }
    total
}

fn page_size(args: &str) -> Option<u32> {
    ["first:", "last:"].iter().find_map(|key| {
        let at = args.find(key)? + key.len();
        args[at..].trim_start().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    })
}

fn after(page: &Page) -> Result<String> {
    match page {
        Page::First => Ok(String::new()),
        Page::After(c) if !c.is_empty() && c.chars().all(|c| c.is_ascii_alphanumeric() || "+/=_-".contains(c)) => {
            Ok(format!(", after: \"{c}\""))
        }
        Page::After(c) => Err(Error::internal(format!("GitHub gave a cursor loom does not pass on: {c:?}"))),
    }
}

/// A branch name safe inside a query string.
pub fn safe_ref(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
}

fn split_repo(repo: &str) -> Result<(&str, &str)> {
    match repo.split_once('/') {
        Some((owner, name)) if super::is_slug(owner) && super::is_slug(name) => Ok((owner, name)),
        _ => Err(Error::usage(format!("not a GitHub repo loom can ask about: {repo:?}"))),
    }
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
    fn the_list_query_reads_light_fields_by_cursor_and_refuses_unsafe_names() {
        let bases = vec!["main".to_string()];
        let after = Page::After("Y3Vyc29yOnYyOpK5".into());
        let asks = [
            ListAsk { repo: "acme/acme-app", open: Some(&Page::First), done: Some(&Page::First), bases: &bases },
            ListAsk { repo: "otherowner/loom", open: Some(&after), done: None, bases: &[] },
        ];
        let q = list_query(&asks).unwrap();
        assert!(q.contains("r0: repository(owner: \"acme\", name: \"acme-app\")"), "{q}");
        assert!(
            q.contains("open: pullRequests(states: OPEN, first: 100, orderBy: {field: CREATED_AT, direction: ASC}) {")
        );
        assert!(q.contains(
            "done: pullRequests(states: [CLOSED, MERGED], first: 50, orderBy: {field: UPDATED_AT, direction: DESC})"
        ));
        assert!(q.contains("b0: ref(qualifiedName: \"refs/heads/main\") { target { oid } }"), "{q}");
        assert!(q.contains("r1: repository(owner: \"otherowner\", name: \"loom\")"));
        assert!(q.contains("after: \"Y3Vyc29yOnYyOpK5\") { ...lightPage }"), "{q}");
        assert!(q.contains("rateLimit { cost remaining resetAt }"));
        assert!(!q.contains("statusCheckRollup") && !q.contains("files("), "the list reads no details: {q}");

        let evil = [ListAsk { repo: "acme/a\") { evil }", open: Some(&Page::First), done: None, bases: &[] }];
        assert!(list_query(&evil).is_err());
        let cursor = Page::After("x\") { evil }".into());
        assert!(list_query(&[ListAsk { repo: "acme/app", open: Some(&cursor), done: None, bases: &[] }]).is_err());
        let branch = vec!["main\" evil".to_string()];
        assert!(list_query(&[ListAsk { repo: "acme/app", open: None, done: None, bases: &branch }]).is_err());
    }

    #[test]
    fn the_detail_query_reads_every_field_per_pr() {
        let q = detail_query(&[("acme/acme-app", 12), ("acme/acme-cert-manager", 7)]).unwrap();
        assert!(q.contains("p0: repository(owner: \"acme\", name: \"acme-app\") { nameWithOwner databaseId pullRequest(number: 12) { ...openPr } }"));
        assert!(q.contains("p1: repository(owner: \"acme\", name: \"acme-cert-manager\")"));
        assert!(q.contains("files(first: 100) { nodes { path changeType } }"));
        assert!(q.contains("requiredStatusChecks { context }"), "{q}");
        assert!(q.contains("checkSuites(first: 50) { pageInfo { hasNextPage }"), "{q}");
        assert!(q.contains("nodes { status conclusion createdAt app { slug }"), "{q}");
        assert!(q.contains("restarts: timelineItems(last: 1, itemTypes: [HEAD_REF_FORCE_PUSHED_EVENT"), "{q}");
        assert!(q.contains("rateLimit { cost remaining resetAt }"));
    }

    #[test]
    fn a_prs_node_count_multiplies_nested_page_sizes() {
        assert_eq!(node_estimate("a(first: 10) { nodes { b(last: 5) { x } c } } d(number: 3) { y }"), 60);
        let n = detail_nodes();
        assert!((500..800).contains(&n), "contexts 50 x annotations 5 dominate: {n}");
    }
}
