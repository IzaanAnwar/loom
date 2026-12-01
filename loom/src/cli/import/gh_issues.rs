//! `import gh-issues`: GitHub issues of repos not in Linear, read-only, as `service:gh`. Every run adds
//! new open issues, closes items whose issue closed (looked up by number, so no listing limit hides one)
//! and reopens items whose issue reopened. Nothing is written to GitHub.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::json;

use super::{ImportReport, at_as};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::input::WorkCreate;
use crate::domain::model::{Actor, ActorKind, ExtSource, Source, WorkState, WorkType};
use crate::domain::ops::{self, Ctx, emit, work};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx, WorkQuery};

const ACTOR: &str = "service:gh";
const FIELDS: &str = "number,title,body,labels,assignees,createdAt,state,stateReason";
const LIST_LIMIT: usize = 1000;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhIssue {
    pub number: i64,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub labels: Vec<Named>,
    #[serde(default)]
    pub assignees: Vec<Login>,
    pub created_at: Ts,
    pub state: String,
    #[serde(default)]
    pub state_reason: Option<String>,
}

impl GhIssue {
    fn is_open(&self) -> bool {
        self.state.eq_ignore_ascii_case("open")
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Named {
    pub name: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Login {
    pub login: String,
}

/// One repo's open issues, plus the current state of each imported, still-open item's issue that isn't among them.
pub struct Snapshot {
    pub repo: String,
    pub open: Vec<GhIssue>,
    pub others: Vec<GhIssue>,
}

/// Imports run from the owner's terminal before any read; a fixed deadline still stops a hung call.
const IMPORT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

fn gh(args: &[&str]) -> Result<Vec<u8>> {
    let out = crate::gh::cmd::run(args, None, IMPORT_TIMEOUT)
        .map_err(|f| Error::internal(f.text(&format!("gh {}", args.join(" ")))))?;
    if !out.success {
        return Err(Error::internal(format!("gh {}: {}", args.join(" "), out.stderr)));
    }
    Ok(out.stdout)
}

pub fn check_repo(repo: &str) -> Result<()> {
    if repo.split('/').count() != 2 || repo.contains(char::is_whitespace) {
        return Err(Error::usage(format!("--repo takes OWNER/REPO, not {repo:?}")));
    }
    Ok(())
}

pub fn fetch_open(repo: &str) -> Result<Vec<GhIssue>> {
    let limit = LIST_LIMIT.to_string();
    let out = gh(&["issue", "list", "-R", repo, "--state", "open", "--limit", &limit, "--json", FIELDS])?;
    serde_json::from_slice(&out).map_err(|e| Error::internal(format!("gh issue list -R {repo}: {e}")))
}

pub fn fetch_one(repo: &str, number: i64) -> Result<GhIssue> {
    let out = gh(&["issue", "view", &number.to_string(), "-R", repo, "--json", FIELDS])?;
    serde_json::from_slice(&out).map_err(|e| Error::internal(format!("gh issue view {number} -R {repo}: {e}")))
}

/// Issue numbers of `repo`'s imported items that are still open in loom but not in `open`.
pub fn to_look_up(r: &dyn Reader, repo: &str, open: &[GhIssue]) -> Result<Vec<i64>> {
    let listed: BTreeSet<i64> = open.iter().map(|i| i.number).collect();
    let prefix = format!("{repo}#");
    let name = repo.rsplit('/').next().unwrap_or(repo);
    let q = WorkQuery { repo: Some(name.to_string()), ..Default::default() };
    let mut out: Vec<i64> = r
        .works(&q)?
        .into_iter()
        .filter(|w| {
            w.ext_source == Some(ExtSource::Github) && !matches!(w.state, WorkState::Done | WorkState::Cancelled)
        })
        .filter_map(|w| w.ext_ref?.strip_prefix(&prefix)?.parse().ok())
        .filter(|n| !listed.contains(n))
        .collect();
    out.sort();
    Ok(out)
}

/// Whether the item's latest state change was the sync closing it (`issue.closed`, or its not-planned
/// cancel); only those are undone when the issue is open again, never an owner's own cancel or done.
fn closed_by_sync(r: &dyn Reader, work_id: &str) -> Result<bool> {
    let q = EventQuery {
        kinds: vec![ty::WORK_STATE_CHANGED.to_string()],
        work_id: Some(work_id.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let Some(change) = r.events(&q)?.pop() else { return Ok(false) };
    let Some(cause) = change.data.get("cause_seq").and_then(serde_json::Value::as_i64) else { return Ok(false) };
    Ok(r.event(cause)?.is_some_and(|e| {
        e.actor_id == ACTOR
            && e.source == Source::Sync
            && matches!(e.kind.as_str(), ty::ISSUE_CLOSED | ty::WORK_CANCELLED)
    }))
}

/// GitHub's default labels; anything else that isn't a type is an area.
fn map_labels(labels: &[Named]) -> (WorkType, Vec<String>) {
    let mut kind = None;
    let mut areas = Vec::new();
    for l in labels {
        let n = l.name.to_lowercase();
        match n.as_str() {
            "bug" => kind = Some(WorkType::Bug),
            "enhancement" | "feature" => kind = kind.or(Some(WorkType::Feature)),
            "documentation" | "docs" => kind = kind.or(Some(WorkType::Docs)),
            "question" | "duplicate" | "invalid" | "wontfix" | "good first issue" | "help wanted" => {}
            _ => match n.parse::<WorkType>() {
                Ok(t) => kind = Some(t),
                Err(_) => areas.push(n),
            },
        }
    }
    areas.sort();
    areas.dedup();
    (kind.unwrap_or(WorkType::Feature), areas)
}

fn gh_actor(tx: &mut dyn Tx, ctx: &Ctx, login: &str) -> Result<Actor> {
    if let Some(a) = tx.actor_by_gh(login)? {
        return Ok(a);
    }
    let me = &ctx.cfg.me;
    if me.gh_login.as_deref() == Some(login) {
        let a = Actor { linear_id: tx.actor(&me.id)?.and_then(|a| a.linear_id), ..ops::self_actor(ctx.cfg) };
        tx.upsert_actor(&a)?;
        return Ok(a);
    }
    let a = Actor {
        id: login.to_lowercase(),
        kind: ActorKind::Human,
        name: None,
        gh_login: Some(login.to_string()),
        linear_id: None,
        is_self: false,
    };
    tx.upsert_actor(&a)?;
    Ok(a)
}

fn create(tx: &mut dyn Tx, ctx: &Ctx, sync: &Actor, repo: &str, issue: &GhIssue) -> Result<String> {
    let (kind, areas) = map_labels(&issue.labels);
    let accountable_id = match issue.assignees.first() {
        Some(l) => Some(gh_actor(tx, ctx, &l.login)?.id),
        None => None,
    };
    let create = WorkCreate {
        title: issue.title.clone(),
        body_md: issue.body.clone(),
        kind: Some(kind),
        repo: Some(repo.rsplit('/').next().unwrap_or(repo).to_string()),
        areas,
        accountable_id,
        state: Some(WorkState::Todo),
        ext_source: Some(ExtSource::Github),
        ext_ref: Some(format!("{repo}#{}", issue.number)),
        ..Default::default()
    };
    Ok(work::create(tx, &at_as(ctx, sync, issue.created_at, Source::Sync), &create)?.work.id)
}

pub fn apply(tx: &mut dyn Tx, ctx: &Ctx, snaps: &[Snapshot]) -> Result<ImportReport> {
    let mut report = ImportReport::new("gh_issues");
    let sync = ops::actor_for(tx, ACTOR)?;
    tx.upsert_actor(&sync)?;
    let now = at_as(ctx, &sync, ctx.now, Source::Sync);
    for snap in snaps {
        if snap.open.len() >= LIST_LIMIT {
            report
                .warnings
                .push(format!("{}: {LIST_LIMIT} or more open issues; only the newest were listed", snap.repo));
        }
        let mut issues: Vec<&GhIssue> = snap.open.iter().chain(&snap.others).collect();
        issues.sort_by_key(|i| i.number);
        for issue in issues {
            let ext_ref = format!("{}#{}", snap.repo, issue.number);
            let closed_in_loom =
                |w: &crate::domain::model::Work| matches!(w.state, WorkState::Done | WorkState::Cancelled);
            match tx.work_by_ext(ExtSource::Github, &ext_ref)? {
                None if issue.is_open() => report.created.push(create(tx, ctx, &sync, &snap.repo, issue)?),
                None => {}
                Some(w) if issue.is_open() && closed_in_loom(&w) && closed_by_sync(tx, &w.id)? => {
                    emit(tx, &now, now.event(ty::ISSUE_REOPENED).work(Some(&w.id)).subject(ext_ref))?;
                    report.changed.push(w.id);
                }
                Some(w) if issue.is_open() || closed_in_loom(&w) => report.unchanged.push(w.id),
                Some(w) => {
                    if issue.state_reason.as_deref() == Some("COMPLETED") {
                        let ev = now.event(ty::ISSUE_CLOSED).work(Some(&w.id)).subject(ext_ref);
                        emit(tx, &now, ev.data(json!({"reason": "completed"})))?;
                    } else {
                        let why = format!("{ext_ref} closed on GitHub as not planned");
                        // An item whose open PR waits on the owner's merge gate is the owner's to cancel.
                        match work::cancel(tx, &now, &w.id, &why) {
                            Err(e) if e.code == crate::error::ErrorCode::Refused => {
                                report.warnings.push(format!("{} not cancelled: {}", w.id, e.message));
                                report.unchanged.push(w.id);
                                continue;
                            }
                            done => {
                                done?;
                            }
                        }
                    }
                    report.changed.push(w.id);
                }
            }
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_labels() {
        let n = |v: &[&str]| v.iter().map(|s| Named { name: s.to_string() }).collect::<Vec<_>>();
        assert_eq!(map_labels(&n(&["bug", "dns", "help wanted"])), (WorkType::Bug, vec!["dns".to_string()]));
        assert_eq!(map_labels(&n(&["enhancement"])).0, WorkType::Feature);
        assert_eq!(map_labels(&n(&["documentation"])).0, WorkType::Docs);
        assert_eq!(map_labels(&n(&[])).0, WorkType::Feature);
    }

    #[test]
    fn repo_must_be_owner_slash_name() {
        assert!(check_repo("acme/acme-landing").is_ok());
        assert!(check_repo("acme-landing").is_err());
    }
}
