//! `import linear`: the export JSONL (docs/linear-export.md) into work items, actors and comments.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_json::Value;

use super::{ImportReport, at, importer, slug};
use crate::clock::Ts;
use crate::domain::input::WorkCreate;
use crate::domain::model::{Actor, ActorKind, ExtSource, Priority, WorkState, WorkType};
use crate::domain::ops::{Ctx, work};
use crate::error::{Error, Result};
use crate::store::Tx;

#[derive(Debug, Default)]
pub struct Export {
    pub users: Vec<User>,
    pub issues: Vec<Issue>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct User {
    pub id: String,
    pub name: String,
    #[serde(rename = "displayName")]
    pub display_name: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Issue {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    pub status: String,
    #[serde(rename = "statusType", default)]
    pub status_type: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(rename = "assigneeId", default)]
    pub assignee_id: Option<String>,
    #[serde(rename = "parentId", default)]
    pub parent_id: Option<String>,
    #[serde(rename = "createdAt")]
    pub created_at: Ts,
    #[serde(default)]
    pub priority: Option<LinearPriority>,
    #[serde(default)]
    pub relations: Option<Relations>,
    #[serde(skip)]
    pub comments: Vec<IssueComment>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LinearPriority {
    pub value: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Relations {
    #[serde(rename = "blockedBy", default)]
    pub blocked_by: Vec<Value>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct IssueComment {
    pub body: String,
    #[serde(rename = "createdAt")]
    pub created_at: Ts,
    #[serde(rename = "quotedText", default)]
    pub quoted_text: Option<String>,
    #[serde(default)]
    pub author: Option<Author>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Author {
    pub id: String,
    pub name: String,
}

#[derive(Deserialize)]
struct Line {
    user: Option<User>,
    issue: Option<Issue>,
    #[serde(default)]
    comments: Vec<IssueComment>,
}

pub fn parse(text: &str) -> Result<Export> {
    let mut export = Export::default();
    for (i, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let line: Line = serde_json::from_str(raw).map_err(|e| Error::usage(format!("export line {}: {e}", i + 1)))?;
        match (line.user, line.issue) {
            (Some(u), None) => export.users.push(u),
            (None, Some(mut issue)) => {
                issue.comments = line.comments;
                export.issues.push(issue);
            }
            _ => return Err(Error::usage(format!("export line {}: needs exactly one of user or issue", i + 1))),
        }
    }
    Ok(export)
}

/// Linear's state name to the loom state; `None` is a closed issue, not imported.
pub fn map_state(status: &str, status_type: Option<&str>) -> Result<Option<WorkState>> {
    let by_name = match status.to_lowercase().as_str() {
        "backlog" | "triage" => Some(Some(WorkState::Backlog)),
        "todo" => Some(Some(WorkState::Todo)),
        "in progress" | "ready" | "building" | "integrated" => Some(Some(WorkState::InProgress)),
        "in review" | "in qa" | "verified" => Some(Some(WorkState::InReview)),
        "done" | "canceled" | "cancelled" | "duplicate" => Some(None),
        _ => None,
    };
    if let Some(s) = by_name {
        return Ok(s);
    }
    match status_type {
        Some("backlog" | "triage") => Ok(Some(WorkState::Backlog)),
        Some("unstarted") => Ok(Some(WorkState::Todo)),
        Some("started") => Ok(Some(WorkState::InProgress)),
        Some("completed" | "canceled") => Ok(None),
        _ => Err(Error::usage(format!("unknown Linear state {status:?} ({status_type:?})"))),
    }
}

/// Imported labels that carry no meaning in loom (the Linear importer's leftovers).
const LEGACY_LABELS: &[&str] = &["migrated", "question", "tech-debt", "improvement", "enhancement"];

#[derive(Debug, PartialEq)]
pub struct Labels {
    pub repo: Option<String>,
    pub kind: Option<WorkType>,
    pub areas: Vec<String>,
    pub blocked: bool,
    pub extra_repos: Vec<String>,
}

/// A label naming one of `repos` (configured repo names) is a repo: the first is the item's, the rest are noted.
pub fn map_labels(labels: &[String], repos: &[&str]) -> Labels {
    let mut out = Labels { repo: None, kind: None, areas: Vec::new(), blocked: false, extra_repos: Vec::new() };
    let mut legacy_feature = false;
    for label in labels {
        let l = label.to_lowercase();
        if repos.iter().any(|r| r.eq_ignore_ascii_case(&l)) {
            if out.repo.is_none() {
                out.repo = Some(l);
            } else {
                out.extra_repos.push(l);
            }
        } else if let Ok(kind) = l.parse::<WorkType>() {
            out.kind = Some(kind);
        } else if l == "blocked" {
            out.blocked = true;
        } else if LEGACY_LABELS.contains(&l.as_str()) {
            legacy_feature |= l == "improvement" || l == "enhancement";
        } else if !out.areas.contains(&l) {
            out.areas.push(l);
        }
    }
    if out.kind.is_none() && legacy_feature {
        out.kind = Some(WorkType::Feature);
    }
    out.areas.sort();
    out
}

pub fn map_priority(p: Option<&LinearPriority>) -> Priority {
    match p.map(|p| p.value) {
        Some(1) => Priority::Urgent,
        Some(2) => Priority::High,
        Some(3) => Priority::Medium,
        Some(4) => Priority::Low,
        _ => Priority::None,
    }
}

fn relation_id(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Object(o) => ["identifier", "id"].iter().find_map(|k| o.get(*k)?.as_str().map(str::to_string)),
        _ => None,
    }
}

/// Parents and blockers before the items that point at them; a cycle is refused.
fn creation_order(issues: &[&Issue]) -> Result<Vec<usize>> {
    let index: BTreeMap<&str, usize> = issues.iter().enumerate().map(|(i, x)| (x.id.as_str(), i)).collect();
    let needs = |x: &Issue| -> Vec<usize> {
        let mut v: Vec<usize> = x.parent_id.iter().filter_map(|p| index.get(p.as_str()).copied()).collect();
        for b in x.relations.iter().flat_map(|r| &r.blocked_by) {
            if let Some(i) = relation_id(b).and_then(|id| index.get(id.as_str()).copied()) {
                v.push(i);
            }
        }
        v
    };
    let mut order = Vec::new();
    let mut state = vec![0u8; issues.len()];
    fn visit(
        i: usize,
        issues: &[&Issue],
        needs: &dyn Fn(&Issue) -> Vec<usize>,
        state: &mut [u8],
        order: &mut Vec<usize>,
    ) -> Result<()> {
        match state[i] {
            2 => return Ok(()),
            1 => return Err(Error::usage(format!("parent or blocked-by cycle through {}", issues[i].id))),
            _ => {}
        }
        state[i] = 1;
        for j in needs(issues[i]) {
            visit(j, issues, needs, state, order)?;
        }
        state[i] = 2;
        order.push(i);
        Ok(())
    }
    for i in 0..issues.len() {
        visit(i, issues, &needs, &mut state, &mut order)?;
    }
    Ok(order)
}

/// The actor for a Linear user: one already linked to the id, else the `[self]` human by name, else a slug.
fn user_actor(tx: &mut dyn Tx, ctx: &Ctx, linear_id: &str, name: &str, display: Option<&str>) -> Result<Actor> {
    if let Some(a) = tx.actor_by_linear(linear_id)? {
        return Ok(a);
    }
    let me = &ctx.cfg.me;
    let is_self = display == Some(me.id.as_str()) || me.name.as_deref() == Some(name) || slug(name) == me.id;
    let id = if is_self { me.id.clone() } else { slug(display.unwrap_or(name)) };
    let actor = match tx.actor(&id)? {
        Some(a) => Actor { linear_id: Some(linear_id.to_string()), ..a },
        None => Actor {
            id,
            kind: ActorKind::Human,
            name: Some(name.to_string()),
            gh_login: if is_self { me.gh_login.clone() } else { None },
            linear_id: Some(linear_id.to_string()),
            is_self,
        },
    };
    tx.upsert_actor(&actor)?;
    Ok(actor)
}

/// A comment author who is not a workspace user is an integration (Linear's GitHub sync).
fn author_actor(tx: &mut dyn Tx, ctx: &Ctx, users: &BTreeMap<&str, &User>, a: &Author) -> Result<Actor> {
    if let Some(u) = users.get(a.id.as_str()) {
        return user_actor(tx, ctx, &u.id, &u.name, u.display_name.as_deref());
    }
    if let Some(found) = tx.actor_by_linear(&a.id)? {
        return Ok(found);
    }
    let actor = Actor {
        id: format!("service:{}", slug(&a.name)),
        kind: ActorKind::Service,
        name: Some(a.name.clone()),
        gh_login: None,
        linear_id: Some(a.id.clone()),
        is_self: false,
    };
    match tx.actor(&actor.id)? {
        Some(existing) => Ok(existing),
        None => {
            tx.upsert_actor(&actor)?;
            Ok(actor)
        }
    }
}

pub fn apply(tx: &mut dyn Tx, ctx: &Ctx, export: &Export) -> Result<ImportReport> {
    let mut report = ImportReport::new("linear");
    let me = importer(ctx);
    let users: BTreeMap<&str, &User> = export.users.iter().map(|u| (u.id.as_str(), u)).collect();
    for u in &export.users {
        user_actor(tx, ctx, &u.id, &u.name, u.display_name.as_deref())?;
    }

    let mut open = Vec::new();
    for issue in &export.issues {
        match map_state(&issue.status, issue.status_type.as_deref())? {
            Some(state) => open.push((issue, state)),
            None => report.skipped.push(format!("{}: closed ({})", issue.id, issue.status)),
        }
    }
    for (issue, _) in &open {
        if tx.work_by_ext(ExtSource::Linear, &issue.id)?.is_none() && tx.work(&issue.id)?.is_some() {
            return Err(Error::refused(format!(
                "{} already exists in this database and isn't from Linear; import into a fresh LOOM_DB \
                 (docs/linear-export.md)",
                issue.id
            )));
        }
    }
    let refs: Vec<&Issue> = open.iter().map(|(i, _)| *i).collect();
    let importing: BTreeSet<&str> = refs.iter().map(|i| i.id.as_str()).collect();

    for i in creation_order(&refs)? {
        let (issue, state) = open[i];
        if tx.work_by_ext(ExtSource::Linear, &issue.id)?.is_some() {
            report.unchanged.push(issue.id.clone());
            continue;
        }
        let known = |tx: &dyn Tx, id: &str| -> Result<bool> {
            Ok(importing.contains(id) || tx.work_by_ext(ExtSource::Linear, id)?.is_some())
        };
        let parent_id = match &issue.parent_id {
            Some(p) if known(tx, p)? => Some(p.clone()),
            Some(p) => {
                report
                    .warnings
                    .push(format!("{}: parent {p} is closed or not exported; left without a parent", issue.id));
                None
            }
            None => None,
        };
        let mut blocked_by = Vec::new();
        for b in issue.relations.iter().flat_map(|r| &r.blocked_by).filter_map(relation_id) {
            if known(tx, &b)? {
                blocked_by.push(b);
            }
        }
        let labels = map_labels(&issue.labels, &ctx.cfg.gh.repo_names());
        let kind = labels.kind.unwrap_or_else(|| {
            report.warnings.push(format!("{}: no type label; imported as feature", issue.id));
            WorkType::Feature
        });
        if !labels.extra_repos.is_empty() {
            report.warnings.push(format!("{}: more than one repo label; kept {:?}", issue.id, labels.repo));
        }
        let accountable_id = match issue.assignee_id.as_deref() {
            Some(uid) => match users.get(uid) {
                Some(u) => Some(user_actor(tx, ctx, &u.id, &u.name, u.display_name.as_deref())?.id),
                None => match tx.actor_by_linear(uid)? {
                    Some(a) => Some(a.id),
                    None => {
                        report.warnings.push(format!("{}: assignee {uid} has no user line; left unassigned", issue.id));
                        None
                    }
                },
            },
            None => None,
        };
        let create = WorkCreate {
            title: issue.title.clone(),
            body_md: issue.description.clone().unwrap_or_default(),
            kind: Some(kind),
            repo: labels.repo.clone(),
            areas: labels.areas.clone(),
            priority: Some(map_priority(issue.priority.as_ref())),
            parent_id,
            accountable_id,
            state: Some(if state == WorkState::Backlog { WorkState::Backlog } else { WorkState::Todo }),
            blocked_by,
            ext_source: Some(ExtSource::Linear),
            ext_ref: Some(issue.id.clone()),
            ..Default::default()
        };
        let created = work::create(tx, &at(ctx, &me, issue.created_at), &create)?;
        if created.work.id != issue.id {
            return Err(Error::internal(format!(
                "{} was created as {}; the Linear id must be kept",
                issue.id, created.work.id
            )));
        }
        if matches!(state, WorkState::InProgress | WorkState::InReview) {
            work::move_to(tx, &at(ctx, &me, ctx.now), &issue.id, state)?;
        }
        if labels.blocked {
            work::block(tx, &at(ctx, &me, ctx.now), &issue.id, "Blocked label in Linear (see its comments)")?;
        }
        let mut comments: Vec<&IssueComment> = issue.comments.iter().filter(|c| !c.body.trim().is_empty()).collect();
        comments.sort_by_key(|c| c.created_at);
        for c in comments {
            let author = match &c.author {
                Some(a) => author_actor(tx, ctx, &users, a)?,
                None => me.clone(),
            };
            let body = match c.quoted_text.as_deref().filter(|q| !q.trim().is_empty()) {
                Some(q) => format!("> {}\n\n{}", q.trim().replace('\n', "\n> "), c.body),
                None => c.body.clone(),
            };
            work::comment(tx, &at(ctx, &author, c.created_at), &issue.id, &body)?;
            report.comments += 1;
        }
        report.created.push(issue.id.clone());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_map_as_the_plan_says() {
        let s = |name: &str| map_state(name, None).unwrap();
        assert_eq!(s("Backlog"), Some(WorkState::Backlog));
        assert_eq!(s("Todo"), Some(WorkState::Todo));
        for legacy in ["In Progress", "Ready", "Building", "Integrated"] {
            assert_eq!(s(legacy), Some(WorkState::InProgress), "{legacy}");
        }
        for legacy in ["In Review", "In QA", "Verified"] {
            assert_eq!(s(legacy), Some(WorkState::InReview), "{legacy}");
        }
        assert_eq!(s("Done"), None);
        assert_eq!(s("Canceled"), None);
        assert_eq!(map_state("Parked", Some("started")).unwrap(), Some(WorkState::InProgress));
        assert!(map_state("Parked", None).is_err());
    }

    #[test]
    fn labels_split_into_repo_type_areas_and_blocked() {
        let l = |v: &[&str]| map_labels(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &["acme-app"]);
        let got = l(&["ui", "acme-app", "Bug", "domains", "Blocked", "Migrated"]);
        assert_eq!(got.repo.as_deref(), Some("acme-app"));
        assert_eq!(got.kind, Some(WorkType::Bug));
        assert_eq!(got.areas, vec!["domains", "ui"]);
        assert!(got.blocked);
        assert_eq!(l(&["Improvement"]).kind, Some(WorkType::Feature));
        assert_eq!(l(&["auth"]).kind, None);
    }

    #[test]
    fn priorities() {
        assert_eq!(map_priority(Some(&LinearPriority { value: 1 })), Priority::Urgent);
        assert_eq!(map_priority(Some(&LinearPriority { value: 4 })), Priority::Low);
        assert_eq!(map_priority(Some(&LinearPriority { value: 0 })), Priority::None);
        assert_eq!(map_priority(None), Priority::None);
    }

    #[test]
    fn parents_and_blockers_come_first() {
        let text =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/import/linear.jsonl")).unwrap();
        let export = parse(&text).unwrap();
        let refs: Vec<&Issue> = export.issues.iter().collect();
        let order: Vec<&str> = creation_order(&refs).unwrap().into_iter().map(|i| refs[i].id.as_str()).collect();
        let pos = |id: &str| order.iter().position(|x| *x == id).unwrap();
        assert!(pos("ITEM-88") < pos("ITEM-95"));
        assert!(pos("ITEM-94") < pos("ITEM-96"));
    }
}
