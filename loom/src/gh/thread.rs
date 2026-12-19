//! The conversation on GitHub around a work item: the body and comments of each issue linked to it, and the
//! description, comments, reviews, review comments and commits of each PR on it. One `gh api graphql` call per
//! repo, asking only for items whose activity is newer than the last thread sync (every item on a full sync).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use super::is_slug;
use crate::clock::Ts;
use crate::domain::model::{GhThread, ThreadKind};
use crate::error::Result;

pub const SYNCED_KEY: &str = "sync.thread_at";
/// Items per repo in one call; the rest wait for the next sync.
pub const ITEMS_PER_REPO: usize = 30;
const COMMENTS: u32 = 50;
const REVIEWS: u32 = 30;
const REVIEW_COMMENTS: u32 = 30;
const COMMITS: u32 = 50;

/// One item whose thread is read.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub number: i64,
    pub work_id: String,
    /// The issue ref or PR URL the rows hang on.
    pub parent: String,
}

/// One repo's call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepoAsk {
    pub owner: String,
    pub name: String,
    pub issues: Vec<Item>,
    pub prs: Vec<Item>,
}

impl RepoAsk {
    pub fn is_empty(&self) -> bool {
        self.issues.is_empty() && self.prs.is_empty()
    }
}

const AUTHOR: &str = "author { login }";

fn comment_fields() -> String {
    format!("nodes {{ id url body createdAt updatedAt {AUTHOR} }}")
}

/// The query for one repo, or None when its owner or name isn't a GitHub name.
pub fn query(ask: &RepoAsk) -> Option<String> {
    if ask.is_empty() || !is_slug(&ask.owner) || !is_slug(&ask.name) {
        return None;
    }
    let comments = comment_fields();
    let mut parts = Vec::new();
    for i in &ask.issues {
        parts.push(format!(
            "i{n}: issue(number: {n}) {{ id url body createdAt updatedAt {AUTHOR} comments(last: {COMMENTS}) {{ {comments} }} }}",
            n = i.number
        ));
    }
    for p in &ask.prs {
        parts.push(format!(
            "p{n}: pullRequest(number: {n}) {{ id url body createdAt updatedAt {AUTHOR} \
             comments(last: {COMMENTS}) {{ {comments} }} \
             reviews(last: {REVIEWS}) {{ nodes {{ id url body state submittedAt createdAt updatedAt {AUTHOR} \
               comments(first: {REVIEW_COMMENTS}) {{ nodes {{ id url body path line originalLine createdAt updatedAt {AUTHOR} }} }} }} }} \
             commits(last: {COMMITS}) {{ nodes {{ commit {{ oid url messageHeadline committedDate \
               author {{ name user {{ login }} }} }} }} }} }}",
            n = p.number
        ));
    }
    Some(format!(
        "query {{\n  repo: repository(owner: \"{}\", name: \"{}\") {{\n    {}\n  }}\n}}",
        ask.owner,
        ask.name,
        parts.join("\n    ")
    ))
}

#[derive(Debug, Deserialize)]
pub struct Response {
    pub data: Option<Data>,
    #[serde(default)]
    pub errors: Vec<super::node::GqlError>,
}

#[derive(Debug, Deserialize)]
pub struct Data {
    pub repo: Option<BTreeMap<String, Value>>,
}

#[derive(Debug, Deserialize)]
struct Author {
    login: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    id: String,
    url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    state: Option<String>,
    submitted_at: Option<Ts>,
    created_at: Ts,
    updated_at: Option<Ts>,
    author: Option<Author>,
    path: Option<String>,
    line: Option<i64>,
    original_line: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommitNode {
    oid: String,
    url: Option<String>,
    message_headline: String,
    committed_date: Ts,
    author: Option<CommitAuthor>,
}

#[derive(Debug, Deserialize)]
struct CommitAuthor {
    name: Option<String>,
    user: Option<Author>,
}

fn nodes(v: &Value, ptr: &str) -> Vec<Value> {
    v.pointer(ptr).and_then(Value::as_array).cloned().unwrap_or_default()
}

fn row(n: Node, kind: ThreadKind, item: &Item, now: Ts) -> GhThread {
    let at = n.submitted_at.unwrap_or(n.created_at);
    GhThread {
        id: n.id,
        work_id: Some(item.work_id.clone()),
        parent: item.parent.clone(),
        kind,
        author: n.author.map(|a| a.login),
        body_md: n.body.unwrap_or_default(),
        state: n.state.map(|s| s.to_ascii_lowercase()),
        path: n.path,
        line: n.line.or(n.original_line),
        url: n.url,
        created_at: at,
        updated_at: n.updated_at.unwrap_or(at),
        synced_at: now,
    }
}

/// Every row one repo's response holds. An item GitHub didn't return (deleted, no access) adds nothing.
pub fn parse(resp: &Response, ask: &RepoAsk, now: Ts) -> Vec<GhThread> {
    let mut out = Vec::new();
    let Some(repo) = resp.data.as_ref().and_then(|d| d.repo.as_ref()) else { return out };
    let take = |v: Value| serde_json::from_value::<Node>(v).ok();
    for (alias, items, issue) in [("i", &ask.issues, true), ("p", &ask.prs, false)] {
        for item in items {
            let Some(v) = repo.get(&format!("{alias}{}", item.number)).filter(|v| !v.is_null()) else { continue };
            let (body_kind, comment_kind) = if issue {
                (ThreadKind::IssueBody, ThreadKind::IssueComment)
            } else {
                (ThreadKind::PrBody, ThreadKind::PrComment)
            };
            if let Some(n) = take(v.clone()) {
                out.push(row(n, body_kind, item, now));
            }
            for c in nodes(v, "/comments/nodes").into_iter().filter_map(take) {
                out.push(row(c, comment_kind, item, now));
            }
            if issue {
                continue;
            }
            for r in nodes(v, "/reviews/nodes") {
                let inner = nodes(&r, "/comments/nodes");
                if let Some(n) = take(r) {
                    out.push(row(n, ThreadKind::Review, item, now));
                }
                for c in inner.into_iter().filter_map(take) {
                    out.push(row(c, ThreadKind::ReviewComment, item, now));
                }
            }
            for c in nodes(v, "/commits/nodes") {
                let Some(c) = c.get("commit").cloned().and_then(|c| serde_json::from_value::<CommitNode>(c).ok())
                else {
                    continue;
                };
                let author = c.author.and_then(|a| a.user.map(|u| u.login).or(a.name));
                out.push(GhThread {
                    id: format!("commit:{}:{}", item.parent, c.oid),
                    work_id: Some(item.work_id.clone()),
                    parent: item.parent.clone(),
                    kind: ThreadKind::Commit,
                    author,
                    body_md: c.message_headline,
                    state: None,
                    path: None,
                    line: None,
                    url: c.url,
                    created_at: c.committed_date,
                    updated_at: c.committed_date,
                    synced_at: now,
                });
            }
        }
    }
    out
}

pub fn run(query: &str, deadline: std::time::Duration) -> Result<Response> {
    let body = super::host::graphql(query, deadline).map_err(crate::error::Error::internal)?;
    match serde_json::from_slice::<Response>(&body) {
        Ok(r) if r.data.is_some() => Ok(r),
        Ok(r) if !r.errors.is_empty() => Err(crate::error::Error::internal(format!(
            "gh graphql: {}",
            r.errors.iter().map(|e| e.message.as_str()).collect::<Vec<_>>().join("; ")
        ))),
        _ => Err(crate::error::Error::internal(format!(
            "gh api graphql: not a GraphQL answer: {}",
            String::from_utf8_lossy(&body).chars().take(200).collect::<String>()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask() -> RepoAsk {
        RepoAsk {
            owner: "acme".into(),
            name: "acme-app".into(),
            issues: vec![Item { number: 31, work_id: "ITEM-5".into(), parent: "acme/acme-app#31".into() }],
            prs: vec![Item {
                number: 412,
                work_id: "ITEM-1".into(),
                parent: "https://github.com/acme/acme-app/pull/412".into(),
            }],
        }
    }

    #[test]
    fn one_repository_query_with_an_alias_per_item_and_no_unsafe_names() {
        let q = query(&ask()).unwrap();
        assert!(q.contains("repo: repository(owner: \"acme\", name: \"acme-app\")"));
        assert!(q.contains("i31: issue(number: 31)") && q.contains("p412: pullRequest(number: 412)"));
        assert!(q.contains("reviews(last: 30)") && q.contains("path line originalLine"));
        let bad = RepoAsk { name: "x\") { evil".into(), ..ask() };
        assert_eq!(query(&bad), None);
        assert_eq!(query(&RepoAsk { issues: vec![], prs: vec![], ..ask() }), None);
    }

    #[test]
    fn a_response_becomes_rows_of_every_kind() {
        let resp: Response = serde_json::from_str(include_str!("../../fixtures/gh/graphql-thread.json")).unwrap();
        let now: Ts = "2026-11-04T12:00:00Z".parse().unwrap();
        let rows = parse(&resp, &ask(), now);
        let count = |k: ThreadKind| rows.iter().filter(|r| r.kind == k).count();
        assert_eq!(count(ThreadKind::IssueBody), 1);
        assert_eq!(count(ThreadKind::IssueComment), 2);
        assert_eq!(count(ThreadKind::PrBody), 1);
        assert_eq!(count(ThreadKind::PrComment), 1);
        assert_eq!(count(ThreadKind::Review), 2);
        assert_eq!(count(ThreadKind::ReviewComment), 2);
        assert_eq!(count(ThreadKind::Commit), 2);
        let rc = rows.iter().find(|r| r.kind == ThreadKind::ReviewComment).unwrap();
        assert_eq!((rc.path.as_deref(), rc.line), (Some("src/alerts/window.rs"), Some(42)));
        let changes = rows.iter().find(|r| r.state.as_deref() == Some("changes_requested")).unwrap();
        assert_eq!(changes.author.as_deref(), Some("cy-gh"));
        assert!(rows.iter().all(|r| r.work_id.is_some()));
        let pr_rows = rows.iter().filter(|r| r.parent.ends_with("/pull/412")).count();
        assert_eq!(pr_rows, 8);
    }
}
