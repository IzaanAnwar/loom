//! One whole GitHub sync, in three steps so the server can keep its database thread free while `gh` runs:
//! `plan` reads what to ask, `fetch` asks GitHub and the clones (no database), `apply` writes the rows, the
//! events and the sync's health in one transaction. A failed fetch is recorded, never silent.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{SyncReport, client, cmd, lineage, prod_tag, prs, required, sync, thread};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::input::EvidenceAdd;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::error::Result;
use crate::store::{PrMark, PrQuery, Reader, Tx, WorkQuery};

pub const HEALTH_KEY: &str = "sync.gh";
/// Set by hooks after a push, a PR create or a merge; the server syncs soon after.
pub const REQUESTED_KEY: &str = "sync.requested_at";

/// Search lags GitHub by seconds to a minute, so each sync looks back past the previous one.
pub const OVERLAP: Duration = Duration::from_secs(10 * 60);
/// How far back the first sync looks for merged and closed PRs.
pub const FIRST_LOOKBACK: Duration = Duration::from_secs(14 * 86_400);
/// Merged PRs whose deploys and tags are followed until their work is released.
const FOLLOW_MERGED: Duration = Duration::from_secs(14 * 86_400);
const FOLLOW_MAX: usize = 30;
const LINKED_MAX: usize = 40;
const TAGS_RECHECK: Duration = Duration::from_secs(10 * 60);

/// The sync's own record, shown on every panel that shows synced data.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncHealth {
    pub attempt_at: Option<Ts>,
    /// The last sync whose PR read succeeded: the age every GitHub panel shows.
    pub ok_at: Option<Ts>,
    pub full_at: Option<Ts>,
    /// The last failure, kept until a later sync succeeds.
    pub error: Option<String>,
    pub error_at: Option<Ts>,
    /// Parts of the last sync that failed while the rest succeeded (a repo, the lineage call, a clone).
    pub warnings: Vec<String>,
    /// When a hook last started a one-off sync (`claim_for_hook`).
    pub started_at: Option<Ts>,
    /// Each repo's last full PR read, by `owner/name`: where its next list of closed PRs starts.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub repos: BTreeMap<String, RepoSync>,
    /// Repos the last sync could not read in full; their next read starts from their own last full read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub partial: Vec<String>,
    /// When the full refresh under way began: it ends once every open PR was read in full since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_from: Option<Ts>,
    /// PRs GitHub could not read in full, by URL: each is tried again by number, later each time.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub unread: BTreeMap<String, UnreadPr>,
}

/// A PR GitHub could not read in full.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnreadPr {
    /// `owner/name`, as configured.
    pub repo: String,
    pub number: i64,
    pub tries: u32,
    pub retry_at: Ts,
    pub error: String,
}

/// One repo's last full PR read.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoSync {
    pub ok_at: Option<Ts>,
    /// Its open PRs' base branches and their tips then: a base that moves has its open PRs read again in full.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bases: BTreeMap<String, String>,
}

impl SyncHealth {
    pub fn read(r: &dyn Reader) -> Result<SyncHealth> {
        SyncHealth::read_at(r, HEALTH_KEY)
    }

    pub fn read_at(r: &dyn Reader, key: &str) -> Result<SyncHealth> {
        Ok(r.meta(key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
    }

    /// A success clears `error`, so an error still set is the latest outcome when it isn't older than the last
    /// success (equal under a fixed clock).
    pub fn failing(&self) -> bool {
        self.error.is_some() && self.error_at.is_some_and(|e| self.ok_at.is_none_or(|ok| e >= ok))
    }

    /// Whether a hook should start a sync: none ran or started within `interval`, or a hook's request is older than
    /// `loom serve` takes to pick one up and no sync started since.
    pub fn due(&self, now: Ts, interval: Duration, asked: Option<Ts>) -> bool {
        let last = self.attempt_at.max(self.started_at);
        let idle = last.is_none_or(|t| now.secs_since(t) >= interval.as_secs() as i64);
        let unserved = asked.is_some_and(|a| {
            last.is_none_or(|t| a > t) && now.secs_since(a) >= REQUEST_UNSERVED_AFTER.as_secs() as i64
        });
        idle || unserved
    }

    /// A warning with its cause and fix once the last success is `stale_after` old: a failing call says why, a
    /// started sync that never finished says so, and so does a sync nothing started. None before the first success.
    pub fn stalled(&self, now: Ts, stale_after: Duration) -> Option<String> {
        self.stalled_for(&GITHUB, now, stale_after)
    }

    /// `stalled` for any synced source. A source with `loud_at_once` warns from its first failing attempt, before
    /// any success too: a missing CLI or a signed-out one is not a passing blip.
    pub fn stalled_for(&self, feed: &Feed, now: Ts, stale_after: Duration) -> Option<String> {
        let retry = feed.retry;
        if feed.loud_at_once
            && self.failing()
            && let Some(e) = &self.error
        {
            let since = self.ok_at.map_or("never".to_string(), |t| format!("{} ago", minutes(now.secs_since(t))));
            return Some(format!(
                "{} sync failing: the last success was {since}, so {} may be stale. Cause: {}. Fix: {}.",
                feed.name,
                feed.stale_data,
                clip(e, 160),
                if e.contains("sign-in") { feed.sign_in.to_string() } else { format!("{retry} to retry now") }
            ));
        }
        let age = now.secs_since(self.ok_at?);
        if age < stale_after.as_secs() as i64 {
            return None;
        }
        let tried = self.attempt_at.max(self.started_at).map(|t| now.secs_since(t));
        // How long ago a hook started a sync that has not recorded a result yet.
        let unfinished = self.started_at.filter(|s| self.attempt_at.is_none_or(|a| a < *s)).map(|s| now.secs_since(s));
        let (cause, fix) = match (&self.error, unfinished) {
            (Some(e), _) if self.failing() && e.contains("sign-in") => {
                (format!("{} is not signed in to {}", feed.tool, feed.name), feed.sign_in.to_string())
            }
            (Some(e), _) if self.failing() && e.contains("no answer within") => (
                format!("a {} call hung and was stopped at its deadline", feed.tool),
                format!("check the network, then {retry}"),
            ),
            (Some(e), _) if self.failing() => (clip(e, 160), format!("{retry} to retry now")),
            (_, Some(s)) if s >= stale_after.as_secs() as i64 => (
                format!("the sync a hook started {} ago never finished (stuck, or stopped)", minutes(s)),
                format!("{retry} to see the error"),
            ),
            (_, Some(s)) => {
                (format!("a sync started {} ago is still running", minutes(s)), format!("wait a minute, or {retry}"))
            }
            _ if tried.is_none_or(|t| t >= stale_after.as_secs() as i64) => (
                format!("no sync has started for {}: {}", tried.map_or("ever".to_string(), minutes), feed.who_starts),
                format!("{retry} syncs once now"),
            ),
            _ => (feed.empty.to_string(), format!("{retry} to see the error")),
        };
        Some(format!(
            "{} sync stalled: the last success was {} ago, so {} may be stale. Cause: {cause}. Fix: {fix}.",
            feed.name,
            minutes(age),
            feed.stale_data
        ))
    }

    /// Records what the PR read reached: each repo read in full moves its watermark, the others are partial, each
    /// PR GitHub could not read is tried again later, and a read that stopped is the sync's error.
    fn note_read(&mut self, plan: &Plan, got: &prs::Got, at: Ts, now: Ts) {
        self.partial.clear();
        for (repo, outcome) in &got.repos {
            match &outcome.missed {
                None => {
                    self.repos.insert(repo.clone(), RepoSync { ok_at: Some(at), bases: outcome.bases.clone() });
                }
                Some(_) => self.partial.push(repo.clone()),
            }
        }
        let read: std::collections::BTreeSet<&str> =
            got.resp.data.iter().flat_map(|d| d.prs()).map(|(_, p)| p.url.as_str()).collect();
        let configured = |repo: &str| plan.prs.repos.iter().any(|r| r.repo.eq_ignore_ascii_case(repo));
        self.unread.retain(|url, u| !read.contains(url.as_str()) && configured(&u.repo));
        for u in &got.unread {
            let tries = self.unread.get(&u.url).map_or(0, |p| p.tries) + 1;
            let retry_at = at.plus(retry_after(tries));
            let pr = UnreadPr { repo: u.repo.clone(), number: u.number, tries, retry_at, error: u.error.clone() };
            self.unread.insert(u.url.clone(), pr);
        }
        if let Some(why) = &got.stats.stopped {
            self.error = Some(why.clone());
            self.error_at = Some(now);
        }
    }

    /// Records this attempt's outcome under `key`: a first failure emits `sync.failed` and a success after failures
    /// `sync.recovered`, once each, as `ctx`'s service actor.
    pub fn settle(mut self, tx: &mut dyn Tx, ctx: &Ctx, key: &str, was_failing: bool, ok: bool) -> Result<SyncHealth> {
        if ok {
            if was_failing {
                ops::emit(tx, ctx, ctx.event(ty::SYNC_RECOVERED).subject(key).data(json!({"error": self.error})))?;
            }
            self.error = None;
        } else if !was_failing {
            let ev = ctx.event(ty::SYNC_FAILED).subject(key).outcome("fail").data(json!({"error": self.error}));
            ops::emit(tx, ctx, ev)?;
        }
        tx.set_meta(key, &serde_json::to_string(&self)?)?;
        Ok(self)
    }
}

/// How a synced source names itself in a stall warning.
pub struct Feed {
    pub name: &'static str,
    pub tool: &'static str,
    /// The command that syncs it once, in backticks.
    pub retry: &'static str,
    pub sign_in: &'static str,
    /// What goes stale with it.
    pub stale_data: &'static str,
    /// What starts its syncs, for "no sync has started".
    pub who_starts: &'static str,
    /// Why syncs that ran read nothing.
    pub empty: &'static str,
    pub loud_at_once: bool,
}

pub const GITHUB: Feed = Feed {
    name: "GitHub",
    tool: "gh",
    retry: "`loom sync gh`",
    sign_in: "`gh auth status`, then `gh auth login`",
    stale_data: "PR heads, CI and reviews",
    who_starts: "a session's next tool call starts one, and so does loom serve",
    empty: "the last syncs read no PRs",
    loud_at_once: false,
};

/// `SyncHealth::stalled` against the `sync.stale_after` setting in force.
pub fn stale_warning(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Option<String>> {
    let after = ops::settings::duration(r, cfg, STALE_KEY)?;
    Ok(SyncHealth::read(r)?.stalled(now, after))
}

pub const STALE_KEY: &str = "sync.stale_after";

/// `loom serve` picks up a hook's request within seconds; one unserved this long has no serve to pick it up.
const REQUEST_UNSERVED_AFTER: Duration = Duration::from_secs(30);

/// Claims the next sync for the hook making this call, when one is due: with `[sync] hooks`, the sessions'
/// own tool calls keep the sync going without `loom serve`. The claim is written in the hook's transaction, so of the
/// hooks running at once only one starts a sync.
pub fn claim_for_hook(tx: &mut dyn Tx, ctx: &Ctx) -> Result<bool> {
    if !ctx.cfg.sync.hooks || ctx.cfg.gh.repos.is_empty() {
        return Ok(false);
    }
    let mut health = SyncHealth::read(&*tx)?;
    let asked = tx.meta(REQUESTED_KEY)?.and_then(|v| v.parse().ok());
    if !health.due(ctx.now, ctx.cfg.sync_interval()?, asked) {
        return Ok(false);
    }
    health.started_at = Some(ctx.now);
    tx.set_meta(HEALTH_KEY, &serde_json::to_string(&health)?)?;
    Ok(true)
}

fn clip(s: &str, n: usize) -> String {
    let one = s.lines().next().unwrap_or(s).trim();
    if one.chars().count() > n { format!("{}…", one.chars().take(n).collect::<String>()) } else { one.to_string() }
}

fn minutes(secs: i64) -> String {
    match secs.max(0) / 60 {
        m @ 0..60 => format!("{m}m"),
        m => format!("{}h{:02}m", m / 60, m % 60),
    }
}

/// What one sync asks for.
#[derive(Clone, Debug)]
pub struct Plan {
    pub full: bool,
    pub prs: prs::Ask,
    pub lineage: lineage::Ask,
    pub lineage_query: Option<String>,
    /// (owner/name, sha, clone dir) whose containing tags are read.
    pub tags: Vec<(String, String, PathBuf)>,
    /// One thread call per repo with linked issues or PRs whose activity is new.
    pub threads: Vec<thread::RepoAsk>,
    /// Per repo with a clone, the merges that still need a passing QA deploy (`undeployed_merges`): a passing
    /// deploy of a later commit that contains one deploys it too.
    pub undeployed: Vec<Undeployed>,
    /// Which runs deploy QA, for `contained`.
    pub deploy: crate::config::DeployConfig,
    /// The keys whose new prod tags are recorded once their deploy passed.
    pub prod_tags: Vec<prod_tag::Watch>,
    /// The deadline of each `gh` call.
    pub gh_timeout: Duration,
    /// Where the clones are, and whose open PRs open gates, for `sync::prefetch` before the transaction.
    pub clones: super::GhConfig,
    pub self_logins: Vec<String>,
    /// The base branches' required checks read over REST so far, so `fetch` asks only for missing or stale ones.
    pub required: required::Required,
}

#[derive(Clone, Debug)]
pub struct Undeployed {
    pub repo: String,
    /// The `[gh.repos]` key.
    pub key: Option<String>,
    pub dir: PathBuf,
    pub merges: Vec<Merge>,
}

#[derive(Clone, Debug)]
pub struct Merge {
    pub sha: String,
    pub base: Option<String>,
}

pub fn plan(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Plan> {
    let health = SyncHealth::read(r)?;
    let full_every = cfg.sync_full_every()?;
    let full = health.full_at.is_none_or(|t| now.secs_since(t) >= full_every.as_secs() as i64);
    let prs = prs_ask(r, cfg, &health, now, full)?;

    let people = cfg.people().iter().filter_map(|p| p.gh_login.clone()).collect();
    let mut linked: Vec<String> = r.issue_links(None)?.into_iter().map(|l| l.reference).collect();
    let open = r.works(&WorkQuery {
        states: vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview],
        ..Default::default()
    })?;
    linked.extend(open.iter().filter(|w| w.ext_source == Some(ExtSource::Github)).filter_map(|w| w.ext_ref.clone()));
    linked.sort();
    linked.dedup();
    linked.truncate(LINKED_MAX);

    let clone_of = |name: &str| cfg.gh.clone_dir(name).ok().filter(|d| d.join(".git").exists());
    let mut commits = Vec::new();
    let mut tags = Vec::new();
    for p in followed(r, now)? {
        let Some(sha) = p.merge_sha.clone() else { continue };
        let done = r.deploys(&p.repo, &sha)?;
        if full || done.is_empty() || done.iter().any(|d| d.status != "completed") {
            commits.push((p.repo.clone(), sha.clone()));
        }
        let stale =
            r.commit_tags(&p.repo, &sha)?.is_none_or(|t| now.secs_since(t.checked_at) >= TAGS_RECHECK.as_secs() as i64);
        if stale && let Some(dir) = clone_of(p.repo.rsplit('/').next().unwrap_or(&p.repo)) {
            tags.push((p.repo.clone(), sha, dir));
        }
    }
    // Every sync re-reads the runs of each undeployed merge and of its base branch since it merged, so a run
    // that an older loom (or config) didn't count is counted now.
    let mut undeployed: Vec<Undeployed> = Vec::new();
    let mut branches: Vec<lineage::BranchAsk> = Vec::new();
    for p in undeployed_merges(r, cfg, now)? {
        let (Some(sha), Some(merged_at)) = (p.merge_sha.clone(), p.merged_at) else { continue };
        if !commits.iter().any(|(repo, s)| *repo == p.repo && *s == sha) {
            commits.push((p.repo.clone(), sha.clone()));
        }
        let name = p.repo.rsplit('/').next().unwrap_or(&p.repo);
        let Some(dir) = clone_of(name) else { continue };
        if let Some(base) = &p.base {
            match branches.iter_mut().find(|b| b.repo == p.repo && b.branch == *base) {
                Some(b) => b.since = b.since.min(merged_at),
                None => {
                    branches.push(lineage::BranchAsk { repo: p.repo.clone(), branch: base.clone(), since: merged_at })
                }
            }
        }
        let merge = Merge { sha, base: p.base.clone() };
        match undeployed.iter_mut().find(|u| u.repo == p.repo) {
            Some(u) => u.merges.push(merge),
            None => undeployed.push(Undeployed {
                repo: p.repo.clone(),
                key: cfg.gh.resolve(&p.repo).map(|(k, _)| k),
                dir,
                merges: vec![merge],
            }),
        }
    }
    // The branches PRs merge into, for the commits pushed to them directly (the feed); since the last sync.
    let pushed_since = health.ok_at.map(|t| t.minus(OVERLAP)).unwrap_or_else(|| now.minus(OVERLAP));
    for p in r.prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })? {
        let (Some(base), Some(merged)) = (p.base.clone(), p.merged_at) else { continue };
        if now.secs_since(merged) > FOLLOW_MERGED.as_secs() as i64 {
            continue;
        }
        if !branches.iter().any(|b| b.repo == p.repo && b.branch == base) {
            branches.push(lineage::BranchAsk { repo: p.repo.clone(), branch: base, since: pushed_since });
        }
    }
    let since = if full { None } else { health.ok_at.map(|t| t.minus(OVERLAP)) };
    let jobs = cfg.deploy.jobs();
    let prod_tags = prod_tag::watches(r, cfg)?;
    let mut tags_asked = prod_tag::asks(&prod_tags);
    for repo in &undeployed {
        if let Some(globs) = repo.key.as_ref().and_then(|key| cfg.deploy.qa_tags.get(key)) {
            for glob in globs {
                let family = glob.split('*').next().unwrap_or_default().to_string();
                let ask = lineage::TagAsk { repo: repo.repo.clone(), family, after: None };
                if !tags_asked.contains(&ask) {
                    tags_asked.push(ask);
                }
            }
        }
    }
    let lineage = lineage::Ask { people, since, linked, commits, all_issues: true, branches, jobs, tags: tags_asked };
    let lineage_query = lineage::query(&cfg.gh, &lineage)?;
    let threads = thread_asks(r, now, full)?;
    let gh_timeout = cmd::timeout(r, cfg);
    Ok(Plan {
        full,
        prs,
        lineage,
        lineage_query,
        tags,
        threads,
        undeployed,
        deploy: cfg.deploy.clone(),
        prod_tags,
        gh_timeout,
        clones: cfg.gh.clone(),
        self_logins: cfg.me.logins(),
        required: required::Required::load(r)?,
    })
}

/// The PR read's ask: each configured repo with its own `done_since`, and the stored PRs to compare with.
fn prs_ask(r: &dyn Reader, cfg: &Config, health: &SyncHealth, now: Ts, full: bool) -> Result<prs::Ask> {
    if cfg.gh.repos.is_empty() {
        return Err(crate::error::Error::usage(client::NOT_SET_UP));
    }
    let marks = r.pr_marks()?;
    let mut repos = Vec::new();
    for repo in cfg.gh.full_repos()? {
        let last = health.repos.get(&repo);
        let done_since = last.and_then(|l| l.ok_at).map_or_else(|| now.minus(FIRST_LOOKBACK), |t| t.minus(OVERLAP));
        let open_here = marks
            .iter()
            .filter(|p| p.repo.eq_ignore_ascii_case(&repo) && matches!(p.state, PrState::Open | PrState::Draft));
        let bases = open_here
            .filter_map(|p| p.base.clone())
            .map(|b| {
                let tip = last.and_then(|l| l.bases.get(&b)).cloned();
                (b, tip)
            })
            .collect();
        repos.push(prs::RepoAsk { repo, done_since, bases });
    }
    let (due, waiting): (Vec<_>, Vec<_>) = health.unread.iter().partition(|(_, u)| u.retry_at <= now);
    let retry = due
        .into_iter()
        .map(|(url, u)| prs::Retry { url: url.clone(), repo: u.repo.clone(), number: u.number })
        .collect();
    Ok(prs::Ask {
        repos,
        known: marks.iter().map(|p| (p.url.clone(), known(p, now))).collect(),
        refresh_before: full.then(|| health.refresh_from.unwrap_or(now)),
        watched: ops::wait::pr_targets(r)?.into_iter().collect(),
        retry,
        backoff: waiting.into_iter().map(|(url, _)| url.clone()).collect(),
    })
}

/// An open PR's CI or mergeability is still settling: CI pending within a day of its last check activity, no CI yet
/// or a failed one within an hour of it, or mergeability GitHub had not worked out within a day. A PR with no checks
/// yet counts from its last update.
const SETTLING_PENDING: Duration = Duration::from_secs(86_400);
const SETTLING_QUIET: Duration = Duration::from_secs(3_600);

fn known(p: &PrMark, now: Ts) -> prs::Known {
    let activity = p.checks_at.or(p.updated_at).or(p.opened_at).unwrap_or(p.synced_at);
    let within = |d: Duration| now.secs_since(activity) < d.as_secs() as i64;
    let open = matches!(p.state, PrState::Open | PrState::Draft);
    let unknown_merge = p.mergeable.as_deref().is_none_or(|m| m.eq_ignore_ascii_case("unknown"));
    let ci_settling = match p.ci {
        CiState::Pending => within(SETTLING_PENDING),
        CiState::None | CiState::Failure => within(SETTLING_QUIET),
        CiState::Success => false,
    };
    let settling = open && (ci_settling || unknown_merge && within(SETTLING_PENDING));
    prs::Known {
        state: p.state,
        head: p.head_sha.clone(),
        updated_at: p.updated_at,
        base: p.base.clone(),
        settling,
        read_at: p.read_at,
    }
}

/// When a PR GitHub could not read is tried again: ten minutes after the first failure, doubling to six hours.
pub fn retry_after(tries: u32) -> Duration {
    let first = 600u64;
    Duration::from_secs(first.saturating_mul(1 << tries.saturating_sub(1).min(16)).min(6 * 3_600))
}

/// Of the newest `FOLLOW_MAX` merged PRs on work in the last `FOLLOW_MERGED`, released or not, those that must
/// reach QA and have no passing qa_deploy for their merge commit yet.
fn undeployed_merges(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Vec<Pr>> {
    let after = now.minus(FOLLOW_MERGED);
    let mut prs: Vec<Pr> = r
        .prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?
        .into_iter()
        .filter(|p| p.work_id.is_some() && p.merged_at.is_some_and(|m| m >= after))
        .collect();
    prs.sort_by_key(|p| std::cmp::Reverse(p.merged_at));
    let mut out = Vec::new();
    // The newest that still miss a deploy, not the newest of all: an item linked late to an older merge is
    // followed too.
    for p in prs {
        if out.len() >= FOLLOW_MAX {
            break;
        }
        let Some(sha) = &p.merge_sha else { continue };
        if !ops::evidence::needs_qa_deploy(cfg, &p) {
            continue;
        }
        let mut missing = false;
        for work in p.work_id.iter().chain(&p.also_work) {
            missing |= !ops::evidence::has_qa_deploy(&r.evidence(work)?, sha);
        }
        if missing {
            out.push(p);
        }
    }
    Ok(out)
}

type Dated = Vec<(Option<Ts>, thread::Item)>;

/// Closed and merged PRs keep their thread followed this long after their last activity.
const THREAD_FOLLOW: Duration = Duration::from_secs(30 * 86_400);

/// The issues linked to work and the PRs on work whose GitHub activity is newer than the last thread sync, or
/// whose thread was never read (all of them on a full sync), grouped by repo, newest first, at most `thread::ITEMS_PER_REPO` each.
fn thread_asks(r: &dyn Reader, now: Ts, full: bool) -> Result<Vec<thread::RepoAsk>> {
    let since: Option<Ts> = if full {
        None
    } else {
        r.meta(thread::SYNCED_KEY)?.and_then(|v| v.parse().ok()).map(|t: Ts| t.minus(OVERLAP))
    };
    let seen: std::collections::BTreeSet<String> = r.thread_parents()?.into_iter().collect();
    let fresh = |parent: &str, at: Option<Ts>| match (since, at) {
        (Some(s), Some(at)) => at >= s || !seen.contains(parent),
        _ => true,
    };
    let mut repos: std::collections::BTreeMap<String, (Dated, Dated)> = Default::default();

    let mut issues: Vec<(String, String)> =
        r.issue_links(None)?.into_iter().map(|l| (l.reference, l.work_id)).collect();
    for i in r.issues(&Default::default())? {
        if let Some(w) = i.work_id {
            issues.push((i.reference, w));
        }
    }
    let open = r.works(&WorkQuery {
        states: vec![WorkState::Backlog, WorkState::Todo, WorkState::InProgress, WorkState::InReview],
        ..Default::default()
    })?;
    issues.extend(
        open.into_iter()
            .filter(|w| w.ext_source == Some(ExtSource::Github))
            .filter_map(|w| w.ext_ref.map(|e| (e, w.id))),
    );
    issues.sort();
    issues.dedup_by(|a, b| a.0 == b.0);
    for (reference, work_id) in issues {
        let Some((repo, n)) = reference.split_once('#') else { continue };
        let Ok(number) = n.parse::<i64>() else { continue };
        let at = r.issue(&reference)?.map(|i| i.updated_at);
        if fresh(&reference, at) {
            let item = thread::Item { number, work_id, parent: reference.clone() };
            repos.entry(repo.to_string()).or_default().0.push((at, item));
        }
    }

    let cutoff = now.minus(THREAD_FOLLOW);
    for p in r.prs(&PrQuery::default())? {
        let Some(work_id) = p.work_id.clone() else { continue };
        let at = p.detail.updated_at.or(p.merged_at).or(p.opened_at);
        let active = matches!(p.state, PrState::Open | PrState::Draft) || at.is_none_or(|t| t >= cutoff);
        if active && fresh(&p.url, p.detail.updated_at) {
            let item = thread::Item { number: p.number, work_id, parent: p.url.clone() };
            repos.entry(p.repo.clone()).or_default().1.push((at, item));
        }
    }

    let newest = |v: &mut Dated| {
        v.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        v.drain(..).map(|(_, i)| i).collect::<Vec<_>>()
    };
    let mut out = Vec::new();
    for (repo, (mut issues, mut prs)) in repos {
        let Some((owner, name)) = repo.split_once('/') else { continue };
        let mut prs = newest(&mut prs);
        prs.truncate(thread::ITEMS_PER_REPO);
        let mut issues = newest(&mut issues);
        issues.truncate(thread::ITEMS_PER_REPO - prs.len().min(thread::ITEMS_PER_REPO / 2));
        let ask = thread::RepoAsk { owner: owner.into(), name: name.into(), issues, prs };
        if thread::query(&ask).is_some() {
            out.push(ask);
        }
    }
    Ok(out)
}

/// Merged PRs on work items not yet released, newest first.
fn followed(r: &dyn Reader, now: Ts) -> Result<Vec<Pr>> {
    let after = now.minus(FOLLOW_MERGED);
    let mut prs: Vec<Pr> = r
        .prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?
        .into_iter()
        .filter(|p| p.work_id.is_some() && p.merged_at.is_some_and(|m| m >= after))
        .collect();
    let mut keep = Vec::new();
    for p in prs.drain(..) {
        let released = match &p.work_id {
            Some(w) => r.work(w)?.is_some_and(|w| w.released_in.is_some()),
            None => true,
        };
        if !released {
            keep.push(p);
        }
    }
    keep.sort_by_key(|p| std::cmp::Reverse(p.merged_at));
    keep.truncate(FOLLOW_MAX);
    Ok(keep)
}

/// What GitHub and the clones answered. Errors are kept as text: they are recorded, not raised.
pub struct Fetched {
    pub at: Ts,
    /// Err when the read stopped before any repo was listed.
    pub prs: std::result::Result<prs::Got, String>,
    /// The old paths of the renames in `prs`, read before the write (`sync::prefetch`).
    pub renames: super::renames::Renames,
    pub lineage: Option<std::result::Result<lineage::Response, String>>,
    pub tags: Vec<(String, String, std::result::Result<Vec<String>, String>)>,
    pub threads: Vec<(thread::RepoAsk, std::result::Result<thread::Response, String>)>,
    /// (owner/name, sha with a passing run, the plan's undeployed merges it contains).
    pub contained: Vec<(String, String, std::result::Result<Vec<String>, String>)>,
    /// Each new prod tag whose deploy passed (`key=tag`), and the range read for it.
    pub releases: Vec<(String, std::result::Result<prod_tag::Detected, String>)>,
    /// The base branches' required checks newly read over REST, for the open PRs whose rule GraphQL hides.
    pub required: Vec<(required::Branch, required::Read)>,
}

pub fn fetch(plan: &Plan, at: Ts) -> Fetched {
    let t = plan.gh_timeout;
    let got = prs::read(&plan.prs, &mut |q| super::host::graphql(q, t));
    let prs = match got.stats.stopped.clone() {
        Some(why) if got.stats.listed == 0 => Err(why),
        _ => Ok(got),
    };
    let renames = match &prs {
        Ok(got) => sync::prefetch(&plan.clones, &plan.self_logins, &got.resp, at),
        Err(_) => Default::default(),
    };
    let required = match &prs {
        Ok(got) => required::read(&required::wanted(&got.resp, &plan.required, at), at, t),
        Err(_) => Vec::new(),
    };
    let lineage = plan.lineage_query.as_deref().map(|q| lineage::run(q, t).map_err(|e| e.message));
    let tags = plan
        .tags
        .iter()
        .map(|(repo, sha, dir)| (repo.clone(), sha.clone(), lineage::tags_containing(dir, sha).map_err(|e| e.message)))
        .collect();
    let threads = plan
        .threads
        .iter()
        .filter_map(|a| thread::query(a).map(|q| (a.clone(), thread::run(&q, t).map_err(|e| e.message))))
        .collect();
    let more = |q: &str| lineage::run(q, t).map_err(|e| e.message);
    let (contained, releases) = match &lineage {
        Some(Ok(resp)) => (contained(plan, resp, at), prod_releases(plan, resp, at, &more)),
        _ => (Vec::new(), Vec::new()),
    };
    Fetched { at, prs, renames, lineage, tags, threads, contained, releases, required }
}

/// Pages read past the first for one prod tag ask, at most.
pub const MORE_TAG_PAGES: usize = 4;

/// The new prod tags whose deploy passed, with the range each ships (read from the clone). A prod tag ask whose
/// page held fewer than `TAGS_PER_FAMILY` tags that could be new, and reached no recorded tag, reads its next page
/// with `more` (a lineage call), so newer QA tags or pre-releases sharing the prefix cannot hide a prod tag. When a
/// next page cannot be read, the watches that ask served record nothing this sync (an older prod tag may sit on it,
/// and a range read without it would hide it for good): a warning, and the next sync asks again. Running out of
/// pages before a recorded tag is a warning.
pub fn prod_releases(
    plan: &Plan,
    resp: &lineage::Response,
    at: Ts,
    more: &dyn Fn(&str) -> std::result::Result<lineage::Response, String>,
) -> Vec<(String, std::result::Result<prod_tag::Detected, String>)> {
    let mut tags = lineage::parse(resp, &plan.lineage, at).tags;
    let mut out = Vec::new();
    let prod = prod_tag::asks(&plan.prod_tags);
    // (the ask, the next page's cursor, the tags seen so far that could be new)
    let mut open: Vec<(lineage::TagAsk, String, usize)> = Vec::new();
    // The asks whose next page could not be read.
    let mut failed: Vec<lineage::TagAsk> = Vec::new();
    let label = |a: &lineage::TagAsk| format!("{} {}* past its first page", a.repo, a.family);
    let follow = |ask: &lineage::TagAsk, page: &lineage::TagPage, seen: usize, open: &mut Vec<_>| {
        let (new, reached) = prod_tag::page_seen(&plan.prod_tags, &ask.repo, &page.names, &plan.deploy);
        let seen = seen + new;
        if let Some(next) = page.next.clone().filter(|_| !reached && seen < lineage::TAGS_PER_FAMILY as usize) {
            open.push((lineage::TagAsk { after: None, ..ask.clone() }, next, seen));
        }
    };
    for page in lineage::tag_pages(resp, &plan.lineage) {
        let ask = &plan.lineage.tags[page.ask];
        if prod.contains(ask) {
            follow(ask, &page, 0, &mut open);
        }
    }
    for _ in 0..MORE_TAG_PAGES {
        if open.is_empty() {
            break;
        }
        let asking = std::mem::take(&mut open);
        let ask = lineage::Ask {
            tags: asking.iter().map(|(a, c, _)| lineage::TagAsk { after: Some(c.clone()), ..a.clone() }).collect(),
            jobs: plan.lineage.jobs.clone(),
            ..Default::default()
        };
        let answer = match lineage::query(&plan.clones, &ask) {
            Ok(Some(q)) => more(&q),
            Ok(None) => Err("no page of its tags could be asked for".to_string()),
            Err(e) => Err(e.message),
        };
        let resp = match answer {
            Ok(resp) => resp,
            Err(e) => {
                out.extend(asking.iter().map(|(a, _, _)| (label(a), Err(format!("{e}; nothing recorded for it until a sync reads it")))));
                failed.extend(asking.into_iter().map(|(a, _, _)| a));
                break;
            }
        };
        for row in lineage::parse(&resp, &ask, at).tags {
            if !tags.iter().any(|t| t.repo == row.repo && t.name == row.name) {
                tags.push(row);
            }
        }
        let pages = lineage::tag_pages(&resp, &ask);
        for (i, (a, _, _)) in asking.iter().enumerate().filter(|(i, _)| !pages.iter().any(|p| p.ask == *i)) {
            let why = resp.errors.first().map_or("no page of its tags came back", |e| e.message.as_str());
            out.push((label(a), Err(format!("{why}; nothing recorded for it until a sync reads it"))));
            failed.push(asking[i].0.clone());
        }
        for page in pages {
            let (a, _, seen) = &asking[page.ask];
            follow(a, &page, *seen, &mut open);
        }
    }
    for (a, _, _) in &open {
        let why = format!(
            "read {MORE_TAG_PAGES} more pages of tags without reaching a recorded release's tag; older prod tags were \
             not looked at (`release record` records one by hand)"
        );
        out.push((label(a), Err(why)));
    }
    let served = |w: &prod_tag::Watch| prod_tag::asks(std::slice::from_ref(w)).iter().any(|a| failed.contains(a));
    let watches = plan.prod_tags.iter().filter(|w| !served(w));
    out.extend(watches.flat_map(|w| prod_tag::ranges(w, &prod_tag::deployed(w, &tags, &plan.deploy))));
    out
}

/// For each commit read (merge commits, then branch commits newest first) with a passing run that deploys QA for
/// one of its repo's undeployed merges, which of those merges it contains. A merge found in one commit isn't
/// looked for in the next.
pub fn contained(
    plan: &Plan,
    resp: &lineage::Response,
    at: Ts,
) -> Vec<(String, String, std::result::Result<Vec<String>, String>)> {
    let rows = lineage::parse(resp, &plan.lineage, at);
    let mut left: Vec<(&Undeployed, Vec<&Merge>)> =
        plan.undeployed.iter().map(|u| (u, u.merges.iter().collect())).collect();
    let mut out = Vec::new();
    let commits = rows.deploys.iter().chain(&rows.heads).map(|((repo, sha), runs)| (repo, sha, runs.as_slice()));
    let is_asked_qa_tag = |repo: &str, name: &str| {
        plan.undeployed.iter().find(|candidate| candidate.repo == repo)
            .is_some_and(|candidate| qa_tag_matches(&plan.deploy, candidate.key.as_deref(), name))
    };
    for (repo, sha, runs, tag) in commits.map(|(repo, sha, runs)| (repo, sha, runs, None)).chain(
        rows.tags.iter().filter(|tag| is_asked_qa_tag(&tag.repo, &tag.name))
            .map(|tag| (&tag.repo, &tag.sha, tag.runs.as_slice(), Some(tag.name.as_str())))
    ) {
        let Some((u, merges)) = left.iter_mut().find(|(u, _)| u.repo == *repo) else { continue };
        let deploys = |m: &Merge| {
            runs.iter().any(|d| {
                d.passed()
                    && tag.is_none_or(|name| d.branch.as_deref() == Some(name))
                    && plan.deploy.deploys_qa_for(u.key.as_deref(), &d.workflow, d.branch.as_deref(), m.base.as_deref())
            })
        };
        let asked: Vec<&str> = merges.iter().filter(|m| m.sha != *sha && deploys(m)).map(|m| m.sha.as_str()).collect();
        if asked.is_empty() {
            continue;
        }
        let found = lineage::merges_contained(&u.dir, sha, &asked).map_err(|e| e.message);
        if let Ok(found) = &found {
            merges.retain(|m| !found.contains(&m.sha));
        }
        out.push((repo.clone(), sha.clone(), found));
    }
    out
}

fn qa_tag_matches(deploy: &crate::config::DeployConfig, key: Option<&str>, tag: &str) -> bool {
    key.and_then(|key| deploy.qa_tags.get(key))
        .is_some_and(|globs| globs.iter().any(|glob| super::glob::glob_match(glob, tag)))
}

/// `sync gh --json` for a whole sync.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SyncAll {
    /// None when the PR read failed (see `health.error`).
    pub prs: Option<SyncReport>,
    pub full: bool,
    pub issues: u32,
    pub deploys: u32,
    pub tags: u32,
    /// GitHub comments, reviews and commits this sync stored.
    #[serde(default)]
    pub thread: u32,
    /// qa_deploy evidence this sync recorded, by evidence id.
    pub qa_deploys: Vec<String>,
    /// Releases this sync recorded from prod tags whose deploy passed.
    #[serde(default)]
    pub releases: Vec<String>,
    pub health: SyncHealth,
}

/// Writes a fetched sync in one transaction.
pub fn apply(tx: &mut dyn Tx, caller: &Ctx, plan: &Plan, f: Fetched) -> Result<SyncAll> {
    let mut report = begin(tx, caller, &f)?;
    if let (Ok(got), Some(report)) = (&f.prs, report.as_mut()) {
        let written = sync::Written { resp: &got.resp, renames: &f.renames, fetched_at: f.at, only_pr: None };
        sync::apply_from(tx, caller, &written, 0, None, report)?;
    }
    finish(tx, caller, plan, f, report)
}

/// One write of a sync: `write` runs it in a transaction of its own.
pub type Step<'a> = &'a mut dyn FnMut(&mut dyn Tx, &Ctx) -> Result<()>;

/// Writes a fetched sync in steps, each its own transaction through `write`: the PRs a `sync::STEP` at a time,
/// then the rest. A sync of hundreds of PRs never holds the write lock for all of them at once, and each PR is
/// written whole, so a sync that stops part way leaves every PR as one sync or the other wrote it.
pub fn apply_steps(write: &mut dyn FnMut(Step) -> Result<()>, plan: &Plan, f: Fetched) -> Result<SyncAll> {
    apply_steps_every(write, plan, f, sync::STEP)
}

/// `apply_steps` with each PR write ending once `step` has passed.
pub fn apply_steps_every(
    write: &mut dyn FnMut(Step) -> Result<()>,
    plan: &Plan,
    f: Fetched,
    step: Duration,
) -> Result<SyncAll> {
    let mut report = None;
    write(&mut |tx, ctx| {
        report = begin(tx, ctx, &f)?;
        Ok(())
    })?;
    if let (Ok(got), Some(report)) = (&f.prs, report.as_mut()) {
        let written = sync::Written { resp: &got.resp, renames: &f.renames, fetched_at: f.at, only_pr: None };
        let mut next = Some(0);
        while let Some(from) = next {
            write(&mut |tx, ctx| {
                next = sync::apply_from(tx, ctx, &written, from, Some(step), report)?;
                Ok(())
            })?;
        }
    }
    let (mut f, mut out) = (Some(f), None);
    write(&mut |tx, ctx| {
        let f = f.take().ok_or_else(|| crate::error::Error::internal("the sync's last write ran twice"))?;
        out = Some(finish(tx, ctx, plan, f, report.take())?);
        Ok(())
    })?;
    out.ok_or_else(|| crate::error::Error::internal("the sync's last write did not run"))
}

/// The sync's first write: the people the config names, and the required checks read over REST. The PRs' report
/// to come, when the PR read went through.
fn begin(tx: &mut dyn Tx, caller: &Ctx, f: &Fetched) -> Result<Option<SyncReport>> {
    ops::people::reconcile(tx, caller.cfg)?;
    let Ok(got) = &f.prs else { return Ok(None) };
    required::Required::load(&*tx)?.store(tx, &f.required, f.at)?;
    Ok(Some(sync::new_report(&got.resp, caller.now)))
}

/// The sync's last write, once its PRs are written: the PRs listed unchanged, lineage, deploys, tags, threads and
/// the sync's health.
fn finish(tx: &mut dyn Tx, caller: &Ctx, plan: &Plan, f: Fetched, report: Option<SyncReport>) -> Result<SyncAll> {
    // The clones are only read under the write lock; `fetch` brought in what they need.
    let _local = super::heads::local_only();
    let mut health = SyncHealth::read(&*tx)?;
    let was_failing = health.failing();
    health.attempt_at = Some(caller.now);
    health.warnings.clear();
    let mut out = SyncAll {
        prs: None,
        full: plan.full,
        issues: 0,
        deploys: 0,
        tags: 0,
        thread: 0,
        qa_deploys: Vec::new(),
        releases: Vec::new(),
        health: SyncHealth::default(),
    };

    // A full sync counts as done once every open PR it listed was refreshed; until then each sync is full again.
    let refreshed = matches!(&f.prs, Ok(got) if got.refreshed);
    match (&f.prs, report) {
        (Ok(got), Some(mut report)) => {
            sync::finish(tx, caller, &got.resp, None, true, &mut report)?;
            sync::confirm(tx, caller, &got.unchanged, f.at)?;
            report.errors.extend(got.errors.iter().cloned());
            report.read = Some(got.stats.clone());
            health.warnings.extend(report.errors.iter().map(|e| format!("GitHub: {e}")));
            health.warnings.extend(got.stats.notes.iter().map(|n| format!("GitHub: {n}")));
            health.note_read(plan, got, f.at, caller.now);
            out.prs = Some(report);
        }
        (Err(e), _) => {
            health.error = Some(e.clone());
            health.error_at = Some(caller.now);
        }
        (Ok(_), None) => return Err(crate::error::Error::internal("the sync's PRs were never written")),
    }
    let ctx = sync_ctx(tx, caller)?;
    match &f.lineage {
        Some(Ok(resp)) => {
            health.warnings.extend(resp.errors.iter().map(|e| format!("GitHub lineage: {}", e.message)));
            let rows = lineage::parse(resp, &plan.lineage, f.at);
            for mut issue in rows.issues {
                issue.work_id = issue_work(&*tx, &issue)?;
                tx.upsert_issue(&issue)?;
                out.issues += 1;
            }
            let contained = |repo: &str, sha: &str| {
                f.contained
                    .iter()
                    .filter(|(r, s, _)| r == repo && s == sha)
                    .filter_map(|(_, _, found)| found.as_ref().ok())
                    .flatten()
                    .cloned()
                    .collect::<Vec<_>>()
            };
            for ((repo, sha), runs) in rows.deploys {
                for d in runs {
                    let finished = d.status == "completed";
                    let failed_before = ops::flake::failed_run(&*tx, &d)?;
                    tx.upsert_deploy(&d)?;
                    out.deploys += 1;
                    if let Some(failed) = failed_before.filter(|_| d.passed()) {
                        ops::flake::rerun_passed(tx, &ctx, &d, &failed)?;
                    }
                    if finished {
                        out.qa_deploys.extend(record_deploy(tx, &ctx, &repo, &sha, &d)?);
                        out.qa_deploys.extend(record_contained(tx, &ctx, &repo, &sha, &d, &contained(&repo, &sha))?);
                    }
                }
            }
            for c in &rows.direct {
                ops::emit(tx, &ctx, direct_commit(&ctx, c))?;
            }
            // A QA tag can deploy a commit outside the histories of the base branches we queried.
            for tag in rows.tags {
                let key = ctx.cfg.gh.resolve(&tag.repo).map(|(k, _)| k);
                let is_qa = qa_tag_matches(&ctx.cfg.deploy, key.as_deref(), &tag.name);
                for d in tag.runs.iter().filter(|d| is_qa && d.passed() && d.branch.as_deref() == Some(tag.name.as_str())) {
                    if !ctx.cfg.deploy.is_qa_deploy(key.as_deref(), &d.workflow) {
                        continue;
                    }
                    out.qa_deploys.extend(record_deploy(tx, &ctx, &tag.repo, &tag.sha, d)?);
                    out.qa_deploys.extend(record_contained(tx, &ctx, &tag.repo, &tag.sha, d, &contained(&tag.repo, &tag.sha))?);
                }
            }
            // Branch commits only credit the merges they contain; their runs aren't stored or announced.
            for ((repo, sha), runs) in rows.heads {
                for d in runs.iter().filter(|d| d.passed()) {
                    out.qa_deploys.extend(record_contained(tx, &ctx, &repo, &sha, d, &contained(&repo, &sha))?);
                }
            }
        }
        Some(Err(e)) => health.warnings.push(format!("GitHub lineage: {e}")),
        None => {}
    }
    for (repo, sha, found) in &f.contained {
        if let Err(e) = found {
            health.warnings.push(format!("merges in {repo}@{}: {e}", &sha[..sha.len().min(7)]));
        }
    }
    for (tag, found) in f.releases {
        match found {
            Ok(d) => match prod_tag::record(tx, &ctx, d) {
                Ok(rec) => out.releases.extend(rec.map(|r| r.release.id)),
                Err(e) => health.warnings.push(format!("prod tag {tag}: {}", e.message)),
            },
            Err(e) => health.warnings.push(format!("prod tag {tag}: {e}")),
        }
    }
    for (repo, sha, tags) in f.tags {
        match tags {
            Ok(tags) => {
                tx.put_commit_tags(&CommitTags { repo, sha, tags, checked_at: caller.now })?;
                out.tags += 1;
            }
            Err(e) => health.warnings.push(format!("tags of {repo}@{}: {e}", &sha[..sha.len().min(7)])),
        }
    }
    let mut threads_ok = true;
    for (ask, resp) in &f.threads {
        let repo = format!("{}/{}", ask.owner, ask.name);
        match resp {
            Ok(resp) => {
                health.warnings.extend(resp.errors.iter().map(|e| format!("GitHub thread of {repo}: {}", e.message)));
                for row in thread::parse(resp, ask, f.at) {
                    tx.upsert_thread(&row)?;
                    out.thread += 1;
                }
            }
            Err(e) => {
                threads_ok = false;
                health.warnings.push(format!("GitHub thread of {repo}: {e}"));
            }
        }
    }
    if threads_ok && !f.threads.is_empty() {
        tx.set_meta(thread::SYNCED_KEY, &f.at.to_string())?;
    }
    let read = out.prs.as_ref().is_some_and(|r| r.read.as_ref().is_none_or(|read| read.stopped.is_none()));
    if read {
        ops::overlap::warn(tx, &ctx)?;
        health.ok_at = Some(f.at);
        if plan.full && refreshed {
            health.full_at = Some(caller.now);
            health.refresh_from = None;
        } else if plan.full {
            health.refresh_from = plan.prs.refresh_before;
        }
    }
    let ok = read;
    out.health = health.settle(tx, &ctx, HEALTH_KEY, was_failing, ok)?;
    Ok(out)
}

/// A commit pushed straight to a base branch, as the feed reads commits (`commit.seen`, no PR).
fn direct_commit(ctx: &Ctx, c: &lineage::DirectCommit) -> crate::domain::event::NewEvent {
    let person = c.login.as_deref().and_then(|l| ops::people::by_login(ctx.cfg, l)).map(|p| p.id.clone());
    ctx.event(ty::COMMIT_SEEN)
        .subject(format!("{}@{}", c.repo, c.sha))
        .data(json!({"repo": c.repo, "sha": c.sha, "branch": c.branch, "pr": null, "number": null,
                     "message": c.message, "login": c.login, "name": c.name, "person": person, "at": c.at}))
        .dedupe(format!("{}:{}:{}", ty::COMMIT_SEEN, c.repo, c.sha))
}

/// A sync that failed before it could fetch (a bad config, the database): recorded like a failed fetch.
pub fn record_failure(tx: &mut dyn Tx, caller: &Ctx, error: &str) -> Result<SyncHealth> {
    let mut health = SyncHealth::read(&*tx)?;
    let was_failing = health.failing();
    health.attempt_at = Some(caller.now);
    health.error = Some(error.to_string());
    health.error_at = Some(caller.now);
    let ctx = sync_ctx(tx, caller)?;
    health.settle(tx, &ctx, HEALTH_KEY, was_failing, false)
}

fn sync_ctx<'a>(tx: &dyn Tx, caller: &Ctx<'a>) -> Result<Ctx<'a>> {
    Ok(Ctx {
        cfg: caller.cfg,
        now: caller.now,
        actor: ops::actor_for(tx, sync::ACTOR)?,
        session_id: None,
        run_id: None,
        source: Source::Sync,
        grant: None,
        on_behalf_of: None,
    })
}

/// An issue belongs to the work item that links it or imported it.
fn issue_work(r: &dyn Reader, i: &GhIssue) -> Result<Option<String>> {
    if let Some(l) = r.issue_links(None)?.into_iter().find(|l| l.reference == i.reference) {
        return Ok(Some(l.work_id));
    }
    Ok(r.work_by_ext(ExtSource::Github, &i.reference)?.map(|w| w.id))
}

/// A finished run on a merge commit: one `deploy.finished` event, and for a passing QA workflow on the PR's base
/// branch or a QA tag (`[deploy.qa_tags]`), `qa_deploy` evidence on its work item (once per run).
fn record_deploy(tx: &mut dyn Tx, ctx: &Ctx, repo: &str, sha: &str, d: &Deploy) -> Result<Option<String>> {
    let pr = tx
        .prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?
        .into_iter()
        .find(|p| p.repo == repo && p.merge_sha.as_deref() == Some(sha));
    let work = pr.as_ref().and_then(|p| p.work_id.clone());
    let ev = ctx
        .event(ty::DEPLOY_FINISHED)
        .work(work.as_deref())
        .subject(d.url.clone().unwrap_or_else(|| d.id.clone()))
        .outcome(if d.passed() { "ok" } else { "fail" })
        .data(json!({"repo": repo, "sha": sha, "workflow": d.workflow, "branch": d.branch,
                     "conclusion": d.conclusion, "pr": pr.as_ref().map(|p| &p.url)}))
        .dedupe(format!("{}:{}", ty::DEPLOY_FINISHED, d.id));
    ops::emit(tx, ctx, ev)?;
    let (Some(pr), Some(_)) = (pr, work) else { return Ok(None) };
    let key = ctx.cfg.gh.resolve(repo).map(|(k, _)| k);
    let qa = ctx.cfg.deploy.deploys_qa_for(key.as_deref(), &d.workflow, d.branch.as_deref(), pr.base.as_deref());
    if !d.passed() || !qa {
        return Ok(None);
    }
    let body = format!(
        "`{}` passed on `{}` ({} after {}).",
        d.workflow,
        &sha[..sha.len().min(10)],
        d.branch.as_deref().unwrap_or("-"),
        pr.url
    );
    let mut first = None;
    for work in pr.work_id.iter().chain(&pr.also_work) {
        let id = add_qa_deploy(tx, ctx, work, sha, d, body.clone())?;
        first = first.or(id);
    }
    Ok(first)
}

/// A passing QA deploy at `sha` also deploys the earlier merges it contains: `qa_deploy` on the work item of each
/// such PR it deploys QA for (on the PR's base branch or a QA tag) that has none for its merge commit yet.
fn record_contained(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    repo: &str,
    sha: &str,
    d: &Deploy,
    merges: &[String],
) -> Result<Vec<String>> {
    let key = ctx.cfg.gh.resolve(repo).map(|(k, _)| k);
    if merges.is_empty() || !d.passed() || !ctx.cfg.deploy.is_qa_deploy(key.as_deref(), &d.workflow) {
        return Ok(Vec::new());
    }
    let prs: Vec<Pr> = tx
        .prs(&PrQuery { states: vec![PrState::Merged], ..Default::default() })?
        .into_iter()
        .filter(|p| p.repo == repo)
        .collect();
    let ran_on = d.branch.as_deref().unwrap_or("-");
    let head = match prs.iter().find(|p| p.merge_sha.as_deref() == Some(sha)) {
        Some(p) => format!("{ran_on} after {}", p.url),
        None => ran_on.to_string(),
    };
    let mut out = Vec::new();
    for p in &prs {
        let Some(merge) = &p.merge_sha else { continue };
        let qa = ctx.cfg.deploy.deploys_qa_for(key.as_deref(), &d.workflow, d.branch.as_deref(), p.base.as_deref());
        if !merges.contains(merge) || !qa {
            continue;
        }
        for work in p.work_id.iter().chain(&p.also_work) {
            if ops::evidence::has_qa_deploy(&tx.evidence(work)?, merge) {
                continue;
            }
            let body = format!(
                "`{}` passed on `{}` ({head}), which contains `{}` from {}.",
                d.workflow,
                &sha[..sha.len().min(10)],
                &merge[..merge.len().min(10)],
                p.url
            );
            out.extend(add_qa_deploy(tx, ctx, work, merge, d, body)?);
        }
    }
    Ok(out)
}

/// Once per run and revision on the item.
fn add_qa_deploy(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    work: &str,
    revision: &str,
    d: &Deploy,
    body_md: String,
) -> Result<Option<String>> {
    let reference = d.url.clone().unwrap_or_else(|| d.id.clone());
    let seen = tx.evidence(work)?.iter().any(|e| {
        e.kind == EvidenceKind::QaDeploy
            && e.reference.as_deref() == Some(&reference)
            && e.revision.as_deref() == Some(revision)
    });
    if seen {
        return Ok(None);
    }
    let input = EvidenceAdd {
        work_id: work.to_string(),
        kind: EvidenceKind::QaDeploy,
        proof_n: None,
        revision: Some(revision.to_string()),
        reference: Some(reference),
        body_md,
        ok: true,
        flags: vec![],
    };
    Ok(Some(ops::evidence::add(tx, ctx, &input)?.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_sync_says_its_cause_and_fix() {
        let now: Ts = "2026-11-07T12:00:00Z".parse().unwrap();
        let ago = |mins: u64| Some(now.minus(Duration::from_secs(mins * 60)));
        let fifteen = Duration::from_secs(900);
        let ok = |mins: u64| SyncHealth { ok_at: ago(mins), attempt_at: ago(mins), ..Default::default() };
        assert_eq!(SyncHealth::default().stalled(now, fifteen), None, "never synced");
        assert_eq!(ok(14).stalled(now, fifteen), None, "under the setting");
        let w = ok(135).stalled(now, fifteen).unwrap();
        assert!(
            w.contains("2h15m ago") && w.contains("no sync has started for 2h15m") && w.contains("`loom sync gh`"),
            "{w}"
        );
        let stuck = SyncHealth { started_at: ago(20), ..ok(135) }.stalled(now, fifteen).unwrap();
        assert!(stuck.contains("the sync a hook started 20m ago never finished"), "{stuck}");
        let running = SyncHealth { started_at: ago(1), ..ok(135) }.stalled(now, fifteen).unwrap();
        assert!(running.contains("a sync started 1m ago is still running"), "{running}");
        let failing = |e: &str| SyncHealth { error: Some(e.into()), error_at: ago(1), attempt_at: ago(1), ..ok(40) };
        let hung = failing(&cmd::Failure::Timeout(Duration::from_secs(60)).text("gh api graphql"));
        assert!(hung.stalled(now, fifteen).unwrap().contains("hung and was stopped"));
        let auth = failing(&cmd::Failure::Auth("HTTP 401".into()).text("gh api graphql"));
        assert!(auth.stalled(now, fifteen).unwrap().contains("`gh auth login`"));
        assert!(failing("gh: HTTP 502").stalled(now, fifteen).unwrap().contains("Cause: gh: HTTP 502"));
        assert_eq!(ok(40).stalled(now, Duration::from_secs(3600)), None, "the setting moves the threshold");
    }

    #[test]
    fn a_hook_starts_a_sync_once_none_ran_for_an_interval_or_a_request_went_unserved() {
        let now: Ts = "2026-11-20T12:00:00Z".parse().unwrap();
        let ago = |secs: u64| Some(now.minus(Duration::from_secs(secs)));
        let two = Duration::from_secs(120);
        assert!(SyncHealth::default().due(now, two, None), "never synced");
        assert!(!SyncHealth { attempt_at: ago(60), ..Default::default() }.due(now, two, None));
        assert!(SyncHealth { attempt_at: ago(120), ..Default::default() }.due(now, two, None));
        assert!(!SyncHealth { attempt_at: ago(600), started_at: ago(60), ..Default::default() }.due(now, two, None));
        let synced = SyncHealth { attempt_at: ago(90), ..Default::default() };
        assert!(!synced.due(now, two, ago(10)), "serve may still pick a fresh request up");
        assert!(synced.due(now, two, ago(40)), "nobody picked it up");
        assert!(!synced.due(now, two, ago(100)), "asked before the last sync");
    }

    #[test]
    fn failing_means_the_last_error_is_newer_than_the_last_success() {
        let t = |s: &str| Some(s.parse::<Ts>().unwrap());
        let mut h = SyncHealth { ok_at: t("2026-11-04T10:00:00Z"), ..Default::default() };
        assert!(!h.failing());
        h.error_at = t("2026-11-04T10:02:00Z");
        h.error = Some("HTTP 502".into());
        assert!(h.failing());
        h.ok_at = t("2026-11-04T10:04:00Z");
        assert!(!h.failing());
        let err = Some("HTTP 502".to_string());
        assert!(SyncHealth { error_at: t("2026-11-04T10:00:00Z"), error: err.clone(), ..Default::default() }.failing());
        let same = t("2026-11-04T10:00:00Z");
        assert!(SyncHealth { ok_at: same, error_at: same, error: err, ..Default::default() }.failing(), "fixed clock");
        assert!(!SyncHealth { ok_at: same, error_at: same, ..Default::default() }.failing(), "a success clears it");
    }
}
