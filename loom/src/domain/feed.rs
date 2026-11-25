//! The activity feed's projection (schema v11 `feed`): which events make a line, and which later facts fold into a
//! line already shown: GitHub's commits into the session's push, a merge commit's QA deploy and E2E run into the
//! merge, every item of a multi-item PR into one line. Tool calls, locks, claims and other bookkeeping make none.
//! It reads only feed rows and snapshots, so `rebuild` lands on the same lines.

use std::time::Duration;

use serde_json::{Value, json};

use super::event::ty;
use super::model::*;
use super::ops::people;
use crate::clock::Ts;
use crate::config::Config;
use crate::error::Result;
use crate::store::{FeedQuery, Tx};

/// A commit joins the session push made at most this long after it.
const PUSH_WINDOW: Duration = Duration::from_secs(6 * 3600);
/// Clock skew between the laptop and GitHub's commit dates.
const SKEW: Duration = Duration::from_secs(5);
/// Commits by one person on one branch within this of each other share a line when no session pushed them.
const GROUP_GAP: Duration = Duration::from_secs(30 * 60);
/// Commits a line keeps (it still counts every one).
const COMMITS_KEPT: usize = 20;
const TEXT_MAX: usize = 160;

pub const KINDS: &[&str] = &["push", "pr", "ci", "deploy", "release", "stage", "evidence", "decision", "room"];

pub fn project(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    match ev.kind.as_str() {
        ty::GIT_PUSH => push(tx, cfg, ev),
        ty::COMMIT_SEEN => commit(tx, cfg, ev),
        ty::PR_OPENED => pr_line(tx, cfg, ev, "opened"),
        "pr.ready" => pr_line(tx, cfg, ev, "ready"),
        ty::PR_MERGED => pr_line(tx, cfg, ev, "merged"),
        ty::PR_CLOSED => pr_line(tx, cfg, ev, "closed"),
        "pr.reviewed" => review(tx, cfg, ev),
        ty::PR_CI => ci(tx, cfg, ev),
        ty::DEPLOY_FINISHED => deploy(tx, cfg, ev),
        ty::RELEASE_RECORDED | ty::RELEASE_VERIFIED | ty::INSTALL_RECORDED => release(tx, cfg, ev),
        ty::WORK_STAGE_CHANGED => stage(tx, cfg, ev),
        ty::EVIDENCE_ADDED => evidence(tx, cfg, ev),
        ty::DECISION_ASKED | ty::DECISION_ANSWERED | ty::DECISION_DROPPED => decision(tx, cfg, ev),
        ty::MSG_SENT | ty::PIN_ADDED | ty::ARTEFACT_ADDED => room(tx, cfg, ev),
        _ => Ok(()),
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn ts_of(v: &Value, key: &str) -> Option<Ts> {
    str_of(v, key).and_then(|s| s.parse().ok())
}

fn clip(s: &str) -> String {
    let one: String = s.lines().next().unwrap_or("").chars().take(TEXT_MAX).collect();
    if one.len() < s.trim_end().len() { format!("{}…", one.trim_end()) } else { one }
}

/// Who an event is by: a person for a human or for the owner's sessions and their agents; none for sync.
fn person_of(cfg: &Config, ev: &Event) -> Option<String> {
    let id = ev.actor_id.as_str();
    if id.starts_with("service:") {
        return None;
    }
    if id.starts_with("agent:") || ev.session_id.is_some() {
        return Some(cfg.me.id.clone());
    }
    Some(people::person_of(cfg, id).unwrap_or_else(|| id.to_string()))
}

fn new_row(cfg: &Config, ev: &Event, id: String, kind: &str, verb: &str) -> FeedRow {
    FeedRow {
        id,
        at: ev.ts,
        seq: ev.seq,
        upd_seq: ev.seq,
        kind: kind.to_string(),
        verb: verb.to_string(),
        repo: None,
        branch: None,
        pr_url: None,
        person: person_of(cfg, ev),
        actor_id: ev.actor_id.clone(),
        session_id: ev.session_id.clone(),
        run_id: ev.run_id.clone(),
        outcome: ev.outcome.clone(),
        data: json!({}),
        works: ev.work_id.iter().cloned().collect(),
    }
}

fn add_works(r: &mut FeedRow, works: impl IntoIterator<Item = String>) {
    for w in works {
        if !r.works.contains(&w) {
            r.works.push(w);
        }
    }
}

fn repo_of_url(url: &str) -> Option<String> {
    crate::gh::parse_pr_url(url).ok().map(|(o, n, _)| format!("{o}/{n}"))
}

fn pr_works(p: &Pr) -> Vec<String> {
    p.work_id.iter().chain(&p.also_work).cloned().collect()
}

/// A prod tag as the deploy workflows run on them: `v0.1.32`, `rel-v0.3.34`, `rel.v0.8.34`, `docs-v0.1.4`.
pub fn is_version_tag(name: &str) -> bool {
    let name = name.trim_start_matches("refs/tags/");
    name.split(['-', '.', '/'])
        .any(|p| p.strip_prefix('v').is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit())))
        && name.contains('.')
}

/// The session that pushed a branch most recently, from its push lines: who a PR on it is by.
fn pusher(tx: &dyn Tx, repo: Option<&str>, branch: &str) -> Result<Option<(String, Option<String>)>> {
    let q = FeedQuery {
        kinds: vec!["push".into()],
        branch: Some(branch.to_string()),
        limit: Some(20),
        ..Default::default()
    };
    Ok(tx
        .feed(&q)?
        .into_iter()
        .filter(|r| r.repo.is_none() || repo.is_none() || r.repo.as_deref() == repo)
        .find_map(|r| r.session_id.map(|s| (s, r.run_id))))
}

fn push(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let Some(subject) = ev.subject.as_deref() else { return Ok(()) };
    let tag = subject.starts_with("refs/tags/") || is_version_tag(subject);
    let branch = subject.trim_start_matches("refs/heads/").trim_start_matches("refs/tags/");
    let mut r = new_row(cfg, ev, format!("push:{}", ev.seq), "push", if tag { "tagged" } else { "pushed" });
    r.repo = str_of(&ev.data, "repo").map(str::to_string);
    r.branch = Some(branch.to_string());
    r.data = json!({"count": 0, "commits": [], "tag": tag});
    tx.put_feed(&r)
}

fn commit(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let d = &ev.data;
    let (Some(sha), Some(branch)) = (str_of(d, "sha"), str_of(d, "branch")) else { return Ok(()) };
    let repo = str_of(d, "repo").map(str::to_string);
    let at = ts_of(d, "at").unwrap_or(ev.ts);
    let pr = match str_of(d, "pr") {
        Some(url) => tx.pr(url)?,
        None => None,
    };
    let person = str_of(d, "login")
        .and_then(|l| people::by_login(cfg, l))
        .map(|p| p.id.clone())
        .or_else(|| pr.as_ref().and_then(|p| people::pr_author(cfg, p)))
        .or_else(|| str_of(d, "login").map(str::to_lowercase));
    let q = FeedQuery {
        kinds: vec!["push".into()],
        branch: Some(branch.to_string()),
        since: Some(at.minus(SKEW)),
        limit: Some(50),
        ..Default::default()
    };
    let near = tx.feed(&q)?;
    let same_repo = |r: &FeedRow| r.repo.is_none() || repo.is_none() || r.repo == repo;
    let pushed = near
        .iter()
        .filter(|r| r.session_id.is_some() && same_repo(r) && r.at <= at.plus(PUSH_WINDOW) && r.at <= ev.ts)
        .min_by_key(|r| (r.at, r.id.clone()))
        .cloned();
    let grouped = || {
        let q = FeedQuery {
            kinds: vec!["push".into()],
            branch: Some(branch.to_string()),
            limit: Some(10),
            ..Default::default()
        };
        tx.feed(&q).map(|rows| {
            rows.into_iter().find(|r| {
                r.session_id.is_none()
                    && r.repo == repo
                    && r.person == person
                    && ts_of(&r.data, "last_at").is_some_and(|t| t >= at.minus(GROUP_GAP) && t <= at.plus(GROUP_GAP))
            })
        })
    };
    let (mut r, synced) = match pushed {
        Some(r) => (r, false),
        None => match grouped()? {
            Some(r) => (r, true),
            None => {
                let mut r =
                    new_row(cfg, ev, format!("commits:{}:{sha}", repo.as_deref().unwrap_or("-")), "push", "pushed");
                r.at = at;
                r.person = person.clone();
                r.branch = Some(branch.to_string());
                r.data = json!({"count": 0, "commits": [], "tag": false});
                (r, true)
            }
        },
    };
    let mut commits: Vec<Value> = r.data.get("commits").and_then(Value::as_array).cloned().unwrap_or_default();
    if commits.iter().any(|c| str_of(c, "sha") == Some(sha)) {
        return Ok(());
    }
    commits.push(json!({"sha": sha, "message": clip(str_of(d, "message").unwrap_or(""))}));
    if commits.len() > COMMITS_KEPT {
        commits.drain(..commits.len() - COMMITS_KEPT);
    }
    let count = r.data.get("count").and_then(Value::as_u64).unwrap_or(0) + 1;
    let last = ts_of(&r.data, "last_at").map_or(at, |t| t.max(at));
    r.data["commits"] = Value::Array(commits);
    r.data["count"] = count.into();
    r.data["last_at"] = last.to_string().into();
    if synced {
        r.at = r.at.max(at);
    }
    r.repo = r.repo.or(repo);
    r.upd_seq = ev.seq;
    if let Some(p) = &pr {
        r.pr_url = Some(p.url.clone());
        add_works(&mut r, pr_works(p));
    }
    add_works(&mut r, ev.work_id.clone());
    tx.put_feed(&r)
}

fn pr_line(tx: &mut dyn Tx, cfg: &Config, ev: &Event, verb: &str) -> Result<()> {
    let Some(url) = ev.subject.as_deref() else { return Ok(()) };
    let id = format!("pr:{url}:{verb}");
    let p = tx.pr(url)?;
    let mut r = match tx.feed_row(&id)? {
        Some(r) if r.seq < ev.seq && r.kind == "pr" && r.data.get("placeholder").is_none() => r,
        _ => {
            let mut r = new_row(cfg, ev, id, "pr", verb);
            r.at = ts_of(&ev.data, "at")
                .or_else(|| p.as_ref().and_then(|p| p.opened_at.filter(|_| verb == "opened")))
                .unwrap_or(ev.ts);
            r.repo = repo_of_url(url);
            r.pr_url = Some(url.to_string());
            if let Some(p) = &p {
                r.branch = p.branch.clone();
                r.person = people::pr_author(cfg, p);
                r.data = json!({"number": p.number, "base": p.base, "draft": ev.data.get("draft")});
                if verb == "merged" {
                    r.data["merge_sha"] = p.merge_sha.clone().into();
                    r.at = ts_of(&ev.data, "at").or(p.merged_at).unwrap_or(ev.ts);
                }
                if let Some(b) = &p.branch
                    && let Some((s, run)) = pusher(tx, r.repo.as_deref(), b)?
                {
                    r.session_id = Some(s);
                    r.run_id = run;
                }
            }
            let runs = tx.feed_row(&r.id)?.and_then(|old| old.data.get("runs").cloned());
            if let Some(runs) = runs {
                r.data["runs"] = runs;
            }
            r
        }
    };
    r.upd_seq = ev.seq;
    add_works(&mut r, ev.work_id.clone());
    tx.put_feed(&r)
}

fn review(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let state = str_of(&ev.data, "state").unwrap_or("");
    let verb = match state {
        "approved" => "approved",
        "changes_requested" => "requested changes on",
        _ => return Ok(()),
    };
    let Some(url) = ev.subject.as_deref() else { return Ok(()) };
    let mut r = new_row(cfg, ev, format!("review:{}", ev.seq), "pr", verb);
    r.at = ts_of(&ev.data, "at").unwrap_or(ev.ts);
    r.repo = repo_of_url(url);
    r.pr_url = Some(url.to_string());
    if let Some(p) = tx.pr(url)? {
        r.branch = p.branch.clone();
        r.data = json!({"number": p.number});
        add_works(&mut r, pr_works(&p));
    }
    tx.put_feed(&r)
}

fn ci(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let Some(url) = ev.subject.as_deref() else { return Ok(()) };
    let d = &ev.data;
    let head = str_of(d, "head_sha").unwrap_or("-");
    let state = str_of(d, "state").unwrap_or("-");
    let mut r = new_row(
        cfg,
        ev,
        format!("ci:{url}:{head}:{state}"),
        "ci",
        if state == "success" { "passed" } else { "failed" },
    );
    r.at = ts_of(d, "at").unwrap_or(ev.ts);
    r.repo = repo_of_url(url);
    r.pr_url = Some(url.to_string());
    r.branch = str_of(d, "branch").map(str::to_string);
    r.data = json!({"number": d.get("number"), "head_sha": head, "passed": d.get("passed"), "total": d.get("total"),
                    "failed": d.get("failed"), "e2e": d.get("e2e")});
    if let Some(p) = tx.pr(url)? {
        r.person = people::pr_author(cfg, &p);
        add_works(&mut r, pr_works(&p));
    }
    tx.put_feed(&r)
}

/// A finished run on a merge commit: a prod tag's deploy is its own line; a QA deploy, an E2E run or another check
/// on the merge commit folds into the merge's line.
fn deploy(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let d = &ev.data;
    let (Some(repo), Some(workflow)) = (str_of(d, "repo"), str_of(d, "workflow")) else { return Ok(()) };
    let name = repo.rsplit('/').next().unwrap_or(repo);
    let key = cfg.gh.resolve(name).map(|(k, _)| k);
    let ran_on = str_of(d, "branch");
    let pr = match str_of(d, "pr") {
        Some(url) => tx.pr(url)?,
        None => None,
    };
    let ok = ev.outcome.as_deref() == Some("ok");
    let qa =
        pr.as_ref().is_some_and(|p| cfg.deploy.deploys_qa_for(key.as_deref(), workflow, ran_on, p.base.as_deref()));
    let e2e = {
        let w = workflow.to_ascii_lowercase();
        cfg.kpi.e2e_checks.iter().any(|c| w.contains(&c.to_ascii_lowercase()))
    };
    let tag = ran_on.filter(|b| is_version_tag(b) && pr.as_ref().is_none_or(|p| p.base.as_deref() != Some(*b)));
    if let Some(tag) = tag.filter(|_| !qa && !e2e && cfg.deploy.is_qa_deploy(key.as_deref(), workflow)) {
        let mut r = new_row(cfg, ev, format!("deploy:{repo}:{tag}:{workflow}"), "deploy", "deployed");
        r.repo = Some(repo.to_string());
        r.branch = Some(tag.to_string());
        r.pr_url = pr.as_ref().map(|p| p.url.clone());
        r.data = json!({"tag": tag, "workflow": workflow, "env": "prod", "url": ev.subject, "sha": d.get("sha")});
        if let Some(p) = &pr {
            add_works(&mut r, pr_works(p));
        }
        return tx.put_feed(&r);
    }
    let Some(p) = pr else { return Ok(()) };
    let id = format!("pr:{}:merged", p.url);
    let mut r = match tx.feed_row(&id)? {
        Some(r) => r,
        None => {
            let mut r = new_row(cfg, ev, id, "pr", "merged");
            r.at = p.merged_at.unwrap_or(ev.ts);
            r.repo = Some(p.repo.clone());
            r.branch = p.branch.clone();
            r.pr_url = Some(p.url.clone());
            r.person = people::pr_author(cfg, &p);
            r.data = json!({"number": p.number, "base": p.base, "merge_sha": p.merge_sha, "placeholder": true});
            add_works(&mut r, pr_works(&p));
            r
        }
    };
    let kind = if qa {
        "qa"
    } else if e2e {
        "e2e"
    } else {
        "ci"
    };
    let entry =
        json!({"workflow": workflow, "kind": kind, "ok": ok, "url": ev.subject, "conclusion": d.get("conclusion")});
    let mut runs: Vec<Value> = r.data.get("runs").and_then(Value::as_array).cloned().unwrap_or_default();
    runs.retain(|x| str_of(x, "workflow") != Some(workflow));
    runs.push(entry);
    r.data["runs"] = Value::Array(runs);
    r.upd_seq = ev.seq;
    tx.put_feed(&r)
}

fn release(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let Some(subject) = ev.subject.clone() else { return Ok(()) };
    let ids = |v: &Value| -> Vec<String> {
        v.get("work_ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    let r = match ev.kind.as_str() {
        ty::RELEASE_RECORDED => {
            let mut r = new_row(cfg, ev, format!("release:{subject}"), "release", "recorded");
            r.data = json!({"release": subject, "tags": ev.data.get("tags"), "detected": ev.source == Source::Sync});
            add_works(&mut r, ids(&ev.data));
            r
        }
        ty::RELEASE_VERIFIED => {
            let mut r = new_row(cfg, ev, format!("release:{subject}:verified"), "release", "verified");
            r.data = json!({"release": subject});
            if let Some(rec) = tx.feed_row(&format!("release:{subject}"))? {
                add_works(&mut r, rec.works);
            }
            r
        }
        _ => {
            let id = format!("install:{subject}");
            let mut r = match tx.feed_row(&id)? {
                Some(r) => r,
                None => {
                    let mut r = new_row(cfg, ev, id, "release", "installed");
                    r.repo = str_of(&ev.data, "repo").map(str::to_string);
                    r.data = json!({"sha": ev.data.get("sha"), "prs": ev.data.get("prs")});
                    r
                }
            };
            r.upd_seq = ev.seq;
            add_works(&mut r, ev.work_id.clone());
            r
        }
    };
    tx.put_feed(&r)
}

/// One line per move an item made. The steps one write takes it through at once (a sync's open then merge, all at
/// the same instant) are one line from where it was to where it ended, and none when it ended where it was.
fn stage(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let (Some(work), Some(to)) = (ev.work_id.clone(), str_of(&ev.data, "to")) else { return Ok(()) };
    let q = FeedQuery { kinds: vec!["stage".into()], work_id: Some(work), limit: Some(1), ..Default::default() };
    let same_fact = tx.feed(&q)?.into_iter().next().filter(|r| r.at == ev.ts);
    let (mut r, from) = match same_fact {
        Some(r) => {
            let from = r.data.get("from").cloned().unwrap_or(Value::Null);
            (r, from)
        }
        None => (
            new_row(cfg, ev, format!("stage:{}", ev.seq), "stage", to),
            ev.data.get("from").cloned().unwrap_or(Value::Null),
        ),
    };
    if from.as_str() == Some(to) {
        return tx.delete_feed(&r.id);
    }
    r.verb = to.to_string();
    r.upd_seq = ev.seq;
    r.data = json!({"from": from, "to": to});
    tx.put_feed(&r)
}

fn evidence(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let kind = str_of(&ev.data, "kind").unwrap_or("evidence");
    if kind == "qa_deploy" {
        return Ok(());
    }
    let Some(id) = ev.subject.as_deref() else { return Ok(()) };
    let mut r = new_row(cfg, ev, format!("evidence:{id}"), "evidence", kind);
    r.data = json!({"evidence": id, "kind": kind});
    tx.put_feed(&r)
}

fn decision(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let Some(d) = ev.decision_id.clone().or_else(|| ev.subject.clone()) else { return Ok(()) };
    let verb = match ev.kind.as_str() {
        ty::DECISION_ASKED => "asked",
        ty::DECISION_ANSWERED => "answered",
        _ => "dropped",
    };
    let mut r = new_row(cfg, ev, format!("decision:{d}:{verb}:{}", ev.seq), "decision", verb);
    r.data =
        json!({"decision": d, "answer": str_of(&ev.data, "answer").map(clip), "gate_for": ev.data.get("gate_for")});
    tx.put_feed(&r)
}

fn room(tx: &mut dyn Tx, cfg: &Config, ev: &Event) -> Result<()> {
    let d = &ev.data;
    let (verb, text) = match ev.kind.as_str() {
        // A desk message (the owner's and one session's, or unresolved) is no feed line: `loom feed` shows every
        // session the feed (CER-316 r4 audit).
        ty::MSG_SENT if crate::domain::ops::desk::classify(&*tx, cfg, ev, &mut Default::default())?.is_some() => {
            return Ok(());
        }
        ty::MSG_SENT => match str_of(d, "kind") {
            Some("request") => ("asked", str_of(d, "text")),
            Some("handoff") => ("handed off", str_of(d, "text")),
            _ => return Ok(()),
        },
        ty::PIN_ADDED => ("pinned", str_of(d, "text")),
        _ => ("shared", str_of(d, "name")),
    };
    let mut r = new_row(cfg, ev, format!("room:{}", ev.seq), "room", verb);
    r.data = json!({"text": text.map(clip), "to": d.get("to"), "from": d.get("from_handle")});
    tx.put_feed(&r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_tags_are_what_deploys_run_on() {
        for t in ["v0.1.32", "rel-v0.3.34", "rel.v0.8.34", "docs-v0.1.4", "obs.v0.9.52", "refs/tags/v1.2"] {
            assert!(is_version_tag(t), "{t}");
        }
        for b in ["release", "main", "cer-198-feed", "patch-release", "v2-redesign", "dev"] {
            assert!(!is_version_tag(b), "{b}");
        }
    }

    #[test]
    fn clipped_text_is_one_line() {
        assert_eq!(clip("first\nsecond"), "first…");
        assert_eq!(clip("short"), "short");
    }
}
