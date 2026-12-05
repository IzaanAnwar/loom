//! Applies a GraphQL response: upserts each `pr` row and emits its lifecycle events, every one with a
//! stable dedupe key, so a rerun on the same GitHub state adds nothing. Opens the policy gates and moves each
//! between waiting on review and ready as the PR's head, checks and reviews change.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::json;

use super::node::{PrNode, Response};
use super::snapshot::{Snapshot, Who, snapshot};
use super::{SyncReport, SyncedPr, gate, link};
use crate::clock::Ts;
use crate::domain::event::{NewEvent, ty};
use crate::domain::input::DecisionAsk;
use crate::domain::model::*;
use crate::domain::ops::gate::MOOT_GATE;
use crate::domain::ops::{self, Ctx};
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, Tx};

pub const ACTOR: &str = "service:gh";
pub const PR_REVIEWED: &str = "pr.reviewed";
pub const PR_READY: &str = "pr.ready";
pub const PR_CHECK_FAILED: &str = "pr.check_failed";

/// CER-660: what the sync's write transaction reads from the clones, fetched before it: every open PR's head (the
/// council's checks and review carrying read it), and for the self actor's open PRs the base and trunk tips GitHub
/// names (`open_gates`). Inside the transaction the clones are only read (`heads::local_only`), so a slow or hanging
/// `git fetch` never holds the database write lock that hooks wait on.
pub fn prefetch(gh: &super::GhConfig, self_login: Option<&str>, resp: &Response, at: Ts) {
    let Some(data) = resp.data.as_ref() else { return };
    for (repo, node) in data.prs() {
        let who = Who { self_login, author_id: None, work_id: None, stale_before: None };
        let snap = snapshot(repo, node, who, at);
        if !matches!(snap.pr.state, PrState::Open | PrState::Draft) {
            continue;
        }
        let Some(clone) = crate::gh::heads::PrClone::open(gh, &snap.pr) else { continue };
        if let (true, Some(base)) = (snap.own, snap.base_oid.as_deref()) {
            let tips = data.trunks(repo).map(|t| t.tips()).unwrap_or_default();
            clone.own_files_fetch(base, &tips);
        }
    }
}

/// The newest `synced_at` over every PR, which `--if-stale` compares with.
pub fn last_synced(r: &dyn Reader) -> Result<Option<Ts>> {
    r.prs_synced_at()
}

/// `fetched_at` is when the response was asked for: a row a later fetch already wrote is never overwritten
/// by this one (two syncs at once, the minute sync and merge-when-green's `--pr`, each write in turn).
pub fn apply(
    tx: &mut dyn Tx,
    caller: &Ctx,
    resp: &Response,
    fetched_at: Ts,
    only_pr: Option<&str>,
) -> Result<SyncReport> {
    let _local = super::heads::local_only();
    let ctx = Ctx {
        cfg: caller.cfg,
        now: caller.now,
        actor: service_actor(),
        session_id: None,
        run_id: None,
        source: Source::Sync,
        grant: None,
        on_behalf_of: None,
    };
    if tx.actor(ACTOR)?.is_none() {
        tx.upsert_actor(&ctx.actor)?;
    }
    let mut report = SyncReport {
        at: ctx.now,
        skipped: false,
        repos: Vec::new(),
        prs_seen: 0,
        events: 0,
        gates_opened: Vec::new(),
        open_own: 0,
        open_team: 0,
        awaiting_owner: 0,
        awaiting_team: 0,
        stale: 0,
        pr: None,
        errors: resp.errors.iter().map(|e| e.message.clone()).collect(),
    };
    let data = resp.data.as_ref().ok_or_else(|| Error::internal("gh graphql returned no data"))?;
    let mut trunks = BTreeMap::new();
    for (repo, _) in data.prs() {
        if let Some(t) = data.trunks(repo) {
            trunks.entry(repo.to_string()).or_insert_with(|| (t.tips(), t.default_branch().map(str::to_string)));
        }
    }
    let known = Known { blocked: unlinked(tx)?, manual: manual_links(tx)?, trunks };
    for (repo, node) in data.prs() {
        if !report.repos.iter().any(|r| r == repo) {
            report.repos.push(repo.to_string());
        }
        let synced = match sync_one(tx, &ctx, repo, node, fetched_at, &known, &mut report)? {
            Some(snap) => SyncedPr { pr: snap.pr, own: snap.own },
            None => {
                let pr = tx.pr(&node.url)?.ok_or_else(|| Error::internal("a newer row vanished"))?;
                SyncedPr { own: pr.author_id.as_deref() == Some(ctx.cfg.me.id.as_str()), pr }
            }
        };
        if only_pr.is_some_and(|u| u == synced.pr.url) {
            report.pr = Some(synced);
        }
    }
    report.repos.sort();
    relink(tx, &ctx, &known, &mut report)?;
    if let Some(url) = only_pr
        && report.pr.is_none()
    {
        return Err(Error::not_found("PR", url));
    }
    for p in tx.prs(&PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })? {
        if p.author_id.as_deref() == Some(ctx.cfg.me.id.as_str()) {
            report.open_own += 1;
        } else {
            report.open_team += 1;
        }
        match p.awaiting {
            PrAwaiting::Owner => report.awaiting_owner += 1,
            PrAwaiting::Team => report.awaiting_team += 1,
            PrAwaiting::Stale => report.stale += 1,
            PrAwaiting::None => {}
        }
    }
    Ok(report)
}

fn sync_one(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    repo: &str,
    node: &PrNode,
    fetched_at: Ts,
    known: &Known,
    report: &mut SyncReport,
) -> Result<Option<Snapshot>> {
    let (blocked, manual) = (&known.blocked, &known.manual);
    let old = tx.pr(&node.url)?;
    if old.as_ref().is_some_and(|o| o.synced_at > fetched_at) {
        return Ok(None);
    }
    let self_login = ctx.cfg.me.gh_login.as_deref();
    let author_id = match &node.author {
        Some(a) => Some(author_actor(tx, ctx, &a.login, a.typename == "Bot" || a.login.ends_with("[bot]"))?),
        None => None,
    };
    let closing: Vec<String> = node
        .closing_issues_references
        .iter()
        .map(|i| super::issue_ref(&i.repository.name_with_owner, i.number))
        .collect();
    let prefix = &ctx.cfg.work.prefix;
    let body_named = link::work_from_text(node.body.as_deref().unwrap_or_default(), prefix, link::PR_KEYWORDS);
    let mut named = link::work_from_title(&node.title, prefix);
    link::push_new(&mut named, body_named.clone());
    let mut works = link::existing_named(tx, prefix, &node.head_ref_name, named, &closing)?;
    // A link made earlier (a late link, a title since edited) stays, if its author may link it.
    let before: Vec<String> = old.iter().flat_map(|o| o.work_id.iter().chain(&o.also_work)).cloned().collect();
    for w in &before {
        if !works.contains(w) {
            works.push(w.clone());
        }
    }
    works.retain(|w| !blocked.contains_key(&(node.url.clone(), w.clone())));
    let login = node.author.as_ref().map(|a| a.login.as_str());
    let issued = link::existing_named(tx, prefix, "", Vec::new(), &closing)?;
    let mut proposed = Vec::new();
    let mut kept = Vec::new();
    for w in works {
        let pair = (node.url.clone(), w.clone());
        if manual.contains(&pair)
            || issued.contains(&w)
            || may_link(tx, ctx.cfg, author_id.as_deref(), login, &w, &node.title)?
        {
            kept.push(w);
        } else {
            proposed.push(w);
        }
    }
    let works = kept;
    let work_id = works.first().cloned();
    let stale_days = Duration::from_secs(u64::from(ctx.cfg.capacity.review.stale_days) * 86_400);
    let who = Who { self_login, author_id, work_id, stale_before: Some(ctx.now.minus(stale_days)) };
    let mut snap = snapshot(repo, node, who, fetched_at);
    if let Some((tips, default)) = known.trunks.get(repo) {
        (snap.trunk_tips, snap.default_branch) = (tips.clone(), default.clone());
    }
    snap.pr.also_work = works.iter().skip(1).cloned().collect();
    snap.pr.detail.named = body_named;
    tx.upsert_pr(&snap.pr)?;
    report.prs_seen += 1;
    propose(tx, ctx, &snap.pr, login, &proposed, &before, report)?;
    for ev in events(old.as_ref(), &snap) {
        if ops::emit(tx, ctx, ev)?.is_some() {
            report.events += 1;
        }
    }
    for ev in activity_events(ctx.cfg, old.as_ref(), &snap) {
        if ops::emit(tx, ctx, ev)?.is_some() {
            report.events += 1;
        }
    }
    for w in &snap.pr.also_work {
        for ev in item_events(&snap.pr, w, snap.own) {
            if ops::emit(tx, ctx, ev)?.is_some() {
                report.events += 1;
            }
        }
    }
    for w in snap.pr.work_id.iter().chain(&snap.pr.also_work).filter(|w| !before.contains(w)) {
        ops::evidence::share_qa_deploys(tx, ctx, &snap.pr, w)?;
    }
    open_gates(tx, ctx, &snap, report)?;
    if let Some(work_id) = snap.pr.work_id.as_deref() {
        ops::gate::restage(tx, ctx, work_id, Some(&snap.pr.url))?;
    }
    Ok(Some(snap))
}

/// A PR is linked when it is first synced, and a closed or merged one is never fetched again, so a PR stored
/// before the item it names existed (an import after the first sync) is linked here once the item does.
fn relink(tx: &mut dyn Tx, ctx: &Ctx, known: &Known, report: &mut SyncReport) -> Result<()> {
    let (blocked, manual) = (&known.blocked, &known.manual);
    let prefix = &ctx.cfg.work.prefix;
    for mut p in tx.prs(&PrQuery::default())? {
        let branch = p.branch.clone().unwrap_or_default();
        let mut named = link::work_from_title(p.title.as_deref().unwrap_or_default(), prefix);
        link::push_new(&mut named, p.detail.named.clone());
        let found = link::existing_named(tx, prefix, &branch, named, &p.detail.issues)?;
        let linked: Vec<String> = p.work_id.iter().chain(&p.also_work).cloned().collect();
        let candidates: Vec<String> = found
            .into_iter()
            .filter(|w| !linked.contains(w) && !blocked.contains_key(&(p.url.clone(), w.clone())))
            .collect();
        if candidates.is_empty() {
            continue;
        }
        let login = match p.author_id.as_deref() {
            Some(a) => tx.actor(a)?.and_then(|a| a.gh_login),
            None => None,
        };
        let issued = link::existing_named(tx, prefix, "", Vec::new(), &p.detail.issues)?;
        let (mut new, mut proposed) = (Vec::new(), Vec::new());
        for w in candidates {
            let pair = (p.url.clone(), w.clone());
            if manual.contains(&pair)
                || issued.contains(&w)
                || may_link(
                    tx,
                    ctx.cfg,
                    p.author_id.as_deref(),
                    login.as_deref(),
                    &w,
                    p.title.as_deref().unwrap_or_default(),
                )?
            {
                new.push(w);
            } else {
                proposed.push(w);
            }
        }
        propose(tx, ctx, &p, login.as_deref(), &proposed, &[], report)?;
        if new.is_empty() {
            continue;
        }
        let own = p.author_id.as_deref() == Some(ctx.cfg.me.id.as_str());
        if p.work_id.is_none() {
            p.work_id = Some(new[0].clone());
            p.also_work.extend(new[1..].iter().cloned());
        } else {
            p.also_work.extend(new.iter().cloned());
        }
        tx.upsert_pr(&p)?;
        for w in &new {
            for ev in item_events(&p, w, own) {
                if ops::emit(tx, ctx, ev)?.is_some() {
                    report.events += 1;
                }
            }
            ops::evidence::share_qa_deploys(tx, ctx, &p, w)?;
        }
    }
    Ok(())
}

/// Whether a PR's own words may link it to `work_id` (CER-275): the owner's sessions write as the owner, so the
/// owner's logins may; anyone else only on an item they are accountable for or that names their login. Teammates
/// use CER numbers from other trackers, and a number match alone once put six of their PRs on unrelated items.
fn may_link(
    r: &dyn Reader,
    cfg: &crate::config::Config,
    author_id: Option<&str>,
    login: Option<&str>,
    work_id: &str,
    pr_title: &str,
) -> Result<bool> {
    if author_id == Some(cfg.me.id.as_str())
        || login.is_some_and(|l| cfg.me.logins().iter().any(|m| m.eq_ignore_ascii_case(l)))
    {
        return Ok(true);
    }
    let Some(w) = r.work(work_id)? else { return Ok(false) };
    if author_id.is_some() && w.accountable_id.as_deref() == author_id {
        return Ok(true);
    }
    Ok(login.is_some_and(|l| names_login(&w.body_md, l) || names_login(&w.title, l)) || strong_match(&w, pr_title))
}

/// CER-493: a PR whose title names the item and shares at least two words of its title links on its own: a number
/// alone once linked six unrelated PRs (CER-275), a number with the same words is the item.
fn strong_match(w: &Work, pr_title: &str) -> bool {
    let words = |t: &str| -> std::collections::BTreeSet<String> {
        t.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|x| x.len() > 3 && !x.chars().all(|c| c.is_ascii_digit()))
            .map(str::to_string)
            .collect()
    };
    let names = pr_title.to_uppercase().split(|c: char| !(c.is_alphanumeric() || c == '-')).any(|x| x == w.id);
    names && words(&w.title).intersection(&words(pr_title)).count() >= 2
}

/// `@login` or `login` as a whole word, ignoring case.
fn names_login(text: &str, login: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let l = login.to_ascii_lowercase();
    lower.match_indices(&l).any(|(at, _)| {
        let before = lower[..at].chars().next_back();
        let after = lower[at + l.len()..].chars().next();
        before.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            && after.is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    })
}

/// The (PR URL, item) pairs `work link` made and no later `work unlink` undid: they stay whoever wrote the PR.
pub type Manual = BTreeSet<(String, String)>;

/// What a sync knows of the links people made by hand: the pairs unlinked and the pairs linked.
pub struct Known {
    pub blocked: Unlinked,
    pub manual: Manual,
    /// Per repo: its trunk tips and default branch as GitHub reported them this sync (`Data::trunks`).
    pub trunks: BTreeMap<String, RepoTrunks>,
}

/// A repo's trunk tips as (branch, commit id) and its default branch.
pub type RepoTrunks = (Vec<(String, String)>, Option<String>);

pub fn manual_links(r: &dyn Reader) -> Result<Manual> {
    let mut last: BTreeMap<(String, String), (i64, bool)> = BTreeMap::new();
    let q = EventQuery { kinds: vec![ty::PR_OPENED.to_string(), ty::PR_UNLINKED.to_string()], ..Default::default() };
    for e in r.events(&q)? {
        let (Some(url), Some(w)) = (e.subject, e.work_id) else { continue };
        let manual = e.kind == ty::PR_OPENED && e.data.get("how").and_then(|h| h.as_str()) == Some("manual");
        if manual || e.kind == ty::PR_UNLINKED {
            last.insert((url, w), (e.seq, manual));
        }
    }
    Ok(last.into_iter().filter(|(_, (_, m))| *m).map(|(k, _)| k).collect())
}

/// A link the PR's words name but its author may not make: shown on the item as proposed (`pr.link_proposed`, once
/// per pair), and taken off when an earlier sync had already applied it.
fn propose(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    p: &Pr,
    login: Option<&str>,
    proposed: &[String],
    before: &[String],
    report: &mut SyncReport,
) -> Result<()> {
    for w in proposed {
        if before.contains(w) {
            let reason =
                format!("{} wrote it and is not on {w}: proposed instead (CER-275)", login.unwrap_or("its author"));
            let data = json!({"reason": reason, "by": ACTOR, "primary": p.work_id.is_none(), "work_id": p.work_id});
            ops::emit(tx, ctx, ctx.event(ty::PR_UNLINKED).work(Some(w)).subject(&p.url).data(data))?;
        }
        let data = json!({"author": login, "branch": p.branch, "number": p.number, "repo": p.repo});
        let ev = ctx.event(ty::PR_LINK_PROPOSED).work(Some(w)).subject(&p.url).data(data).dedupe(format!(
            "{}:{}:{w}",
            ty::PR_LINK_PROPOSED,
            p.url
        ));
        if ops::emit(tx, ctx, ev)?.is_some() {
            report.events += 1;
        }
    }
    Ok(())
}

fn author_actor(tx: &mut dyn Tx, ctx: &Ctx, login: &str, bot: bool) -> Result<String> {
    if let Some(p) = ops::people::by_login(ctx.cfg, login) {
        if tx.actor(&p.id)?.is_none() {
            ops::people::reconcile(tx, ctx.cfg)?;
        }
        return Ok(p.id.clone());
    }
    if let Some(a) = tx.actor_by_gh(login)? {
        return Ok(a.id);
    }
    let mut id = if bot {
        format!("service:{}", login.trim_end_matches("[bot]").to_ascii_lowercase())
    } else {
        login.to_ascii_lowercase()
    };
    if tx.actor(&id)?.is_some() {
        id = format!("gh:{login}");
    }
    tx.upsert_actor(&Actor {
        id: id.clone(),
        kind: if bot { ActorKind::Service } else { ActorKind::Human },
        name: None,
        gh_login: Some(login.to_string()),
        linear_id: None,
        is_self: false,
    })?;
    Ok(id)
}

fn service_actor() -> Actor {
    Actor {
        id: ACTOR.to_string(),
        kind: ActorKind::Service,
        name: Some("GitHub sync".to_string()),
        gh_login: None,
        linear_id: None,
        is_self: false,
    }
}

/// The events that take the stored row `old` to `s`. Pure; the dedupe keys make reruns add nothing.
pub fn events(old: Option<&Pr>, s: &Snapshot) -> Vec<NewEvent> {
    let p = &s.pr;
    let url = p.url.as_str();
    let work = p.work_id.as_deref();
    let ev = |kind: &str| NewEvent::new(kind, ACTOR, Source::Sync).work(work).subject(url);
    let mut out = Vec::new();

    if old.is_none_or(|o| o.work_id != p.work_id) {
        out.push(opened_event(p, s.own));
    }
    if old.is_some_and(|o| o.state == PrState::Draft) && p.state != PrState::Draft {
        out.push(ev(PR_READY).dedupe(format!("{PR_READY}:{url}")));
    }
    if let Some(o) = old {
        let changed = changed_fields(o, p);
        if !changed.is_empty() {
            out.push(ev(ty::PR_UPDATED).data(json!({ "changed": changed })));
        }
    }
    for r in &s.reviews {
        out.push(
            ev(PR_REVIEWED)
                .data(json!({"via": "github", "state": r.state, "at": r.at}))
                .dedupe(format!("{PR_REVIEWED}:{url}:gh:{}", r.id)),
        );
    }
    for n in 1..=s.body_rounds {
        out.push(
            ev(PR_REVIEWED)
                .data(json!({"via": "body", "round": n, "at": p.synced_at}))
                .dedupe(format!("{PR_REVIEWED}:{url}:round:{n}")),
        );
    }
    let sha = p.head_sha.as_deref().unwrap_or("-");
    for name in &s.failed_checks {
        out.push(
            ev(PR_CHECK_FAILED)
                .data(json!({"name": name, "head_sha": sha}))
                .dedupe(format!("{PR_CHECK_FAILED}:{url}:{sha}:{name}")),
        );
    }
    match p.state {
        PrState::Merged => out.push(merged_event(p)),
        PrState::Closed if old.is_none_or(|o| o.state != PrState::Closed) => {
            let at = s.closed_at.map(|t| t.to_string()).unwrap_or_else(|| "-".into());
            out.push(ev(ty::PR_CLOSED).data(json!({"at": s.closed_at})).dedupe(format!("{}:{url}:{at}", ty::PR_CLOSED)))
        }
        _ => {}
    }
    out
}

/// The feed's facts from one PR read: each commit on a head loom hadn't read yet (`commit.seen`), and the
/// head's finished checks (`pr.ci`, once per head and result). Pure; dedupe keys make reruns add nothing.
pub fn activity_events(cfg: &crate::config::Config, old: Option<&Pr>, s: &Snapshot) -> Vec<NewEvent> {
    let p = &s.pr;
    let mut out = Vec::new();
    let head_moved = old.is_none_or(|o| o.head_sha != p.head_sha || o.detail.commits.is_none());
    if head_moved {
        for c in &s.commits {
            let author = c.login.as_deref().and_then(|l| ops::people::by_login(cfg, l)).map(|m| m.id.clone());
            out.push(
                NewEvent::new(ty::COMMIT_SEEN, ACTOR, Source::Sync)
                    .work(p.work_id.as_deref())
                    .subject(format!("{}@{}", p.repo, c.sha))
                    .data(json!({"repo": p.repo, "sha": c.sha, "branch": p.branch, "pr": p.url, "number": p.number,
                                 "message": c.message, "login": c.login, "name": c.name, "person": author,
                                 "at": c.at}))
                    .dedupe(format!("{}:{}:{}", ty::COMMIT_SEEN, p.repo, c.sha)),
            );
        }
    }
    if let Some(run) = &s.ci_run {
        let e2e: Vec<String> = cfg.kpi.e2e_checks.iter().map(|c| c.to_ascii_lowercase()).collect();
        let e2e_checks: Vec<&(String, bool)> =
            run.checks.iter().filter(|(n, _)| e2e.iter().any(|e| n.to_ascii_lowercase().contains(e))).collect();
        let e2e = (!e2e_checks.is_empty())
            .then(|| json!({"passed": e2e_checks.iter().filter(|(_, ok)| *ok).count(), "total": e2e_checks.len()}));
        let state = if run.ok { "success" } else { "failure" };
        let failed: Vec<&String> = run.failed.iter().take(10).collect();
        out.push(
            NewEvent::new(ty::PR_CI, ACTOR, Source::Sync)
                .work(p.work_id.as_deref())
                .subject(p.url.as_str())
                .outcome(if run.ok { "ok" } else { "fail" })
                .data(json!({"repo": p.repo, "number": p.number, "head_sha": run.head, "branch": p.branch,
                             "state": state, "total": run.total, "passed": run.passed, "failed": failed,
                             "e2e": e2e, "at": run.at}))
                .dedupe(format!("{}:{}:{}:{state}", ty::PR_CI, p.url, run.head)),
        );
    }
    out
}

fn pr_event(kind: &str, p: &Pr) -> NewEvent {
    NewEvent::new(kind, ACTOR, Source::Sync).work(p.work_id.as_deref()).subject(p.url.as_str())
}

fn opened_event(p: &Pr, own: bool) -> NewEvent {
    let link = p.work_id.as_deref().unwrap_or("-");
    pr_event(ty::PR_OPENED, p)
        .data(json!({"repo": p.repo, "number": p.number, "draft": p.state == PrState::Draft, "own": own,
                     "at": p.opened_at}))
        .dedupe(format!("{}:{}:{link}", ty::PR_OPENED, p.url))
}

fn merged_event(p: &Pr) -> NewEvent {
    let key = format!("{}:{}:{}", ty::PR_MERGED, p.url, p.work_id.as_deref().unwrap_or("-"));
    pr_event(ty::PR_MERGED, p).data(json!({"merge_sha": p.merge_sha, "at": p.merged_at})).dedupe(key)
}

/// The (PR URL, item) pairs `work unlink` removed and no later `work link` restored, with the unlink's seq: sync
/// and relink never link them again.
pub type Unlinked = BTreeMap<(String, String), i64>;

pub fn unlinked(r: &dyn Reader) -> Result<Unlinked> {
    let mut out = Unlinked::new();
    let kinds = vec![ty::PR_UNLINKED.to_string(), ty::PR_LINK_DISMISSED.to_string()];
    for e in r.events(&EventQuery { kinds, ..Default::default() })? {
        // A person's unlink or "Not this item" holds; the sync's own takedown (CER-275) is only a proposal, so the
        // PR links again once its author may link it.
        if e.actor_id.starts_with("service:") {
            continue;
        }
        if let (Some(url), Some(w)) = (e.subject, e.work_id) {
            out.insert((url, w), e.seq);
        }
    }
    let urls: BTreeSet<String> = out.keys().map(|(u, _)| u.clone()).collect();
    for url in urls {
        let q = EventQuery { kinds: vec![ty::PR_OPENED.to_string()], subject: Some(url.clone()), ..Default::default() };
        for e in r.events(&q)?.into_iter().filter(|e| e.data.get("how").and_then(|h| h.as_str()) == Some("manual")) {
            let Some(w) = e.work_id else { continue };
            let key = (url.clone(), w);
            if out.get(&key).is_some_and(|seq| *seq < e.seq) {
                out.remove(&key);
            }
        }
    }
    Ok(out)
}

fn not_synced(url: &str) -> Error {
    Error::usage(format!("{url} is not synced yet: run `loom sync gh --pr {url}` first"))
}

/// An explicit link (`work link`): the synced PR at `url` also delivers `work_id`, which gets the same lifecycle
/// facts (opened, merged or closed) the PR's other items have. The sync keeps it, and it lifts an earlier unlink of
/// the pair. Exit 2 for a PR not synced yet.
pub fn link_pr(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, url: &str) -> Result<Pr> {
    link_pr_why(tx, ctx, work_id, url, None)
}

/// `link_pr` with why the PR delivers the item (`work link --reason`), recorded on each fact the link writes.
pub fn link_pr_why(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, url: &str, reason: Option<&str>) -> Result<Pr> {
    let reason = reason.map(str::trim).filter(|r| !r.is_empty());
    if reason.is_some_and(|r| r.chars().count() > 500) {
        return Err(Error::usage("--reason is at most 500 characters"));
    }
    if let Some(what) = reason.and_then(crate::domain::mask::credential_in) {
        return Err(Error::refused(format!("the reason looks like it carries a credential ({what})")));
    }
    ops::need_work(tx, work_id)?;
    let mut p = tx.pr(url)?.ok_or_else(|| not_synced(url))?;
    if p.work_id.as_deref() == Some(work_id) || p.also_work.iter().any(|w| w == work_id) {
        return Ok(p);
    }
    let after_unlink = unlinked(tx)?.get(&(url.to_string(), work_id.to_string())).copied();
    match p.work_id {
        None => p.work_id = Some(work_id.to_string()),
        Some(_) => p.also_work.push(work_id.to_string()),
    }
    tx.upsert_pr(&p)?;
    let sync = Ctx {
        actor: service_actor(),
        source: Source::Sync,
        session_id: None,
        run_id: None,
        grant: None,
        on_behalf_of: None,
        ..ctx.clone()
    };
    if tx.actor(ACTOR)?.is_none() {
        tx.upsert_actor(&sync.actor)?;
    }
    let own = p.author_id.as_deref() == Some(ctx.cfg.me.id.as_str());
    for mut ev in item_events(&p, work_id, own) {
        // The first link's facts are already recorded under these keys; a link after an unlink is a new fact.
        if let Some(seq) = after_unlink {
            ev.dedupe = ev.dedupe.map(|k| format!("{k}:relinked:{seq}"));
        }
        let mut data = json!({"how": "manual", "by": ctx.actor.id});
        if let Some(r) = reason {
            data["reason"] = json!(r);
        }
        ops::emit(tx, &sync, ev.data_merge(data))?;
    }
    ops::evidence::share_qa_deploys(tx, &sync, &p, work_id)?;
    Ok(tx.pr(url)?.unwrap_or(p))
}

/// `work unlink`: the synced PR at `url` no longer delivers `work_id`. The `pr.unlinked` event (who, why) takes the
/// PR's facts off the item's stage, and sync and relink never link the pair again; only a later `work link` does.
pub fn unlink_pr(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, url: &str, reason: &str) -> Result<Pr> {
    ops::need_work(tx, work_id)?;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(Error::usage("work unlink needs --reason: why this PR doesn't deliver the item"));
    }
    let mut p = tx.pr(url)?.ok_or_else(|| not_synced(url))?;
    let primary = p.work_id.as_deref() == Some(work_id);
    if !primary && !p.also_work.iter().any(|w| w == work_id) {
        // A proposed link that is wrong: the proposal leaves the item.
        if proposed_links(&*tx, Some(work_id))?.iter().any(|l| l.url == url) {
            let data = json!({"reason": reason, "by": ctx.actor.id});
            ops::emit(tx, ctx, ctx.event(ty::PR_LINK_DISMISSED).work(Some(work_id)).subject(url).data(data))?;
            return Ok(p);
        }
        return Err(Error::usage(format!("{url} doesn't link {work_id}")));
    }
    // Re-review NEW-B2: only the owner moves an open PR off the item whose merge gate holds it (a gate naming no PR
    // follows its item's PRs); the gates that name the PR hold its merge on any item anyway.
    if !ctx.is_human() && matches!(p.state, PrState::Open | PrState::Draft) {
        let gates: Vec<String> = ops::gate::holding(&*tx, ctx, Some(work_id), Some(url), GateFor::Merge)?
            .into_iter()
            .map(|d| d.id)
            .collect();
        if !gates.is_empty() {
            return Err(Error::refused(format!(
                "{url} waits on the owner's merge gate on {work_id} ({}). Only the owner moves it off {work_id}",
                gates.join(", ")
            )));
        }
    }
    if primary {
        p.work_id = (!p.also_work.is_empty()).then(|| p.also_work.remove(0));
    } else {
        p.also_work.retain(|w| w != work_id);
    }
    tx.upsert_pr(&p)?;
    let data = json!({"reason": reason, "by": ctx.actor.id, "primary": primary, "work_id": p.work_id});
    ops::emit(tx, ctx, ctx.event(ty::PR_UNLINKED).work(Some(work_id)).subject(url).data(data))?;
    Ok(tx.pr(url)?.unwrap_or(p))
}

/// A PR the sync would have linked to an item but its author may not (CER-275), until linked or dismissed.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ProposedLink {
    pub url: String,
    pub work_id: String,
    pub repo: String,
    pub number: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub at: Ts,
}

/// The open proposals, on one item or all, newest first.
pub fn proposed_links(r: &dyn Reader, work_id: Option<&str>) -> Result<Vec<ProposedLink>> {
    let q = EventQuery {
        kinds: vec![ty::PR_LINK_PROPOSED.into(), ty::PR_LINK_DISMISSED.into(), ty::PR_OPENED.into()],
        work_id: work_id.map(str::to_string),
        ..Default::default()
    };
    let mut open: BTreeMap<(String, String), ProposedLink> = BTreeMap::new();
    for e in r.events(&q)? {
        let (Some(url), Some(w)) = (e.subject.clone(), e.work_id.clone()) else { continue };
        let key = (url.clone(), w.clone());
        match e.kind.as_str() {
            ty::PR_LINK_PROPOSED => {
                let text = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::to_string);
                open.insert(
                    key,
                    ProposedLink {
                        url,
                        work_id: w,
                        repo: text("repo").unwrap_or_default(),
                        number: e.data.get("number").and_then(|v| v.as_i64()).unwrap_or(0),
                        author: text("author"),
                        branch: text("branch"),
                        at: e.ts,
                    },
                );
            }
            _ if e.kind == ty::PR_LINK_DISMISSED || e.data.get("how").and_then(|h| h.as_str()) == Some("manual") => {
                open.remove(&key);
            }
            _ => {}
        }
    }
    let mut out: Vec<ProposedLink> = open.into_values().collect();
    out.sort_by_key(|l| std::cmp::Reverse(l.at));
    Ok(out)
}

/// The lifecycle events of `p` for one of the items it links (`work`), with the keys a first sight on that item
/// gives: so a late link, or each further item of a multi-item PR, gets the same facts the first item did.
fn item_events(p: &Pr, work: &str, own: bool) -> Vec<NewEvent> {
    let p = Pr { work_id: Some(work.to_string()), ..p.clone() };
    let mut out = vec![opened_event(&p, own)];
    match p.state {
        PrState::Merged => out.push(merged_event(&p)),
        PrState::Closed => {
            out.push(pr_event(ty::PR_CLOSED, &p).data(json!({"at": p.detail.updated_at})).dedupe(format!(
                "{}:{}:{work}",
                ty::PR_CLOSED,
                p.url
            )))
        }
        _ => {}
    }
    out
}

fn changed_fields(o: &Pr, n: &Pr) -> Vec<&'static str> {
    let mut c = Vec::new();
    let mut diff = |name, differs: bool| {
        if differs {
            c.push(name)
        }
    };
    diff("state", o.state != n.state);
    diff("review", o.review != n.review);
    diff("awaiting", o.awaiting != n.awaiting);
    diff("review_rounds", o.review_rounds != n.review_rounds);
    diff("ci", o.ci != n.ci);
    diff("head_sha", o.head_sha != n.head_sha);
    diff("title", o.title != n.title);
    diff("branch", o.branch != n.branch);
    diff("work_id", o.work_id != n.work_id);
    diff("merge_sha", o.merge_sha != n.merge_sha);
    c
}

/// The gate's latest drop was loom's, as moot: a need for it again asks it again (review S1). A gate dropped for a
/// closed PR is not: once the PR reopens that same gate holds again (`ops::gate::dropped_but_holding`), so no second
/// one is asked (third review B2).
fn dropped_as_moot(r: &dyn crate::store::Reader, id: &str) -> Result<bool> {
    let q = crate::store::EventQuery {
        decision_id: Some(id.to_string()),
        kinds: vec![ty::DECISION_DROPPED.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.first().is_some_and(|e| e.data.get("reason").and_then(|v| v.as_str()) == Some(MOOT_GATE)))
}

/// Gates apply to the self actor's open PRs on a work item; other authors' PRs are read-only here.
fn open_gates(tx: &mut dyn Tx, ctx: &Ctx, s: &Snapshot, report: &mut SyncReport) -> Result<()> {
    let (Some(work_id), true, PrState::Open) = (s.pr.work_id.as_deref(), s.own, s.pr.state) else {
        return Ok(());
    };
    let Some(work) = tx.work(work_id)? else { return Ok(()) };
    let label = format!("{}#{}", s.pr.repo.rsplit('/').next().unwrap_or(&s.pr.repo), s.pr.number);
    // The item's merge gates, and (final review N3) every merge gate naming this PR on whichever item: after a
    // retitle put another item first, the old item's gate for the same change still counts as asked.
    let mut gates = tx.decisions(&DecisionQuery {
        work_id: Some(work_id.to_string()),
        gate_for: Some(GateFor::Merge),
        ..Default::default()
    })?;
    // CER-654: read only the gates naming this PR, not every merge gate ever, on each PR's sync.
    let naming =
        DecisionQuery { gate_for: Some(GateFor::Merge), unblocks_pr: Some(s.pr.url.clone()), ..Default::default() };
    for d in tx.decisions(&naming)? {
        if ops::gate::pr_of(&d.unblocks) == Some(s.pr.url.as_str()) && !gates.iter().any(|g| g.id == d.id) {
            gates.push(d);
        }
    }
    let path_gate = format!("Merge gate: {label} changes ");
    // An open path gate, one dropped when its PR closed that holds again now it reopened (third review B2), or
    // (final review N2) one passed by anyone but the owner's own yes: each is judged moot by GitHub's list below.
    let mut path_gates: Vec<&Decision> = Vec::new();
    for d in gates
        .iter()
        .filter(|d| ops::gate::pr_of(&d.unblocks) == Some(s.pr.url.as_str()) && d.what.starts_with(&path_gate))
    {
        let live = match d.state {
            DecisionState::Open => true,
            DecisionState::Dropped => ops::gate::dropped_for_closed_pr(&*tx, &d.id)?,
            DecisionState::Answered | DecisionState::Done => {
                let yes = d.answer.as_deref().is_some_and(|a| ops::decide::gate_approves(d.kind, &d.options, a));
                yes && !ops::gate::answered_by_owner(d)
            }
        };
        if live {
            path_gates.push(d);
        }
    }
    let gh_needs = gate::merge_needs(ctx.cfg, &work, &label, &s.files, s.changed_files, s.renamed);
    // Final review S1, S3: a trunk is a `[gate.merge] trunks` branch or the repo's default branch per GitHub.
    let base_is_trunk =
        s.pr.base.as_deref().is_some_and(|b| {
            ctx.cfg.gate.merge.trunks.iter().any(|t| t == b) || s.default_branch.as_deref() == Some(b)
        });
    // CER-308: the clone's own-change files decide which gates open, never which drop, and only for a PR into a
    // branch that isn't a trunk, read at the commits GitHub says its base and the trunks are at (final review S1); a
    // PR into a trunk opens by GitHub's own list.
    let own = match (gh_needs.iter().any(|n| n.domain.is_some()), base_is_trunk, s.base_oid.as_deref()) {
        (true, false, Some(base)) => {
            crate::gh::heads::PrClone::open(&ctx.cfg.gh, &s.pr).and_then(|c| c.own_files(base, &s.trunk_tips))
        }
        _ => None,
    };
    // CER-654: GitHub names a renamed file by its new path only, so a list with a rename gates every domain. On a PR
    // into a trunk the clone, read at GitHub's base, names the old paths too: the gates are GitHub's list's plus
    // those of the old paths (extra gates only, never fewer), and no domain is gated just for not being visible.
    let whole_list = s.changed_files.is_none_or(|n| n as usize <= s.files.len());
    let renamed_paths = match (own.is_none() && base_is_trunk && whole_list && s.renamed, s.base_oid.as_deref()) {
        (true, Some(base)) => {
            crate::gh::heads::PrClone::open(&ctx.cfg.gh, &s.pr).and_then(|c| c.own_files(base, &[]))
        }
        _ => None,
    };
    let needs = match (&own, &renamed_paths) {
        (Some(o), _) => gate::merge_needs(ctx.cfg, &work, &label, o, Some(o.len() as u32), false),
        (None, Some(old)) => {
            let mut all: Vec<String> = s.files.clone();
            all.extend(old.iter().filter(|f| !s.files.contains(f)).cloned());
            gate::merge_needs(ctx.cfg, &work, &label, &all, Some(all.len() as u32), false)
        }
        _ => gh_needs.clone(),
    };
    // Re-review NEW-S2, third review B1 (D-1023): a path gate is moot only when GitHub's own file list for the PR no
    // longer touches the paths it was opened with (a cut-short list or one with a rename touches them all), and
    // today's rules on that list don't need it either; loom.toml's domains or paths changing since release nothing.
    // Final review S3: only for a PR into a trunk; the list of a PR into another branch says nothing about what
    // lands once its base is changed. Final review S4: a gate from before its paths were kept never drops as moot:
    // the owner or the PR closing releases it.
    let mut moot = Vec::new();
    if base_is_trunk {
        for d in path_gates {
            let still = gh_needs.iter().any(|n| n.what == d.what)
                || match ops::gate::opened_paths(&*tx, &d.id)? {
                    Some(paths) => gate::still_touches(&paths, &s.files, s.changed_files, s.renamed),
                    None => true,
                };
            if !still {
                moot.push((d.id.clone(), d.work_id.clone()));
            }
        }
    }
    if !moot.is_empty() {
        let loom = ops::gate::loom_ctx(tx, ctx)?;
        for (id, work) in moot {
            let ev = loom.event(ty::DECISION_DROPPED).decision(&id).work(work.as_deref().or(Some(work_id)));
            ops::emit(tx, &loom, ev.data(json!({"reason": MOOT_GATE})))?;
        }
    }
    if needs.is_empty() {
        return Ok(());
    }
    // A gate dropped as moot opens again once the PR's change needs it again (review S1); one dropped for a closed
    // PR counts as asked: it holds again itself (third review B2). Re-read: the drops above changed some.
    let mut asked: Vec<String> = Vec::new();
    for g in &gates {
        let d = tx.decision(&g.id)?.unwrap_or_else(|| g.clone());
        let moot = d.state == DecisionState::Dropped && dropped_as_moot(&*tx, &d.id)?;
        if !moot {
            asked.push(d.what);
        }
    }
    for need in needs.into_iter().filter(|n| !asked.contains(&n.what)) {
        let extra = match need.domain.is_some() {
            true => json!({"paths": need.paths}),
            false => json!({}),
        };
        let d = ops::decide::ask_with(
            tx,
            ctx,
            &DecisionAsk {
                kind: DecisionKind::Approval,
                what: need.what,
                ask: need.ask,
                unblocks: format!("{work_id} merge ({})", s.pr.url),
                options: vec!["Approve".to_string(), "Hold".to_string()],
                gate_for: Some(GateFor::Merge),
                work_id: Some(work_id.to_string()),
            },
            extra,
        )?;
        report.gates_opened.push(d.id);
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    /// CER-493: a teammate's PR "Domain Security cart add-on (ENG-425)" on the item "Domain Security cart add-on
    /// never starts" is that item; a PR that only shares the number is not.
    #[test]
    fn a_number_and_the_same_words_link_and_a_number_alone_does_not() {
        let w: Work = serde_json::from_value(serde_json::json!({"id": "ENG-425", "title": "Domain Security cart add-on never starts",
            "type": "feature", "repo": null, "areas": [], "priority": "none", "risk": "medium", "parent_id": null,
            "accountable_id": null, "created_by": "owner", "created_at": "2026-11-01T00:00:00.000Z", "ext_source": null,
            "ext_ref": null, "state": "todo", "state_since": null, "overridden": false, "block_note": null, "blocked": false,
            "blocked_reasons": [], "exec_summary": {"worst": null, "counts": {}}, "released_in": null}))
        .unwrap();
        assert!(strong_match(&w, "fix: Domain Security cart add-on starts (ENG-425)"));
        assert!(!strong_match(&w, "chore: bump deps (ENG-425)"), "a number alone");
        assert!(!strong_match(&w, "Domain Security cart add-on starts"), "no number");
    }

    use super::*;
    use crate::gh::node::Response;
    use crate::gh::snapshot::snapshot;

    const RESPONSE: &str = include_str!("../../fixtures/gh/graphql-repos.json");

    fn snaps() -> Vec<Snapshot> {
        let resp: Response = serde_json::from_str(RESPONSE).unwrap();
        let now: Ts = "2026-11-03T12:00:00Z".parse().unwrap();
        let mut out = Vec::new();
        for (repo, n) in resp.data.unwrap().prs() {
            let work = link::work_from_branch(&n.head_ref_name, "CER");
            let stale_before = Some("2026-10-20T12:00:00Z".parse().unwrap());
            let who = Who { self_login: Some("owner-login"), author_id: None, work_id: work, stale_before };
            out.push(snapshot(repo, n, who, now));
        }
        out
    }

    #[test]
    fn fixture_maps_to_rows() {
        let s = snaps();
        let open = s.iter().find(|s| s.pr.number == 560).unwrap();
        assert!(open.own);
        assert_eq!(open.pr.state, PrState::Open);
        assert_eq!(open.pr.awaiting, PrAwaiting::Owner);
        assert_eq!(open.pr.ci, CiState::Failure);
        assert_eq!(open.pr.review_rounds, 2);
        assert_eq!(open.failed_checks, vec!["e2e".to_string()]);
        assert!(open.files.iter().any(|f| f.contains("payments")));
        let stale = s.iter().find(|s| s.pr.number == 540).unwrap();
        assert_eq!(stale.pr.awaiting, PrAwaiting::Stale, "idle since 2026-10-01");
        let team = s.iter().find(|s| s.pr.number == 120).unwrap();
        assert!(!team.own);
        assert_eq!(team.pr.awaiting, PrAwaiting::Team);
        let merged = s.iter().find(|s| s.pr.state == PrState::Merged).unwrap();
        assert_eq!(merged.pr.merge_sha.as_deref(), Some("m3rg3d0000"));
    }

    #[test]
    fn a_rerun_on_the_same_state_adds_only_deduped_events() {
        for s in snaps() {
            let first = events(None, &s);
            assert!(first.iter().any(|e| e.kind == ty::PR_OPENED));
            let again = events(Some(&s.pr), &s);
            assert!(again.iter().all(|e| e.dedupe.is_some()), "{:?}", again);
            let keys = |v: &[NewEvent]| v.iter().filter_map(|e| e.dedupe.clone()).collect::<Vec<_>>();
            assert!(keys(&again).iter().all(|k| keys(&first).contains(k)));
        }
    }

    #[test]
    fn a_merge_is_one_event_whoever_sees_it_first() {
        let s = snaps().into_iter().find(|s| s.pr.state == PrState::Merged).unwrap();
        let mut open = s.pr.clone();
        open.state = PrState::Open;
        let from_open: Vec<_> = events(Some(&open), &s).into_iter().filter(|e| e.kind == ty::PR_MERGED).collect();
        let from_new: Vec<_> = events(None, &s).into_iter().filter(|e| e.kind == ty::PR_MERGED).collect();
        assert_eq!(from_open.len(), 1);
        assert_eq!(from_open[0].dedupe, from_new[0].dedupe);
        assert!(events(Some(&open), &s).iter().any(|e| e.kind == ty::PR_UPDATED));
    }
}
