//! A work item's whole story as one thread, oldest first: loom comments, the synced GitHub conversation on
//! its linked issues and PRs, and the events that moved it (merges, deploys, runs, evidence, decisions,
//! releases). Read from the local store only, so the item page never waits on GitHub.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::actor_for;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::gh::sync;
use crate::store::{EventQuery, PrQuery, Reader};

const EVENT_KINDS: &[&str] = &[
    ty::PR_OPENED,
    sync::PR_READY,
    ty::PR_MERGED,
    ty::PR_CLOSED,
    sync::PR_CHECK_FAILED,
    ty::DEPLOY_FINISHED,
    ty::RUN_STARTED,
    ty::RUN_ENDED,
    ty::RUN_ERROR,
    ty::RUN_LOST,
    ty::EVIDENCE_ADDED,
    ty::DECISION_ASKED,
    ty::DECISION_ANSWERED,
    ty::DECISION_REVIEWED,
    ty::DECISION_STAGED,
    ty::WORK_CREATED,
    ty::WORK_MOVED,
    ty::WORK_BLOCKED,
    ty::WORK_UNBLOCKED,
    ty::WORK_CANCELLED,
    ty::ISSUE_LINKED,
];

/// A synced-back copy of a mirrored comment counts as the comment when it lands this soon after it.
const MIRROR_MATCH_SECS: i64 = 15 * 60;

fn entry(id: String, at: crate::clock::Ts, source: ThreadSource, kind: &str, title: String) -> ThreadEntry {
    ThreadEntry {
        id,
        at,
        source,
        kind: kind.to_string(),
        actor: None,
        actor_kind: EntryActor::Service,
        title,
        body_md: None,
        url: None,
        reference: None,
        path: None,
        line: None,
        state: None,
        comment_id: None,
        edited_at: None,
        mirror: None,
        run_id: None,
        decision_id: None,
    }
}

/// `acme-app#412` for a PR URL or an issue ref; the input otherwise.
pub fn short_ref(r: &str) -> String {
    if let Ok((_, name, n)) = crate::gh::parse_pr_url(r) {
        return format!("{name}#{n}");
    }
    r.rsplit_once('/').map(|(_, tail)| tail.to_string()).unwrap_or_else(|| r.to_string())
}

fn some_text(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

struct Who<'a> {
    r: &'a dyn Reader,
    by_login: BTreeMap<String, Option<Actor>>,
}

impl Who<'_> {
    fn loom(&self, id: &str) -> Result<(Option<String>, EntryActor)> {
        let a = actor_for(self.r, id)?;
        let kind = match a.kind {
            ActorKind::Human => EntryActor::Human,
            ActorKind::Agent => EntryActor::Agent,
            ActorKind::Service => EntryActor::Service,
        };
        Ok((Some(a.id), kind))
    }

    /// A GitHub login as the loom actor that carries it, else as itself.
    fn github(&mut self, login: Option<&str>) -> Result<(Option<String>, EntryActor)> {
        let Some(login) = login else { return Ok((None, EntryActor::Github)) };
        if !self.by_login.contains_key(login) {
            let a = self.r.actor_by_gh(login)?;
            self.by_login.insert(login.to_string(), a);
        }
        Ok(match self.by_login.get(login).cloned().flatten() {
            Some(a) if a.kind == ActorKind::Human => (Some(a.id), EntryActor::Human),
            _ => (Some(login.to_string()), EntryActor::Github),
        })
    }
}

pub fn for_work(r: &dyn Reader, work_id: &str) -> Result<Vec<ThreadEntry>> {
    let mut who = Who { r, by_login: BTreeMap::new() };
    let mut out = Vec::new();

    let comments = r.comments(work_id)?;
    for c in &comments {
        let (actor, actor_kind) = who.loom(&c.actor_id)?;
        let mut e = entry(format!("c:{}", c.id), c.created_at, ThreadSource::Loom, "comment", "commented".into());
        e.actor = actor;
        e.actor_kind = actor_kind;
        e.body_md = Some(c.body_md.clone());
        e.comment_id = Some(c.id.clone());
        e.edited_at = c.edited_at;
        e.url = c.mirror.as_ref().and_then(|m| m.url.clone());
        e.mirror = c.mirror.clone();
        out.push(e);
    }

    let rows = r.thread(work_id)?;
    let mut opened: BTreeSet<String> = BTreeSet::new();
    for t in rows {
        if is_mirror_copy(&t, &comments) {
            continue;
        }
        let parent = short_ref(&t.parent);
        let (source, title) = match t.kind {
            ThreadKind::IssueBody => (ThreadSource::Issue, format!("opened {parent}")),
            ThreadKind::IssueComment => (ThreadSource::Issue, format!("commented on {parent}")),
            ThreadKind::PrBody => (ThreadSource::Pr, format!("opened {parent}")),
            ThreadKind::PrComment => (ThreadSource::Pr, format!("commented on {parent}")),
            ThreadKind::Review => {
                let verb = match t.state.as_deref() {
                    Some("approved") => "approved",
                    Some("changes_requested") => "requested changes on",
                    Some("dismissed") => "had a review dismissed on",
                    _ => {
                        if t.body_md.trim().is_empty() {
                            continue;
                        }
                        "reviewed"
                    }
                };
                (ThreadSource::Pr, format!("{verb} {parent}"))
            }
            ThreadKind::ReviewComment => {
                let at = match (&t.path, t.line) {
                    (Some(p), Some(l)) => format!("{p}:{l}"),
                    (Some(p), None) => p.clone(),
                    _ => parent.clone(),
                };
                (ThreadSource::Pr, format!("commented on {at} in {parent}"))
            }
            ThreadKind::Commit => {
                let sha = t.id.rsplit(':').next().unwrap_or_default();
                (ThreadSource::Pr, format!("pushed {} to {parent}: {}", &sha[..sha.len().min(7)], t.body_md.trim()))
            }
        };
        if matches!(t.kind, ThreadKind::IssueBody | ThreadKind::PrBody) {
            opened.insert(t.parent.clone());
        }
        let (actor, actor_kind) = who.github(t.author.as_deref())?;
        let mut e = entry(format!("gh:{}", t.id), t.created_at, source, t.kind.as_str(), title);
        e.actor = actor;
        e.actor_kind = actor_kind;
        if t.kind != ThreadKind::Commit {
            e.body_md = some_text(&t.body_md);
        }
        e.url = t.url;
        e.reference = Some(t.parent);
        e.path = t.path;
        e.line = t.line;
        e.state = t.state;
        out.push(e);
    }

    let events = r.events(&EventQuery {
        work_id: Some(work_id.to_string()),
        kinds: EVENT_KINDS.iter().map(|k| k.to_string()).collect(),
        ..Default::default()
    })?;
    let mut run_kinds: BTreeMap<String, String> = BTreeMap::new();
    for ev in events {
        if let Some(e) = event_entry(r, &mut who, &mut run_kinds, &opened, &ev)? {
            out.push(e);
        }
    }

    if let Some(work) = r.work(work_id)?
        && let Some(rel) = work.released_in.as_deref().map(|id| r.release(id)).transpose()?.flatten()
    {
        let tags = rel.tags.iter().map(|(k, t)| format!("{k} {t}")).collect::<Vec<_>>().join(", ");
        let mut e = entry(
            format!("rel:{}", rel.id),
            rel.recorded_at,
            ThreadSource::Release,
            "release",
            format!("released in {} ({tags})", rel.id),
        );
        e.state = Some(if rel.verified_at.is_some() { "verified" } else { "recorded" }.into());
        out.push(e);
    }
    for p in
        r.prs(&PrQuery { work_id: Some(work_id.to_string()), states: vec![PrState::Merged], ..Default::default() })?
    {
        let Some(sha) = p.merge_sha.as_deref() else { continue };
        let Some(tags) = r.commit_tags(&p.repo, sha)?.filter(|t| !t.tags.is_empty()) else { continue };
        let mut e = entry(
            format!("tag:{}@{sha}", p.repo),
            tags.checked_at,
            ThreadSource::Release,
            "tag",
            format!("{} is in {}", short_ref(&p.url), tags.tags.join(", ")),
        );
        e.reference = Some(p.url.clone());
        out.push(e);
    }

    // At the same instant, loom's events come before what they caused (an item before its first comment).
    let rank = |e: &ThreadEntry| match e.id.split(':').next() {
        Some("ev") => 0,
        Some("c") => 1,
        Some("gh") => 2,
        _ => 3,
    };
    out.sort_by_key(|e| (e.at, rank(e)));
    Ok(out)
}

/// GitHub's copy of a comment loom posted: the URL the mirror recorded, or the same text soon after it.
fn is_mirror_copy(t: &GhThread, comments: &[Comment]) -> bool {
    if !matches!(t.kind, ThreadKind::IssueComment | ThreadKind::PrComment) {
        return false;
    }
    comments.iter().any(|c| {
        let Some(m) = &c.mirror else { return false };
        if m.url.is_some() && m.url == t.url {
            return true;
        }
        m.target == t.parent
            && t.body_md.trim_start().starts_with(c.body_md.trim())
            && (0..=MIRROR_MATCH_SECS).contains(&t.created_at.secs_since(c.created_at))
    })
}

fn event_entry(
    r: &dyn Reader,
    who: &mut Who,
    run_kinds: &mut BTreeMap<String, String>,
    opened: &BTreeSet<String>,
    ev: &Event,
) -> Result<Option<ThreadEntry>> {
    let subject = ev.subject.clone().unwrap_or_default();
    let d = &ev.data;
    let run_kind = |run_kinds: &mut BTreeMap<String, String>| -> Result<String> {
        let Some(id) = ev.run_id.as_deref() else {
            return Ok(str_of(d, "kind").unwrap_or("agent").to_string());
        };
        if let Some(k) = run_kinds.get(id) {
            return Ok(k.clone());
        }
        let k = r.run(id)?.map(|r| r.kind.as_str().to_string()).unwrap_or_else(|| "agent".into());
        run_kinds.insert(id.to_string(), k.clone());
        Ok(k)
    };
    let pr = short_ref(&subject);
    let (source, kind, title, body, state) = match ev.kind.as_str() {
        ty::PR_OPENED if opened.contains(&subject) => return Ok(None),
        ty::PR_OPENED => (ThreadSource::Pr, "pr_opened", format!("opened {pr}"), None, None),
        sync::PR_READY => (ThreadSource::Pr, "pr_ready", format!("marked {pr} ready for review"), None, None),
        ty::PR_MERGED => (ThreadSource::Pr, "pr_merged", format!("merged {pr}"), None, Some("ok".to_string())),
        ty::PR_CLOSED => (ThreadSource::Pr, "pr_closed", format!("closed {pr} without merging"), None, None),
        sync::PR_CHECK_FAILED => (
            ThreadSource::Ci,
            "check_failed",
            format!("{} failed on {pr}", str_of(d, "name").unwrap_or("a check")),
            None,
            Some("fail".to_string()),
        ),
        ty::DEPLOY_FINISHED => {
            let ok = ev.outcome.as_deref() == Some("ok");
            let on = str_of(d, "branch").map(|b| format!("on {b}")).unwrap_or_else(|| "on a tag".into());
            let wf = str_of(d, "workflow").unwrap_or("workflow");
            let verb = if ok { "passed" } else { "failed" };
            (ThreadSource::Ci, "deploy", format!("{wf} {verb} {on}"), None, ev.outcome.clone())
        }
        ty::RUN_STARTED => {
            let k = run_kind(run_kinds)?;
            if k == "session" {
                return Ok(None);
            }
            (ThreadSource::Agent, "run_started", format!("{k} started"), None, None)
        }
        ty::RUN_ENDED => {
            let k = run_kind(run_kinds)?;
            let outcome = ev.outcome.clone().unwrap_or_else(|| "ended".into());
            let summary = str_of(d, "summary").and_then(some_text);
            (ThreadSource::Agent, "run_ended", format!("{k} {outcome}"), summary, Some(outcome))
        }
        ty::RUN_ERROR => {
            let k = run_kind(run_kinds)?;
            let why = match str_of(d, "kind") {
                Some("usage_limit") => "hit the usage limit",
                Some("api_error") => "stopped on an API error",
                _ => "stopped",
            };
            let msg = str_of(d, "message").and_then(some_text);
            (ThreadSource::Agent, "run_error", format!("{k} {why}"), msg, Some("stalled".to_string()))
        }
        ty::RUN_LOST => {
            let k = run_kind(run_kinds)?;
            (ThreadSource::Agent, "run_lost", format!("{k} lost: no activity"), None, Some("lost".to_string()))
        }
        ty::EVIDENCE_ADDED => {
            let ok = d.get("ok").and_then(Value::as_bool).unwrap_or(true);
            let k = str_of(d, "kind").unwrap_or("evidence").replace('_', " ");
            let proof = d.get("proof_n").and_then(Value::as_u64).map(|n| format!(" for proof {n}")).unwrap_or_default();
            let ev_row = r.evidence_item(&subject)?;
            let body = ev_row.as_ref().and_then(|e| some_text(&e.body_md));
            let verb = if ok { "passed" } else { "failed" };
            let mut e = (ThreadSource::Agent, "evidence", format!("{k} {verb}{proof}"), body, Some(verb.to_string()));
            if who.loom(&ev.actor_id)?.1 == EntryActor::Human {
                e.0 = ThreadSource::Loom;
            }
            if let Some(url) = ev_row.and_then(|e| e.reference) {
                return Ok(Some(finish(who, ev, e, Some(url), None)?));
            }
            e
        }
        ty::DECISION_ASKED => {
            let dec = ev.decision_id.as_deref().map(|id| r.decision(id)).transpose()?.flatten();
            let what = dec.as_ref().map(|x| x.what.clone()).unwrap_or_default();
            let ask = dec.map(|x| x.ask);
            (ThreadSource::Agent, "decision_asked", format!("asked {}: {what}", id_or(ev)), ask, None)
        }
        ty::DECISION_ANSWERED => {
            let answer = str_of(d, "answer").unwrap_or_default();
            (ThreadSource::Loom, "decision_answered", format!("answered {}: {answer}", id_or(ev)), None, None)
        }
        ty::DECISION_REVIEWED => {
            if str_of(d, "via") != Some("manual") {
                return Ok(None);
            }
            let at = str_of(d, "head").map(|h| &h[..h.len().min(7)]).unwrap_or("its head");
            let note = str_of(d, "note").and_then(some_text);
            (ThreadSource::Agent, "gate_reviewed", format!("marked {} reviewed at {at}", id_or(ev)), note, None)
        }
        ty::DECISION_STAGED => {
            let why = str_of(d, "why").unwrap_or_default();
            let to = str_of(d, "to").map(str::to_string);
            (ThreadSource::Loom, "gate_staged", format!("{}: {why}", id_or(ev)), None, to)
        }
        ty::WORK_CREATED => (ThreadSource::Loom, "created", "created the item".into(), None, None),
        ty::WORK_MOVED => {
            let to = str_of(d, "to").unwrap_or_default().replace('_', " ");
            let from = str_of(d, "from").unwrap_or_default().replace('_', " ");
            (ThreadSource::Loom, "moved", format!("moved it from {from} to {to}"), None, None)
        }
        ty::WORK_BLOCKED => {
            (ThreadSource::Loom, "blocked", format!("blocked it: {}", str_of(d, "reason").unwrap_or("")), None, None)
        }
        ty::WORK_UNBLOCKED => (ThreadSource::Loom, "unblocked", "unblocked it".into(), None, None),
        ty::WORK_CANCELLED => (
            ThreadSource::Loom,
            "cancelled",
            format!("cancelled it: {}", str_of(d, "reason").unwrap_or("")),
            None,
            None,
        ),
        ty::ISSUE_LINKED => (ThreadSource::Issue, "issue_linked", format!("linked {pr}"), None, None),
        _ => return Ok(None),
    };
    let url = match ev.kind.as_str() {
        ty::PR_OPENED
        | sync::PR_READY
        | ty::PR_MERGED
        | ty::PR_CLOSED
        | sync::PR_CHECK_FAILED
        | ty::DEPLOY_FINISHED => subject.starts_with("https://").then(|| subject.clone()),
        ty::ISSUE_LINKED => crate::gh::writeback::issue_url(&subject),
        _ => None,
    };
    let reference = match ev.kind.as_str() {
        ty::DEPLOY_FINISHED => str_of(d, "pr").map(str::to_string),
        ty::PR_OPENED | sync::PR_READY | ty::PR_MERGED | ty::PR_CLOSED | sync::PR_CHECK_FAILED | ty::ISSUE_LINKED => {
            Some(subject.clone())
        }
        _ => None,
    };
    let mut e = finish(who, ev, (source, kind, title, body, state), url, reference)?;
    if let Some(t) = github_time(r, ev, &subject)? {
        e.at = t;
    }
    Ok(Some(e))
}

/// When GitHub says it happened, for what the sync saw minutes (or a downtime) later.
fn github_time(r: &dyn Reader, ev: &Event, subject: &str) -> Result<Option<crate::clock::Ts>> {
    Ok(match ev.kind.as_str() {
        ty::PR_MERGED => r.pr(subject)?.and_then(|p| p.merged_at),
        ty::PR_OPENED => r.pr(subject)?.and_then(|p| p.opened_at),
        ty::DEPLOY_FINISHED => {
            let (Some(repo), Some(sha)) = (str_of(&ev.data, "repo"), str_of(&ev.data, "sha")) else { return Ok(None) };
            r.deploys(repo, sha)?.into_iter().find(|d| d.url.as_deref() == Some(subject)).and_then(|d| d.updated_at)
        }
        _ => None,
    })
}

fn id_or(ev: &Event) -> String {
    ev.decision_id.clone().unwrap_or_else(|| "a decision".into())
}

type Parts = (ThreadSource, &'static str, String, Option<String>, Option<String>);

fn finish(
    who: &mut Who,
    ev: &Event,
    (source, kind, title, body, state): Parts,
    url: Option<String>,
    reference: Option<String>,
) -> Result<ThreadEntry> {
    let (actor, actor_kind) = who.loom(&ev.actor_id)?;
    let mut e = entry(format!("ev:{}", ev.seq), ev.ts, source, kind, title);
    e.actor = actor;
    e.actor_kind = actor_kind;
    e.body_md = body;
    e.url = url;
    e.reference = reference;
    e.state = state;
    e.run_id = ev.run_id.clone();
    e.decision_id = ev.decision_id.clone();
    Ok(e)
}
