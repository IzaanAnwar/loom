//! What follows a PR and who works beside the owner: the people's issues, issues linked to work, the
//! workflow runs on merge commits (deploys) and the tags that contain them. One GraphQL call for the first
//! three; tags come from the local clones.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use serde_json::Value;

use super::{GhConfig, is_slug};
use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::{Error, Result};

const ISSUES_PER_SEARCH: u32 = 50;
const ALL_ISSUES: u32 = 100;
/// Commits read per branch asked about, newest first.
pub const BRANCH_COMMITS: u32 = 20;
/// What the feed shows of a branch commit, and whether a PR brought it (a merge) or it was pushed directly.
const COMMIT_FIELDS: &str =
    "messageHeadline committedDate author { name user { login } } associatedPullRequests(first: 1) { totalCount }";
/// Each commit's first 20 check suites, and their jobs when a `[deploy.repos]` entry names one (`CI/qa`).
fn suites(jobs: bool) -> String {
    let runs = if jobs { " checkRuns(first: 50) { nodes { name status conclusion } }" } else { "" };
    format!(
        "checkSuites(first: 20) {{ nodes {{ id status conclusion createdAt updatedAt branch {{ name }} \
         workflowRun {{ url event workflow {{ name }} }}{runs} }} }}"
    )
}

/// What one lineage call asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// GitHub logins whose issues (authored or assigned) are synced.
    pub people: Vec<String>,
    /// Only issues updated since then; None reads every open one.
    pub since: Option<Ts>,
    /// `owner/name#N` issues linked to work, read whatever their state.
    pub linked: Vec<String>,
    /// (owner/name, sha) merge commits whose workflow runs are read.
    pub commits: Vec<(String, String)>,
    /// Every open issue in the repos too, whoever wrote it: the Planned page's untriaged issues.
    pub all_issues: bool,
    /// Branches whose recent commits' runs are read: where a later QA deploy of an undeployed merge would be.
    pub branches: Vec<BranchAsk>,
    /// (workflow, job) pairs a `[deploy.repos]` entry `workflow/job` names (CER-170): each such job's own result
    /// is read as a run named `workflow/job`.
    pub jobs: Vec<(String, String)>,
    /// CER-506: tag families whose newest tags and their runs are read, to see a prod deploy pass.
    pub tags: Vec<TagAsk>,
}

/// The newest `TAGS_PER_FAMILY` tags of `repo` (owner/name) whose name holds `family` (`rel-v`, `obs.v`), or the
/// next ones after the page cursor `after`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TagAsk {
    pub repo: String,
    pub family: String,
    pub after: Option<String>,
}

pub const TAGS_PER_FAMILY: u32 = 5;

/// The commits on `branch` of `repo` (owner/name) since `since`, at most `BRANCH_COMMITS`.
#[derive(Clone, Debug, PartialEq)]
pub struct BranchAsk {
    pub repo: String,
    pub branch: String,
    pub since: Ts,
}

impl Ask {
    pub fn is_empty(&self) -> bool {
        self.people.is_empty()
            && self.linked.is_empty()
            && self.commits.is_empty()
            && self.branches.is_empty()
            && self.tags.is_empty()
            && !self.all_issues
    }
}

fn is_branch(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('/')
        && !s.contains("..")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

const ISSUE_FIELDS: &str = "fragment issue on Issue { number title url state updatedAt repository { nameWithOwner } \
     author { login } assignees(first: 10) { nodes { login } } labels(first: 20) { nodes { name } } }";

fn split_ref(r: &str) -> Option<(&str, &str, i64)> {
    let (repo, n) = r.split_once('#')?;
    let (owner, name) = repo.split_once('/')?;
    let n: i64 = n.parse().ok()?;
    (is_slug(owner) && is_slug(name)).then_some((owner, name, n))
}

fn is_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// A GraphQL page cursor as GitHub writes them (base64 text), so one never carries a quote into the query.
fn is_cursor(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | ':' | '_' | '-'))
}

/// The query, or None when there is nothing to ask. Logins, repos and shas are checked, so no config value or
/// synced string reaches the GraphQL text unvalidated.
pub fn query(cfg: &GhConfig, ask: &Ask) -> Result<Option<String>> {
    if ask.is_empty() {
        return Ok(None);
    }
    let repos = super::client::repo_qualifiers(cfg)?;
    let mut parts = Vec::new();
    let state = match ask.since {
        Some(t) => {
            let t = t.to_string();
            format!("updated:>={}Z", t.split('.').next().unwrap_or(&t))
        }
        None => "is:open".to_string(),
    };
    for (i, login) in ask.people.iter().enumerate() {
        if !is_slug(login) {
            return Err(Error::usage(format!("not a GitHub login in loom.toml: {login:?}")));
        }
        for (tag, who) in [("a", "author"), ("b", "assignee")] {
            parts.push(format!(
                "p{i}{tag}: search(query: \"is:issue {state} {who}:{login} {repos}\", type: ISSUE, first: {ISSUES_PER_SEARCH}) \
                 {{ nodes {{ ...issue }} }}"
            ));
        }
    }
    if ask.all_issues {
        parts.push(format!(
            "o0: search(query: \"is:issue {state} {repos}\", type: ISSUE, first: {ALL_ISSUES}) {{ nodes {{ ...issue }} }}"
        ));
    }
    for (i, r) in ask.linked.iter().enumerate() {
        let Some((owner, name, n)) = split_ref(r) else { continue };
        parts.push(format!(
            "l{i}: repository(owner: \"{owner}\", name: \"{name}\") {{ issue(number: {n}) {{ ...issue }} }}"
        ));
    }
    let suites = suites(!ask.jobs.is_empty());
    for (i, (repo, sha)) in ask.commits.iter().enumerate() {
        let Some((owner, name)) = repo.split_once('/').filter(|(o, n)| is_slug(o) && is_slug(n)) else { continue };
        if !is_sha(sha) {
            continue;
        }
        parts.push(format!(
            "c{i}: repository(owner: \"{owner}\", name: \"{name}\") {{ nameWithOwner object(oid: \"{sha}\") {{ \
             ... on Commit {{ oid {suites} }} }} }}"
        ));
    }
    for (i, b) in ask.branches.iter().enumerate() {
        let Some((owner, name)) = b.repo.split_once('/').filter(|(o, n)| is_slug(o) && is_slug(n)) else { continue };
        if !is_branch(&b.branch) {
            continue;
        }
        let since = b.since.to_string();
        let since = since.split('.').next().unwrap_or(&since);
        parts.push(format!(
            "h{i}: repository(owner: \"{owner}\", name: \"{name}\") {{ ref(qualifiedName: \"refs/heads/{}\") {{ \
             target {{ ... on Commit {{ history(first: {BRANCH_COMMITS}, since: \"{since}Z\") {{ nodes {{ oid {suites} {COMMIT_FIELDS} }} }} }} }} }} }}",
            b.branch
        ));
    }
    for (i, t) in ask.tags.iter().enumerate() {
        let Some((owner, name)) = t.repo.split_once('/').filter(|(o, n)| is_slug(o) && is_slug(n)) else { continue };
        // A tag prefix follows tag-name rules (`app+v` is one), not a branch's.
        if !t.family.is_empty() && !super::release::is_tag_name(&t.family) {
            continue;
        }
        if t.after.as_deref().is_some_and(|c| !is_cursor(c)) {
            continue;
        }
        let filter = if t.family.is_empty() { String::new() } else { format!("query: \"{}\", ", t.family) };
        let after = t.after.as_deref().map(|c| format!("after: \"{c}\", ")).unwrap_or_default();
        parts.push(format!(
            "t{i}: repository(owner: \"{owner}\", name: \"{name}\") {{ refs(refPrefix: \"refs/tags/\", {filter}{after}\
             first: {TAGS_PER_FAMILY}, orderBy: {{field: TAG_COMMIT_DATE, direction: DESC}}) {{ pageInfo {{ hasNextPage \
             endCursor }} nodes {{ name target {{ ... on Commit {{ oid {suites} }} ... on Tag {{ target {{ ... on Commit \
             {{ oid {suites} }} }} }} }} }} }} }}",
        ));
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!("query {{\n  {}\n}}\n{ISSUE_FIELDS}", parts.join("\n  "))))
}

#[derive(Debug, Deserialize)]
pub struct Response {
    pub data: Option<BTreeMap<String, Value>>,
    #[serde(default)]
    pub errors: Vec<super::node::GqlError>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct IssueNode {
    number: i64,
    title: String,
    url: String,
    state: String,
    updated_at: Ts,
    repository: super::node::RepoName,
    author: Option<super::node::Login>,
    #[serde(default)]
    assignees: super::node::Nodes<Named>,
    #[serde(default)]
    labels: super::node::Nodes<Named>,
}

#[derive(Debug, Deserialize)]
struct Named {
    login: Option<String>,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SuiteNode {
    id: String,
    status: String,
    conclusion: Option<String>,
    created_at: Option<Ts>,
    updated_at: Option<Ts>,
    branch: Option<BranchNode>,
    workflow_run: Option<WorkflowRun>,
    #[serde(default)]
    check_runs: Option<CheckRuns>,
}

#[derive(Debug, Deserialize)]
struct CheckRuns {
    nodes: Vec<CheckRunNode>,
}

#[derive(Debug, Deserialize)]
struct CheckRunNode {
    name: String,
    status: String,
    conclusion: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BranchNode {
    name: String,
}

#[derive(Debug, Deserialize)]
struct WorkflowRun {
    url: Option<String>,
    event: Option<String>,
    workflow: Named,
}

/// What a lineage response holds, as rows.
#[derive(Debug, Default, PartialEq)]
pub struct Rows {
    pub issues: Vec<GhIssue>,
    /// Every commit asked for that answered, with its runs (possibly none).
    pub deploys: Vec<((String, String), Vec<Deploy>)>,
    /// The commits of the branches asked for, newest first per branch, with their runs; commits also asked for
    /// in `commits` are only in `deploys`.
    pub heads: Vec<((String, String), Vec<Deploy>)>,
    /// Commits on the branches asked for that no PR brought: pushed straight to the branch.
    pub direct: Vec<DirectCommit>,
    /// The tags of the families asked for, with the runs on each tag's commit.
    pub tags: Vec<TagRow>,
}

#[derive(Debug, Default, PartialEq)]
pub struct TagRow {
    pub repo: String,
    pub name: String,
    pub sha: String,
    pub runs: Vec<Deploy>,
}

#[derive(Debug, Default, PartialEq)]
pub struct DirectCommit {
    pub repo: String,
    pub branch: String,
    pub sha: String,
    pub message: String,
    pub login: Option<String>,
    pub name: Option<String>,
    pub at: Option<Ts>,
}

fn suite_runs(commit: &Value, repo: &str, sha: &str, now: Ts, jobs: &[(String, String)]) -> Vec<Deploy> {
    let suites = commit.pointer("/checkSuites/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for s in suites.into_iter().filter_map(|s| serde_json::from_value::<SuiteNode>(s).ok()) {
        let Some(run) = s.workflow_run else { continue };
        let workflow = run.workflow.name.unwrap_or_default();
        let whole = Deploy {
            id: s.id,
            repo: repo.to_string(),
            sha: sha.to_string(),
            workflow: workflow.clone(),
            event: run.event,
            branch: s.branch.map(|b| b.name),
            status: s.status.to_ascii_lowercase(),
            conclusion: s.conclusion.map(|c| c.to_ascii_lowercase()),
            url: run.url,
            created_at: s.created_at,
            updated_at: s.updated_at,
            synced_at: now,
        };
        // A job a config entry names is its own run: the workflow passing with that job skipped deploys nothing.
        for (_, job) in jobs.iter().filter(|(w, _)| w.eq_ignore_ascii_case(&workflow)) {
            let found = s.check_runs.as_ref().and_then(|c| c.nodes.iter().find(|n| n.name.eq_ignore_ascii_case(job)));
            if let Some(n) = found {
                out.push(Deploy {
                    id: format!("{}/{job}", whole.id),
                    workflow: format!("{workflow}/{job}"),
                    status: n.status.to_ascii_lowercase(),
                    conclusion: n.conclusion.as_ref().map(|c| c.to_ascii_lowercase()),
                    ..whole.clone()
                });
            }
        }
        out.push(whole);
    }
    out
}

pub fn parse(resp: &Response, ask: &Ask, now: Ts) -> Rows {
    let mut rows = Rows::default();
    let Some(data) = &resp.data else { return rows };
    let mut seen = std::collections::BTreeSet::new();
    let mut push_issue = |v: &Value, rows: &mut Rows| {
        let Ok(n) = serde_json::from_value::<IssueNode>(v.clone()) else { return };
        let reference = super::issue_ref(&n.repository.name_with_owner, n.number);
        if !seen.insert(reference.clone()) {
            return;
        }
        rows.issues.push(GhIssue {
            reference,
            url: n.url,
            repo: n.repository.name_with_owner,
            number: n.number,
            title: n.title,
            state: if n.state == "OPEN" { IssueState::Open } else { IssueState::Closed },
            author: n.author.map(|a| a.login),
            assignees: n.assignees.iter().filter_map(|a| a.login.clone()).collect(),
            labels: n.labels.iter().filter_map(|l| l.name.clone()).collect(),
            work_id: None,
            updated_at: n.updated_at,
            synced_at: now,
        });
    };
    for (key, v) in data {
        if key.starts_with('p') || key.starts_with('o') {
            for node in v.get("nodes").and_then(Value::as_array).into_iter().flatten() {
                push_issue(node, &mut rows);
            }
        } else if key.starts_with('l')
            && let Some(issue) = v.get("issue").filter(|i| !i.is_null())
        {
            push_issue(issue, &mut rows);
        }
    }
    for (key, v) in data {
        let Some(i) = key.strip_prefix('c').and_then(|i| i.parse::<usize>().ok()) else { continue };
        let (Some((repo, sha)), Some(object)) = (ask.commits.get(i), v.get("object").filter(|o| !o.is_null())) else {
            continue;
        };
        rows.deploys.push(((repo.clone(), sha.clone()), suite_runs(object, repo, sha, now, &ask.jobs)));
    }
    let mut branches: Vec<(usize, &Value)> =
        data.iter().filter_map(|(k, v)| Some((k.strip_prefix('h')?.parse::<usize>().ok()?, v))).collect();
    branches.sort_by_key(|(i, _)| *i);
    for (i, v) in branches {
        let Some(b) = ask.branches.get(i) else { continue };
        let commits = v.pointer("/ref/target/history/nodes").and_then(Value::as_array).cloned().unwrap_or_default();
        for c in commits {
            let Some(sha) = c.get("oid").and_then(Value::as_str) else { continue };
            let asked = ask.commits.iter().any(|(r, s)| *r == b.repo && s == sha);
            let seen = rows.heads.iter().any(|((r, s), _)| *r == b.repo && s == sha);
            if !asked && !seen {
                rows.heads.push(((b.repo.clone(), sha.to_string()), suite_runs(&c, &b.repo, sha, now, &ask.jobs)));
            }
            let by_pr = c.pointer("/associatedPullRequests/totalCount").and_then(Value::as_u64).unwrap_or(1) > 0;
            if !by_pr && !rows.direct.iter().any(|d| d.repo == b.repo && d.sha == sha) {
                let text = |p: &str| c.pointer(p).and_then(Value::as_str).map(str::to_string);
                rows.direct.push(DirectCommit {
                    repo: b.repo.clone(),
                    branch: b.branch.clone(),
                    sha: sha.to_string(),
                    message: text("/messageHeadline").unwrap_or_default(),
                    login: text("/author/user/login"),
                    name: text("/author/name"),
                    at: text("/committedDate").and_then(|t| t.parse().ok()),
                });
            }
        }
    }
    for (key, v) in data {
        let Some(t) = key.strip_prefix('t').and_then(|i| i.parse::<usize>().ok()).and_then(|i| ask.tags.get(i)) else {
            continue;
        };
        for node in v.pointer("/refs/nodes").and_then(Value::as_array).into_iter().flatten() {
            let (Some(name), Some(target)) = (node.get("name").and_then(Value::as_str), node.get("target")) else {
                continue;
            };
            // An annotated tag points at a tag object, which points at the commit.
            let commit = if target.get("oid").is_some() { target } else { &target["target"] };
            let Some(sha) = commit.get("oid").and_then(Value::as_str) else { continue };
            if !rows.tags.iter().any(|r| r.repo == t.repo && r.name == name) {
                let runs = suite_runs(commit, &t.repo, sha, now, &ask.jobs);
                rows.tags.push(TagRow { repo: t.repo.clone(), name: name.to_string(), sha: sha.to_string(), runs });
            }
        }
    }
    rows
}

/// One tag ask's page in a lineage answer: the names it listed, newest first, and the cursor of the next page.
#[derive(Debug, Default, PartialEq)]
pub struct TagPage {
    /// The ask's index in `Ask::tags`.
    pub ask: usize,
    pub names: Vec<String>,
    pub next: Option<String>,
}

pub fn tag_pages(resp: &Response, ask: &Ask) -> Vec<TagPage> {
    let Some(data) = &resp.data else { return Vec::new() };
    let mut out: Vec<TagPage> = data
        .iter()
        .filter_map(|(key, v)| {
            let i = key.strip_prefix('t')?.parse::<usize>().ok().filter(|i| *i < ask.tags.len())?;
            let refs = v.get("refs")?;
            let names = refs
                .pointer("/nodes")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|n| n.get("name").and_then(Value::as_str).map(str::to_string))
                .collect();
            let more = refs.pointer("/pageInfo/hasNextPage").and_then(Value::as_bool).unwrap_or(false);
            let next = refs.pointer("/pageInfo/endCursor").and_then(Value::as_str).filter(|_| more).map(str::to_string);
            Some(TagPage { ask: i, names, next })
        })
        .collect();
    out.sort_by_key(|p| p.ask);
    out
}

pub fn run(query: &str, deadline: std::time::Duration) -> Result<Response> {
    let body = super::cmd::graphql(query, deadline).map_err(Error::internal)?;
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

fn git(dir: &Path, args: &[&str]) -> Result<std::process::Output> {
    super::cmd::git(dir, args, super::cmd::GIT_DEADLINE).map_err(|e| Error::internal(format!("cannot run git: {e}")))
}

fn has_commit(dir: &Path, sha: &str) -> Result<bool> {
    git(dir, &["cat-file", "-e", &format!("{sha}^{{commit}}")]).map(|o| o.status.success())
}

/// The tags in the clone at `dir` that contain `sha`; fetches tags once when the commit isn't there yet.
/// Never touches branches or the work tree.
pub fn tags_containing(dir: &Path, sha: &str) -> Result<Vec<String>> {
    if !is_sha(sha) {
        return Err(Error::usage(format!("not a commit sha: {sha:?}")));
    }
    if !has_commit(dir, sha)? {
        git(dir, &["fetch", "--quiet", "--no-write-fetch-head", "origin", "+refs/tags/*:refs/tags/*"])?;
        if !has_commit(dir, sha)? {
            return Ok(Vec::new());
        }
    }
    let out = git(dir, &["tag", "--contains", sha, "--sort=-creatordate"])?;
    if !out.status.success() {
        return Err(Error::internal(format!(
            "git tag --contains in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).filter(|t| !t.is_empty()).collect())
}

/// The `merges` that are ancestors of `head` in the clone at `dir`; fetches `head` once when the clone lacks it,
/// and answers none when it still does. Never touches refs or the work tree.
pub fn merges_contained(dir: &Path, head: &str, merges: &[&str]) -> Result<Vec<String>> {
    if !is_sha(head) {
        return Err(Error::usage(format!("not a commit sha: {head:?}")));
    }
    if !has_commit(dir, head)? {
        git(dir, &["fetch", "--quiet", "--no-write-fetch-head", "origin", head])?;
        if !has_commit(dir, head)? {
            return Ok(Vec::new());
        }
    }
    let mut out = Vec::new();
    for m in merges.iter().filter(|m| is_sha(m) && **m != head) {
        if git(dir, &["merge-base", "--is-ancestor", m, head])?.status.success() {
            out.push(m.to_string());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> GhConfig {
        let mut c = GhConfig { owner: "acme".into(), ..Default::default() };
        c.repos.insert("app".into(), "acme-app".into());
        c
    }

    #[test]
    fn one_query_for_people_links_and_commits_and_nothing_unsafe_in_it() {
        let ask = Ask {
            people: vec!["owner-login".into(), "CyOtherLogin".into()],
            since: Some("2026-11-04T10:00:00.500Z".parse().unwrap()),
            linked: vec!["acme/acme-app#12".into(), "bad\"/x#1".into()],
            commits: vec![("acme/acme-app".into(), "abc1234".into()), ("a/b".into(), "zz\"".into())],
            all_issues: true,
            branches: vec![
                BranchAsk {
                    repo: "acme/acme-app".into(),
                    branch: "release".into(),
                    since: "2026-11-04T09:30:00.250Z".parse().unwrap(),
                },
                BranchAsk {
                    repo: "acme/acme-app".into(),
                    branch: "x\") { evil".into(),
                    since: "2026-11-04T09:30:00Z".parse().unwrap(),
                },
            ],
            jobs: vec![],
            tags: vec![
                TagAsk { repo: "acme/acme-app".into(), family: "rel-v".into(), after: None },
                TagAsk { repo: "acme/acme-app".into(), family: "v\" evil".into(), after: None },
                TagAsk { repo: "acme/acme-app".into(), family: "app+v".into(), after: Some("Y3Vyc29yOnYyOpHOAA==".into()) },
                TagAsk { repo: "acme/acme-app".into(), family: "app+v".into(), after: Some("x\" evil".into()) },
            ],
        };
        let q = query(&cfg(), &ask).unwrap().unwrap();
        assert!(q.contains("t0: repository(owner: \"acme\", name: \"acme-app\") { refs(refPrefix: \"refs/tags/\", query: \"rel-v\", first: 5, orderBy: {field: TAG_COMMIT_DATE, direction: DESC})"));
        assert!(!q.contains("t1:"));
        // Review round 2 S5 and round 1 N5: a `+` tag prefix is asked for, and a next page after its cursor.
        assert!(q.contains("t2: repository(owner: \"acme\", name: \"acme-app\") { refs(refPrefix: \"refs/tags/\", query: \"app+v\", after: \"Y3Vyc29yOnYyOpHOAA==\", first: 5,"), "{q}");
        assert!(q.contains("pageInfo { hasNextPage endCursor }"));
        assert!(!q.contains("t3:"), "a cursor is checked like any other value");
        assert!(!q.contains("checkRuns"), "jobs are read only when a config entry names one");
        assert!(q.contains(
            "p0a: search(query: \"is:issue updated:>=2026-11-04T10:00:00Z author:owner-login repo:acme/acme-app\""
        ));
        assert!(q.contains("p1b: search(query: \"is:issue updated:>=2026-11-04T10:00:00Z assignee:CyOtherLogin"));
        assert!(q.contains("l0: repository(owner: \"acme\", name: \"acme-app\") { issue(number: 12)"));
        assert!(!q.contains("l1:") && !q.contains("c1:") && !q.contains("bad"));
        assert!(q.contains("o0: search(query: \"is:issue updated:>=2026-11-04T10:00:00Z repo:acme/acme-app\""));
        assert!(
            q.contains("c0: repository(owner: \"acme\", name: \"acme-app\") { nameWithOwner object(oid: \"abc1234\")")
        );
        assert!(q.contains("h0: repository(owner: \"acme\", name: \"acme-app\") { ref(qualifiedName: \"refs/heads/release\") { target { ... on Commit { history(first: 20, since: \"2026-11-04T09:30:00Z\")"));
        assert!(!q.contains("h1:") && !q.contains("evil"));
        let bad = Ask { people: vec!["x\" { evil }".into()], ..Default::default() };
        assert!(query(&cfg(), &bad).is_err());
        assert_eq!(query(&cfg(), &Ask::default()).unwrap(), None);
    }

    #[test]
    fn a_full_read_asks_for_open_issues_only() {
        let ask = Ask { people: vec!["owner-login".into()], ..Default::default() };
        assert!(query(&cfg(), &ask).unwrap().unwrap().contains("\"is:issue is:open author:owner-login"));
    }

    #[test]
    fn responses_become_issue_and_deploy_rows() {
        let resp: Response = serde_json::from_str(include_str!("../../fixtures/gh/graphql-lineage.json")).unwrap();
        let ask = Ask {
            people: vec!["CyOtherLogin".into()],
            commits: vec![("acme/acme-app".into(), "m3rg3d0000".into())],
            ..Default::default()
        };
        let now: Ts = "2026-11-04T12:00:00Z".parse().unwrap();
        let rows = parse(&resp, &ask, now);
        assert_eq!(rows.issues.len(), 2, "the same issue from two searches is one row");
        let i = rows.issues.iter().find(|i| i.number == 31).unwrap();
        assert_eq!((i.state, i.author.as_deref()), (IssueState::Open, Some("CyOtherLogin")));
        assert_eq!(i.labels, vec!["dnssec".to_string()]);
        let (_, runs) = &rows.deploys[0];
        assert_eq!(runs.len(), 2, "suites without a workflow run are not deploys");
        let qa = runs.iter().find(|d| d.branch.as_deref() == Some("release")).unwrap();
        assert!(qa.passed());
        assert_eq!(qa.workflow, "Build and Deploy");
        let prod = runs.iter().find(|d| d.branch.is_none()).unwrap();
        assert_eq!(prod.status, "in_progress");
    }

    /// CER-170: `CI/qa` is the `qa` job of a CI run; a CI run that passed with `qa` skipped deploys nothing.
    #[test]
    fn a_named_job_is_read_as_its_own_run() {
        let now: Ts = "2026-11-09T10:00:00Z".parse().unwrap();
        let jobs = vec![("CI".to_string(), "qa".to_string())];
        let ask =
            Ask { commits: vec![("o/landing".into(), "abc1234".into())], jobs: jobs.clone(), ..Default::default() };
        assert!(query(&cfg(), &ask).unwrap().unwrap().contains("checkRuns(first: 50)"));
        let suite = |id: &str, qa: &str| {
            serde_json::json!({"id": id, "status": "COMPLETED", "conclusion": "SUCCESS", "branch": {"name": "main"},
                "workflowRun": {"url": format!("https://x/{id}"), "event": "push", "workflow": {"name": "CI"}},
                "checkRuns": {"nodes": [{"name": "check", "status": "COMPLETED", "conclusion": "SUCCESS"},
                                        {"name": "qa", "status": "COMPLETED", "conclusion": qa}]}})
        };
        let resp: Response = serde_json::from_value(serde_json::json!({"data": {"c0": {"object": {"oid": "abc1234",
            "checkSuites": {"nodes": [suite("s1", "SUCCESS"), suite("s2", "SKIPPED")]}}}}}))
        .unwrap();
        let rows = parse(&resp, &ask, now);
        let runs = &rows.deploys[0].1;
        let qa: Vec<&Deploy> = runs.iter().filter(|d| d.workflow == "CI/qa").collect();
        assert_eq!(qa.len(), 2);
        assert!(qa[0].passed() && qa[0].id == "s1/qa");
        assert!(!qa[1].passed(), "skipped is no deploy");
        let mut d = crate::config::DeployConfig::default();
        d.repos.insert("landing".into(), vec!["CI/qa".into()]);
        assert_eq!(d.jobs(), jobs);
        assert!(d.deploys_qa_for(Some("landing"), "CI/qa", Some("main"), Some("main")));
        assert!(!d.deploys_qa_for(Some("landing"), "CI", Some("main"), Some("main")), "the whole run is not it");
    }

    /// CER-506: a lightweight tag points at its commit, an annotated one through a tag object; both answer runs.
    #[test]
    fn tags_of_a_family_are_read_with_their_runs() {
        let now: Ts = "2026-11-25T10:00:00Z".parse().unwrap();
        let ask = Ask { tags: vec![TagAsk { repo: "o/r".into(), family: "rel-v".into(), after: None }], ..Default::default() };
        let suites = serde_json::json!({"nodes": [{"id": "s1", "status": "COMPLETED", "conclusion": "SUCCESS",
            "branch": {"name": "rel-v0.3.46"},
            "workflowRun": {"url": "https://x/1", "event": "push", "workflow": {"name": "Deploy"}}}]});
        let resp: Response = serde_json::from_value(serde_json::json!({"data": {"t0": {"refs": {"nodes": [
            {"name": "rel-v0.3.46", "target": {"oid": "aaa1111", "checkSuites": suites}},
            {"name": "rel-v0.3.45", "target": {"target": {"oid": "bbb2222", "checkSuites": {"nodes": []}}}},
        ]}}}}))
        .unwrap();
        let rows = parse(&resp, &ask, now);
        let names: Vec<(&str, &str)> = rows.tags.iter().map(|t| (t.name.as_str(), t.sha.as_str())).collect();
        assert_eq!(names, vec![("rel-v0.3.46", "aaa1111"), ("rel-v0.3.45", "bbb2222")]);
        assert!(rows.tags[0].runs[0].passed() && rows.tags[0].runs[0].branch.as_deref() == Some("rel-v0.3.46"));
        let pages = tag_pages(&resp, &ask);
        assert_eq!(pages, vec![TagPage { ask: 0, names: vec!["rel-v0.3.46".into(), "rel-v0.3.45".into()], next: None }]);
    }

    #[test]
    fn a_branch_commit_no_pr_brought_is_a_direct_push() {
        let now: Ts = "2026-11-07T10:00:00Z".parse().unwrap();
        let ask = Ask {
            branches: vec![BranchAsk { repo: "o/r".into(), branch: "main".into(), since: now }],
            ..Default::default()
        };
        let commit = |oid: &str, prs: u64| {
            serde_json::json!({"oid": oid, "checkSuites": {"nodes": []}, "messageHeadline": "docs: fix a typo",
                "committedDate": "2026-11-07T09:00:00Z", "author": {"name": "I", "user": {"login": "owner-login"}},
                "associatedPullRequests": {"totalCount": prs}})
        };
        let resp: Response = serde_json::from_value(serde_json::json!({"data": {"h0": {"ref": {"target": {"history": {
            "nodes": [commit("aaa1111", 0), commit("bbb2222", 1)]}}}}}}))
        .unwrap();
        let rows = parse(&resp, &ask, now);
        assert_eq!(rows.direct.len(), 1);
        assert_eq!((rows.direct[0].sha.as_str(), rows.direct[0].login.as_deref()), ("aaa1111", Some("owner-login")));
        assert_eq!(rows.heads.len(), 2, "both still credit QA deploys");
    }
}
