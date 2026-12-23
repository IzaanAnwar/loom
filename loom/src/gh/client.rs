//! The PR `gh api graphql` call of each sync. Read-only; the one GitHub write is `writeback`.

use serde::{Deserialize, Serialize};

use super::GhConfig;
use super::node::{Data, GqlError, Nodes, Response, SearchPr};
use crate::clock::Ts;
use crate::error::{Error, Result};

/// Open PRs per page of the sync's search.
const OPEN_PAGE: u32 = 100;
/// The most results GitHub's search gives.
const SEARCH_MAX: u32 = 1000;
const DONE_LIMIT: u32 = 30;
const PR_FIELDS: &str =
    "id number title url state isDraft createdAt updatedAt mergedAt closedAt body headRefName headRefOid headRepository { nameWithOwner } baseRefName baseRefOid
    baseRef { branchProtectionRule { requiresStrictStatusChecks requiredStatusCheckContexts }
      rules(first: 20) { pageInfo { hasNextPage }
        nodes { parameters { ... on RequiredStatusChecksParameters { requiredStatusChecks { context } } } } } }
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
    Ok(format!(
        "query {{\n  {}\n  {}\n}}\n{}",
        Search::Open.field(&repos, done_since, OPEN_PAGE, None),
        Search::Done.field(&repos, done_since, DONE_LIMIT, None),
        fragments()
    ))
}

/// The part of GitHub's answer that says a query asked for too much at once.
const RESOURCE_LIMITS: &str = "Resource limits for this query exceeded";

/// A repo whose PRs one search read in pages smaller than usual, and the page size GitHub took.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageFallback {
    pub repo: String,
    /// `open` or `done`.
    pub search: String,
    pub page: u32,
}

impl PageFallback {
    pub fn text(&self) -> String {
        format!(
            "{}'s {} PRs were read {} at a time: a bigger page is over GitHub's resource limit",
            self.repo, self.search, self.page
        )
    }
}

/// The two searches of a sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Search {
    Open,
    Done,
}

impl Search {
    fn name(self) -> &'static str {
        match self {
            Search::Open => "open",
            Search::Done => "done",
        }
    }

    /// The usual page size.
    fn page(self) -> u32 {
        match self {
            Search::Open => OPEN_PAGE,
            Search::Done => DONE_LIMIT,
        }
    }

    /// The most PRs read: every open one (GitHub's search stops at 1000), the latest closed ones.
    fn limit(self) -> u32 {
        match self {
            Search::Open => SEARCH_MAX,
            Search::Done => DONE_LIMIT,
        }
    }

    /// The search over `repos` (`repo:` qualifiers), `first` PRs after the cursor `after`.
    fn field(self, repos: &str, done_since: Ts, first: u32, after: Option<&str>) -> String {
        let since = done_since.to_string();
        let since = since.split('.').next().unwrap_or(&since);
        let (filter, fragment) = match self {
            Search::Open => ("is:pr is:open sort:updated-desc".to_string(), "openPr"),
            Search::Done => (format!("is:pr is:closed sort:updated-desc updated:>={since}Z"), "pr"),
        };
        let after = after.map(|c| format!(", after: \"{c}\"")).unwrap_or_default();
        format!(
            "{}: search(query: \"{filter} {repos}\", type: ISSUE, first: {first}{after}) {{ pageInfo {{ hasNextPage endCursor }} nodes {{ ... on PullRequest {{ repository {{ nameWithOwner databaseId }} ...{fragment} }} }} }}",
            self.name()
        )
    }

    fn nodes(self, data: &mut Data) -> &mut Nodes<SearchPr> {
        match self {
            Search::Open => data.open.get_or_insert_with(Nodes::default),
            Search::Done => data.done.get_or_insert_with(Nodes::default),
        }
    }
}

/// Whether GitHub refused the query as over its per-query resource limit.
fn too_big(answer: &Result<Response>) -> bool {
    match answer {
        Err(e) => e.message.contains(RESOURCE_LIMITS),
        Ok(r) => r.errors.iter().any(|e| e.message.contains(RESOURCE_LIMITS)),
    }
}

/// The cursor of a search's next page, when there is one and it is safe to put in a query.
fn next_cursor(nodes: &Nodes<SearchPr>) -> Option<String> {
    let page = nodes.page.as_ref().filter(|p| p.has_next_page && !nodes.nodes.is_empty())?;
    page.end_cursor.clone().filter(|c| c.chars().all(|ch| ch.is_ascii_alphanumeric() || "+/=_-".contains(ch)))
}

/// Every open PR of every repo and those closed since `done_since`. One call reads all repos, and the open search
/// reads on by cursor to its end. When GitHub refuses a page as too big, each repo is read on its own with pages
/// halved until GitHub takes them; a repo it still refuses is an error of the answer, and the other repos are kept.
/// `run` asks GitHub one query.
pub fn sync_prs(cfg: &GhConfig, done_since: Ts, run: &mut dyn FnMut(&str) -> Result<Response>) -> Result<Response> {
    let repos = repo_qualifiers(cfg)?;
    let all = run(&repos_query(cfg, done_since)?);
    if !too_big(&all) {
        let mut resp = all?;
        let data = resp.data.get_or_insert_with(Data::default);
        let open = Search::Open.nodes(data);
        let Some(after) = next_cursor(open) else { return Ok(resp) };
        let read = read_search(&repos, Search::Open, done_since, Some((after, open.nodes.len() as u32)), run);
        if read.errors.is_empty() && read.page == OPEN_PAGE {
            open.nodes.extend(read.nodes);
            return Ok(resp);
        }
    }
    let mut out = Response { data: Some(Data::default()), ..Default::default() };
    for repo in cfg.full_repos()? {
        for search in [Search::Open, Search::Done] {
            let read = read_search(&format!("repo:{repo}"), search, done_since, None, run);
            let errors = read.errors.into_iter().map(|message| GqlError { message: format!("{repo}: {message}") });
            out.errors.extend(errors);
            if read.page > 0 && read.page < search.page() {
                out.pages.push(PageFallback { repo: repo.clone(), search: search.name().into(), page: read.page });
            }
            search.nodes(out.data.get_or_insert_with(Data::default)).nodes.extend(read.nodes);
        }
    }
    Ok(out)
}

/// One search, read page by page.
struct SearchRead {
    nodes: Vec<Option<SearchPr>>,
    /// The page size GitHub took; 0 when it refused even one PR.
    page: u32,
    errors: Vec<String>,
}

/// Reads a search over `repos` up to its limit, from a cursor and the count already read when given, halving the
/// page each time GitHub refuses it as too big.
fn read_search(
    repos: &str,
    search: Search,
    done_since: Ts,
    from: Option<(String, u32)>,
    run: &mut dyn FnMut(&str) -> Result<Response>,
) -> SearchRead {
    let mut read = SearchRead { nodes: Vec::new(), page: search.page(), errors: Vec::new() };
    let (mut after, before) = from.map_or((None, 0), |(cursor, count)| (Some(cursor), count));
    while before + (read.nodes.len() as u32) < search.limit() {
        let first = read.page.min(search.limit() - before - read.nodes.len() as u32);
        let field = search.field(repos, done_since, first, after.as_deref());
        let answer = run(&format!("query {{\n  {field}\n}}\n{}", fragments()));
        if too_big(&answer) {
            if read.page == 1 {
                read.page = 0;
                let what = search.name();
                read.errors.push(format!("GitHub refused even one PR per page of its {what} PRs ({RESOURCE_LIMITS})"));
                break;
            }
            read.page /= 2;
            continue;
        }
        let resp = match answer {
            Ok(resp) => resp,
            Err(e) => {
                read.errors.push(e.message);
                break;
            }
        };
        read.errors.extend(resp.errors.into_iter().map(|e| e.message));
        let mut data = resp.data.unwrap_or_default();
        let nodes = std::mem::take(search.nodes(&mut data));
        after = next_cursor(&nodes);
        read.nodes.extend(nodes.nodes);
        if after.is_none() {
            break;
        }
    }
    read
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
        assert!(q.contains("\"is:pr is:open sort:updated-desc repo:acme/acme-app repo:acme/acme-cert-manager\""));
        assert!(q.contains("is:pr is:closed sort:updated-desc updated:>=2026-11-03T10:00:00Z repo:"));
        c.repos.insert("loom".into(), "otherowner/loom".into());
        let q = repos_query(&c, since).unwrap();
        assert_eq!(q.matches("repo:otherowner/loom").count(), 2);
        c.repos.insert("x".into(), "a\") { evil }".into());
        assert!(repos_query(&c, since).is_err());
    }

    fn two_repos() -> GhConfig {
        let mut c = GhConfig { owner: "acme".into(), ..Default::default() };
        c.repos.insert("app".into(), "acme-app".into());
        c.repos.insert("cm".into(), "acme-cm".into());
        c
    }

    /// A fake GitHub with `n` PRs in each search of each repo: it refuses a page bigger than `max` and any query
    /// naming `refused`, and pages by offset cursors.
    fn github<'a>(
        max: u32,
        refused: &'static str,
        n: u32,
        calls: &'a mut Vec<String>,
    ) -> impl FnMut(&str) -> Result<Response> + 'a {
        move |q: &str| {
            calls.push(q.lines().nth(1).unwrap_or_default().split(" {").next().unwrap_or_default().to_string());
            let first: u32 = q
                .split("type: ISSUE, first: ")
                .nth(1)
                .unwrap()
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .unwrap()
                .parse()
                .unwrap();
            if first > max || q.contains(refused) {
                return Err(Error::internal("gh graphql: Resource limits for this query exceeded."));
            }
            let search = if q.contains("open: search") { "open" } else { "done" };
            let repo = q.split("repo:").nth(1).unwrap().split(['"', ' ']).next().unwrap().to_string();
            let from: u32 = q.split("after: \"").nth(1).map_or(0, |c| c.split('"').next().unwrap().parse().unwrap());
            let to = (from + first).min(n);
            let nodes: Vec<_> = (from..to)
                .map(|i| {
                    serde_json::json!({"repository": {"nameWithOwner": repo, "databaseId": 1}, "number": i + 1,
                    "title": "t", "url": format!("https://github.com/{repo}/pull/{}", i + 1), "state": "OPEN",
                    "isDraft": false, "createdAt": "2026-11-03T10:00:00Z", "headRefName": "b"})
                })
                .collect();
            let page = serde_json::json!({"hasNextPage": to < n, "endCursor": to.to_string()});
            Ok(serde_json::from_value(serde_json::json!({"data": {search: {"pageInfo": page, "nodes": nodes}}}))
                .unwrap())
        }
    }

    fn counts(r: &Response) -> (usize, usize) {
        let data = r.data.as_ref().unwrap();
        (data.open.as_ref().map_or(0, |n| n.iter().count()), data.done.as_ref().map_or(0, |n| n.iter().count()))
    }

    /// A page GitHub refuses as too big is read again per repo at half the size, every PR still read.
    #[test]
    fn a_page_over_githubs_limit_is_read_again_in_halves() {
        let since: Ts = "2026-11-03T10:00:00Z".parse().unwrap();
        let mut calls = Vec::new();
        let resp = sync_prs(&two_repos(), since, &mut github(30, "never", 70, &mut calls)).unwrap();
        assert_eq!(counts(&resp), (140, 60), "70 open PRs and 30 closed ones in each repo");
        assert!(resp.errors.is_empty(), "{:?}", resp.errors);
        let fell = |repo: &str| PageFallback { repo: repo.into(), search: "open".into(), page: 25 };
        assert_eq!(resp.pages, vec![fell("acme/acme-app"), fell("acme/acme-cm")]);
        assert!(resp.pages[0].text().contains("acme/acme-app's open PRs were read 25 at a time"));

        let mut calls = Vec::new();
        let resp = sync_prs(&two_repos(), since, &mut github(100, "never", 70, &mut calls)).unwrap();
        assert_eq!((calls.len(), resp.pages.len()), (1, 0), "one call for every repo while GitHub takes it");
    }

    /// Every open PR is read, past the first page, both in one call for all repos and repo by repo.
    #[test]
    fn every_open_pr_is_read_to_the_end() {
        let since: Ts = "2026-11-03T10:00:00Z".parse().unwrap();
        let mut one = GhConfig { owner: "acme".into(), ..Default::default() };
        one.repos.insert("pki".into(), "acme-pki".into());
        let mut calls = Vec::new();
        let resp = sync_prs(&one, since, &mut github(100, "never", 250, &mut calls)).unwrap();
        assert_eq!(counts(&resp).0, 250, "all 250 open PRs");
        assert_eq!(calls.len(), 3, "the first call, then two more pages: {calls:?}");
        assert!(resp.errors.is_empty() && resp.pages.is_empty());

        let mut calls = Vec::new();
        let resp = sync_prs(&two_repos(), since, &mut github(40, "never", 250, &mut calls)).unwrap();
        assert_eq!(counts(&resp), (500, 60), "all 250 open PRs of each repo, read 25 at a time");
        assert!(resp.errors.is_empty(), "{:?}", resp.errors);
    }

    /// A repo GitHub refuses even one PR at a time is an error of the sync; the other repos are still read.
    #[test]
    fn a_repo_github_always_refuses_leaves_the_others_synced() {
        let since: Ts = "2026-11-03T10:00:00Z".parse().unwrap();
        let mut calls = Vec::new();
        let resp = sync_prs(&two_repos(), since, &mut github(100, "repo:acme/acme-cm", 5, &mut calls)).unwrap();
        assert_eq!(counts(&resp), (5, 5), "acme-app's PRs are read");
        assert_eq!(resp.errors.len(), 2, "{:?}", resp.errors);
        assert!(resp.errors.iter().all(|e| e.message.starts_with("acme/acme-cm: GitHub refused even one PR per page")));
        assert!(resp.pages.is_empty(), "no page size worked for acme-cm");
    }
}
