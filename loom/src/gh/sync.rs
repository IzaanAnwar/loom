//! Applies a GraphQL response: upserts each `pr` row and emits its lifecycle events, every one with a
//! stable dedupe key, so a rerun on the same GitHub state adds nothing. Then settles where each of the owner's PRs
//! stands for its merge (`ops::merge::settle`).

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde_json::json;

use super::ci::CiFacts;
use super::node::{PrNode, Response};
use super::renames::Renames;
use super::required::{self, Required};
use super::snapshot::{Snapshot, Who, snapshot};
use super::{SyncReport, SyncedPr, link};
use crate::clock::Ts;
use crate::domain::event::{NewEvent, ty};
use crate::domain::item_key::ItemKeys;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::error::{Error, Result};
use crate::store::{EventQuery, PrQuery, Reader, Tx};

pub const ACTOR: &str = "service:gh";
pub const PR_REVIEWED: &str = "pr.reviewed";
pub const PR_READY: &str = "pr.ready";
pub const PR_CHECK_FAILED: &str = "pr.check_failed";

/// What the sync's write transaction reads from the clones, fetched before it: every open PR's head (the
/// council's checks and review carrying read it). Inside the transaction the clones are only read
/// (`heads::local_only`), so a slow or hanging `git fetch` never holds the database write lock that hooks wait on.
pub fn prefetch(gh: &super::GhConfig, self_logins: &[String], resp: &Response, at: Ts) -> Renames {
    let mut renames = Renames::default();
    let Some(data) = resp.data.as_ref() else { return renames };
    for (repo, node) in data.prs() {
        let who = Who { self_logins, author_id: None, work_id: None, stale_before: None };
        // Only the PR's state and head are read here, never its CI.
        let snap = snapshot(repo, node, who, at, CiFacts::default());
        if !matches!(snap.pr.state, PrState::Open | PrState::Draft) {
            continue;
        }
        crate::gh::heads::PrClone::open(gh, &snap.pr);
        let revisions = (snap.pr.head_sha.as_deref(), node.base_ref_oid.as_deref());
        if let (true, (Some(head), Some(base))) = (snap.own && super::renames::has_rename(node), revisions) {
            renames.fetch(repo, &snap.pr, head, base);
        }
    }
    renames
}

/// The newest `synced_at` over every PR, which `--if-stale` compares with.
pub fn last_synced(r: &dyn Reader) -> Result<Option<Ts>> {
    r.prs_synced_at()
}

/// Marks the PRs GitHub listed unchanged as synced at `fetched_at`, and settles the waits on them: their rows are
/// what GitHub shows now.
pub fn confirm(tx: &mut dyn Tx, caller: &Ctx, urls: &[String], fetched_at: Ts) -> Result<()> {
    tx.touch_prs(urls, fetched_at)?;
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
    ops::wait::settle_synced(tx, &ctx, urls)
}

/// `fetched_at` is when the response was asked for: a row a later fetch already wrote is never overwritten
/// by this one (two syncs at once, the minute sync and merge-when-green's `--pr`, each write in turn).
/// One PR as GitHub has it, fetched outside any transaction: what `apply_pr` writes.
pub struct PrFetch {
    pub url: String,
    resp: Response,
    renames: Renames,
    required: Vec<(required::Branch, required::Read)>,
    at: Ts,
}

/// A PR's head as one fetch read it: the repository and branch it lives on, and its commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedHead {
    /// `owner/name`: the fork, for a fork's PR.
    pub repo: String,
    pub branch: String,
    pub sha: String,
}

impl PrFetch {
    /// When it was fetched: its row's `synced_at`.
    pub fn at(&self) -> Ts {
        self.at
    }

    /// GitHub's answer.
    pub fn response(&self) -> &Response {
        &self.resp
    }

    /// The base branch's required checks it read over REST, if any.
    pub fn required(&self) -> &[(required::Branch, required::Read)] {
        &self.required
    }

    /// The fetched PR's head; `None` when GitHub named no head commit. A head repository GitHub no longer has is
    /// taken as the PR's own.
    pub fn head(&self) -> Option<FetchedHead> {
        let r0 = self.resp.data.as_ref()?.r0.as_ref()?;
        let pr = r0.pull_request.as_ref()?;
        let repo = pr.head_repository.as_ref().map_or(&r0.name_with_owner, |h| &h.name_with_owner);
        Some(FetchedHead { repo: repo.clone(), branch: pr.head_ref_name.clone(), sha: pr.head_ref_oid.clone()? })
    }
}

/// Fetches the one PR at `url` (a full PR URL), waiting at most `timeout` for GitHub, and its base branch's
/// required checks over REST when GraphQL hides them and `have` holds no fresh read.
pub fn fetch_pr(cfg: &crate::config::Config, url: &str, have: &Required, timeout: Duration, at: Ts) -> Result<PrFetch> {
    let (owner, name, number) = cfg.gh.own_pr(url)?;
    let resp = super::client::run(&super::client::pr_query(&owner, &name, number), timeout)?;
    let renames = prefetch(&cfg.gh, &cfg.me.logins(), &resp, at);
    let required = required::read(&required::wanted(&resp, have, at), at, timeout);
    Ok(PrFetch { url: url.to_string(), resp, renames, required, at })
}

/// Reads, before the write, what writing `resp` will read of the clones: each open PR of the owner's that loom has, at
/// the head and base GitHub shows now. Under a `cmd::git_memo` that the write keeps, the write then finds those
/// answers and runs no git while it holds the database's write lock; anything else it reads it still runs git for.
/// It runs without `heads::local_only`, so its answers are at least as complete as the write's own would be.
pub fn warm(r: &dyn Reader, cfg: &crate::config::Config, resp: &Response, now: Ts) -> Result<()> {
    let Some(data) = resp.data.as_ref() else { return Ok(()) };
    for (_, node) in data.prs() {
        let Some(mut pr) = r.pr(&node.url)? else { continue };
        if !matches!(pr.state, PrState::Open | PrState::Draft) || node.state != "OPEN" {
            continue;
        }
        pr.head_sha = node.head_ref_oid.clone().or(pr.head_sha);
        pr.base = node.base_ref_name.clone().or(pr.base);
        ops::merge::warm(r, cfg, &pr, now)?;
    }
    Ok(())
}

/// Writes a fetched PR, as the sync writes it; its row's `synced_at` is the fetch's time.
pub fn apply_pr(tx: &mut dyn Tx, caller: &Ctx, f: &PrFetch) -> Result<SyncReport> {
    Required::load(&*tx)?.store(tx, &f.required, f.at)?;
    apply(tx, caller, &f.resp, &f.renames, f.at, Some(&f.url))
}

/// How long one write of a sync over many PRs runs before it commits and lets other writers in.
pub const STEP: Duration = Duration::from_millis(250);

/// Writes every PR of `resp` and finishes the sync, in one transaction. A one-PR sync (`only_pr`) leaves `relink`
/// to the full sync: it reads every stored PR, and no single PR's read changes which items exist.
pub fn apply(
    tx: &mut dyn Tx,
    caller: &Ctx,
    resp: &Response,
    renames: &Renames,
    fetched_at: Ts,
    only_pr: Option<&str>,
) -> Result<SyncReport> {
    let mut report = new_report(resp, caller.now);
    let written = Written { resp, renames, fetched_at, only_pr };
    apply_from(tx, caller, &written, 0, None, &mut report)?;
    finish(tx, caller, resp, only_pr, only_pr.is_none(), &mut report)?;
    Ok(report)
}

/// A sync's report before it writes anything.
pub fn new_report(resp: &Response, now: Ts) -> SyncReport {
    SyncReport {
        at: now,
        skipped: false,
        repos: Vec::new(),
        prs_seen: 0,
        events: 0,
        open_own: 0,
        open_team: 0,
        awaiting_owner: 0,
        awaiting_team: 0,
        stale: 0,
        pr: None,
        merged_on_local_proof: None,
        errors: resp.errors.iter().map(|e| e.message.clone()).collect(),
        read: None,
    }
}

/// What a sync writes: the response, the renames read before it, when it was fetched, and the one PR it was for.
#[derive(Clone, Copy)]
pub struct Written<'a> {
    pub resp: &'a Response,
    pub renames: &'a Renames,
    pub fetched_at: Ts,
    pub only_pr: Option<&'a str>,
}

/// Writes the PRs of the response from the `from`th on, each whole, until all are written or `step` has passed.
/// Returns where the next write goes on, or None once every PR is written.
pub fn apply_from(
    tx: &mut dyn Tx,
    caller: &Ctx,
    w: &Written,
    from: usize,
    step: Option<Duration>,
    report: &mut SyncReport,
) -> Result<Option<usize>> {
    let Written { resp, renames, fetched_at, only_pr } = *w;
    let started = std::time::Instant::now();
    let _local = super::heads::local_only();
    let ctx = sync_ctx(tx, caller)?;
    let data = resp.data.as_ref().ok_or_else(|| Error::internal("gh graphql returned no data"))?;
    let ci_settle = ops::settings::duration(&*tx, ctx.cfg, super::snapshot::CI_SETTLE_KEY)?;
    let (blocked, manual, repo_ids) = (unlinked(tx)?, manual_links(tx)?, data.repo_ids());
    let known = Known { blocked, manual, repo_ids, renames, ci_settle, required: Required::load(&*tx)? };
    let prs = data.prs();
    for (i, (repo, node)) in prs.iter().enumerate().skip(from) {
        if !report.repos.iter().any(|r| r == repo) {
            report.repos.push(repo.to_string());
        }
        let synced = match sync_one(tx, &ctx, repo, node, fetched_at, &known, report)? {
            Some(snap) => SyncedPr { pr: snap.pr, own: snap.own },
            None => {
                let pr = tx.pr(&node.url)?.ok_or_else(|| Error::internal("a newer row vanished"))?;
                SyncedPr { own: pr.author_id.as_deref() == Some(ctx.cfg.me.id.as_str()), pr }
            }
        };
        if only_pr.is_some_and(|u| u == synced.pr.url) {
            report.pr = Some(synced);
        }
        if step.is_some_and(|s| started.elapsed() >= s) && i + 1 < prs.len() {
            return Ok(Some(i + 1));
        }
    }
    Ok(None)
}

/// A sync's last write, once its PRs are written: links stored PRs to items made since (`relink`), drops old gates,
/// settles the waits on the PRs read and counts the open PRs. With `only_pr`, the report carries that PR.
pub fn finish(
    tx: &mut dyn Tx,
    caller: &Ctx,
    resp: &Response,
    only_pr: Option<&str>,
    relink_all: bool,
    report: &mut SyncReport,
) -> Result<()> {
    let _local = super::heads::local_only();
    let ctx = sync_ctx(tx, caller)?;
    let data = resp.data.as_ref().ok_or_else(|| Error::internal("gh graphql returned no data"))?;
    let read: Vec<String> = data.prs().iter().map(|(_, node)| node.url.clone()).collect();
    report.repos.sort();
    if let Some(url) = only_pr
        && report.pr.is_none()
    {
        return Err(Error::not_found("PR", url));
    }
    if relink_all {
        let ci_settle = ops::settings::duration(&*tx, ctx.cfg, super::snapshot::CI_SETTLE_KEY)?;
        let renames = Renames::default();
        let (blocked, manual) = (unlinked(tx)?, manual_links(tx)?);
        let required = Required::load(&*tx)?;
        let known = Known { blocked, manual, repo_ids: data.repo_ids(), renames: &renames, ci_settle, required };
        relink(tx, &ctx, &known, report)?;
    }
    ops::merge::drop_old_gates(tx, &ctx)?;
    ops::wait::settle_synced(tx, &ctx, &read)?;
    if let Some(synced) = report.pr.as_ref().filter(|p| p.pr.state == PrState::Merged) {
        report.merged_on_local_proof = ops::local_proof::authorized(&*tx, &synced.pr)?;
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
    Ok(())
}

/// The sync's own context: it writes as the GitHub sync service, whoever runs it.
fn sync_ctx<'a>(tx: &mut dyn Tx, caller: &Ctx<'a>) -> Result<Ctx<'a>> {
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
    Ok(ctx)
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
    if old.as_ref().is_some_and(|o| o.detail.read_at.unwrap_or(o.synced_at) > fetched_at) {
        return Ok(None);
    }
    let self_logins = ctx.cfg.me.logins();
    let author_id = match &node.author {
        Some(a) => Some(ops::people::actor_for_login(
            tx,
            ctx.cfg,
            &a.login,
            a.typename == "Bot" || a.login.ends_with("[bot]"),
        )?),
        None => None,
    };
    let closing: Vec<String> = node
        .closing_issues_references
        .iter()
        .map(|i| super::issue_ref(&i.repository.name_with_owner, i.number))
        .collect();
    let keys = &ItemKeys::load(ctx.cfg, &*tx)?;
    let body_named = link::work_from_text(node.body.as_deref().unwrap_or_default(), keys, link::PR_KEYWORDS);
    let mut named = link::work_from_title(&node.title, keys);
    link::push_new(&mut named, body_named.clone());
    let mut works = link::existing_named(tx, keys, &node.head_ref_name, named, &closing)?;
    // A link made earlier (a late link, a title since edited) stays, if its author may link it.
    let before: Vec<String> = old.iter().flat_map(|o| o.work_id.iter().chain(&o.also_work)).cloned().collect();
    for w in &before {
        if !works.contains(w) {
            works.push(w.clone());
        }
    }
    works.retain(|w| !blocked.contains_key(&(node.url.clone(), w.clone())));
    let login = node.author.as_ref().map(|a| a.login.as_str());
    let issued = link::existing_named(tx, keys, "", Vec::new(), &closing)?;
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
    let who = Who { self_logins: &self_logins, author_id, work_id, stale_before: Some(ctx.now.minus(stale_days)) };
    let required = node.base_ref_name.as_deref().and_then(|b| known.required.checks(repo, b, fetched_at));
    let facts = CiFacts { settle: known.ci_settle, head_seen: head_seen(old.as_ref(), node, fetched_at), required };
    let mut snap = snapshot(repo, node, who, fetched_at, facts);
    snap.pr.detail.repo_id = known.repo_ids.get(repo).copied().or(old.as_ref().and_then(|o| o.detail.repo_id));
    let revisions = (snap.pr.head_sha.as_deref(), node.base_ref_oid.as_deref());
    if let (true, (Some(head), Some(base))) = (snap.pr.detail.renamed, revisions)
        && let Some(paths) = known.renames.previous(&snap.pr.url, head, base)
    {
        (snap.pr.detail.previous_files, snap.pr.detail.renamed) = (paths.to_vec(), false);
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
    ops::merge::settle(tx, ctx, &snap.pr.url)?;
    Ok(Some(snap))
}

/// When loom first saw `node`'s head replace another, where GitHub's own times can't date it: kept while the
/// head stays.
fn head_seen(old: Option<&Pr>, node: &PrNode, now: Ts) -> Option<Ts> {
    let old = old?;
    if old.head_sha == node.head_ref_oid {
        return old.detail.head_seen_at;
    }
    super::ci::needs_sighting(node, old.synced_at).then_some(now)
}

/// A PR is linked when it is first synced, and a closed or merged one is never fetched again, so a PR stored
/// before the item it names existed (an import after the first sync) is linked here once the item does.
fn relink(tx: &mut dyn Tx, ctx: &Ctx, known: &Known, report: &mut SyncReport) -> Result<()> {
    let (blocked, manual) = (&known.blocked, &known.manual);
    let keys = &ItemKeys::load(ctx.cfg, &*tx)?;
    for mut p in tx.prs(&PrQuery::default())? {
        let branch = p.branch.clone().unwrap_or_default();
        let mut named = link::work_from_title(p.title.as_deref().unwrap_or_default(), keys);
        link::push_new(&mut named, p.detail.named.clone());
        let found = link::existing_named(tx, keys, &branch, named, &p.detail.issues)?;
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
        let issued = link::existing_named(tx, keys, "", Vec::new(), &p.detail.issues)?;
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

/// Whether a PR's own words may link it to `work_id`: the owner's sessions write as the owner, so the
/// owner's logins may; anyone else only on an item they are accountable for or that names their login. Teammates
/// use ITEM numbers from other trackers, and a number match alone once put six of their PRs on unrelated items.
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

/// A PR whose title names the item and shares at least two words of its title links on its own: a number
/// alone once linked six unrelated PRs, a number with the same words is the item.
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

/// What a sync knows beside its response: the links people unlinked and made by hand, GitHub's id for each repo it
/// read, and the old paths of renames read before its transaction (`prefetch`).
pub struct Known<'a> {
    pub blocked: Unlinked,
    pub manual: Manual,
    pub repo_ids: BTreeMap<String, i64>,
    pub renames: &'a Renames,
    /// How long after GitHub first showed a head its CI may count as green.
    pub ci_settle: Duration,
    /// The base branches' required checks read over REST.
    pub required: Required,
}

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
                format!("{} wrote it and is not on {w}: proposed instead (ITEM-275)", login.unwrap_or("its author"));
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

/// The key a commit GitHub has on a PR head is recorded under (`commit.seen`), once per repo and commit: a PR wait
/// finds its pinned commit by it.
pub fn commit_seen_key(repo: &str, sha: &str) -> String {
    format!("{}:{repo}:{sha}", ty::COMMIT_SEEN)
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
                    .dedupe(commit_seen_key(&p.repo, &c.sha)),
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
                             "reason": run.reason, "e2e": e2e, "at": run.at}))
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
        // A person's unlink or "Not this item" holds; the sync's own takedown is only a proposal, so the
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
    let work = ops::need_work(tx, work_id)?;
    let work_id = work.id.as_str();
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
    let work = ops::need_work(tx, work_id)?;
    let work_id = work.id.as_str();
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

/// A PR the sync would have linked to an item but its author may not, until linked or dismissed.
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
    /// The PR's title, once the sync has read the PR.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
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
                        title: None,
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
    for link in &mut out {
        link.title = r.pr(&link.url)?.and_then(|p| p.title);
    }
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

#[cfg(test)]
mod tests {

    /// A teammate's PR "Domain Security cart add-on (ENG-425)" on the item "Domain Security cart add-on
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

    /// Review S71: a fork's PR lives on the fork, so the head a wait pins is read from the fork's branch; a fork
    /// GitHub no longer has reads as the PR's own repository.
    #[test]
    fn a_fetched_head_names_the_forks_repository() {
        let repos: serde_json::Value = serde_json::from_str(RESPONSE).unwrap();
        let mut node = repos["data"]["open"]["nodes"][0].clone();
        node.as_object_mut().unwrap().remove("repository");
        let head = |head_repo: serde_json::Value| {
            let mut pr = node.clone();
            pr["headRepository"] = head_repo;
            let r0 = json!({"nameWithOwner": "acme/acme-domains", "pullRequest": pr});
            let resp = serde_json::from_value(json!({"data": {"r0": r0}})).unwrap();
            let at = "2026-11-03T12:00:00Z".parse().unwrap();
            let url = "https://github.com/acme/acme-domains/pull/120".to_string();
            PrFetch { url, resp, renames: Renames::default(), required: Vec::new(), at }.head().unwrap()
        };
        let fork = head(json!({"nameWithOwner": "someone/acme-domains"}));
        assert_eq!(
            (fork.repo.as_str(), fork.branch.as_str(), fork.sha.as_str()),
            ("someone/acme-domains", "dnssec-ds-rollover", "aa11bb22")
        );
        assert_eq!(head(json!(null)).repo, "acme/acme-domains");
    }

    fn snaps() -> Vec<Snapshot> {
        let resp: Response = serde_json::from_str(RESPONSE).unwrap();
        let now: Ts = "2026-11-03T12:00:00Z".parse().unwrap();
        let mut out = Vec::new();
        let logins = vec!["owner-login".to_string()];
        for (repo, n) in resp.data.unwrap().prs() {
            let work = ItemKeys::new(["ITEM"]).from_branch(&n.head_ref_name);
            let stale_before = Some("2026-10-20T12:00:00Z".parse().unwrap());
            let who = Who { self_logins: &logins, author_id: None, work_id: work, stale_before };
            out.push(snapshot(repo, n, who, now, CiFacts { settle: Duration::from_secs(60), ..CiFacts::default() }));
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
        assert!(open.pr.detail.files.iter().any(|f| f.contains("payments")));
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
