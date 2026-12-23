//! The whole sync's PR read as the pipeline plans and applies it: each repo's own watermark, rows GitHub listed
//! unchanged, which of two full reads is newer, PRs tried again later, the full refresh across syncs, and a read
//! that stopped.

mod common;

use common::*;
use std::time::Duration;

use loom::clock::Ts;
use loom::domain::model::*;
use loom::domain::ops::wait;
use loom::gh::{pipeline, prs};
use loom::store::Store;
use serde_json::{Value, json};

const APP: &str = "acme/acme-app";
const CM: &str = "acme/acme-cert-manager";
const PR_URL: &str = "https://github.com/acme/acme-app/pull/7";

fn plan(env: &mut Env) -> pipeline::Plan {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db.read(|r| pipeline::plan(r, &cfg, now)).unwrap()
}

fn since(p: &pipeline::Plan, repo: &str) -> Ts {
    p.prs.repos.iter().find(|r| r.repo == repo).unwrap().done_since
}

/// A read of every planned repo, `missed` ones not read in full.
fn got(p: &pipeline::Plan, missed: &[&str]) -> prs::Got {
    let mut got = prs::Got::from(loom::gh::node::Response { data: Some(Default::default()), errors: vec![] });
    for r in &p.prs.repos {
        let missed = missed.contains(&r.repo.as_str()).then(|| "GitHub returned nothing for it".to_string());
        got.repos.insert(r.repo.clone(), prs::RepoGot { missed, ..Default::default() });
    }
    got.stats.listed = 1;
    got
}

/// Applies a read in which `missed` repos were not read in full and `unchanged` PRs were listed unchanged.
fn apply(
    env: &mut Env,
    p: &pipeline::Plan,
    missed: &[&str],
    unchanged: &[&str],
    stopped: Option<&str>,
) -> pipeline::SyncAll {
    let mut got = got(p, missed);
    got.unchanged = unchanged.iter().map(|u| u.to_string()).collect();
    got.stats.stopped = stopped.map(str::to_string);
    apply_got(env, p, got)
}

fn apply_got(env: &mut Env, p: &pipeline::Plan, got: prs::Got) -> pipeline::SyncAll {
    let f = pipeline::Fetched {
        renames: Default::default(),
        at: env.now(),
        prs: Ok(got),
        lineage: None,
        tags: vec![],
        threads: vec![],
        contained: vec![],
        releases: vec![],
        required: vec![],
    };
    env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, p, f)).unwrap()
}

/// A repo that failed keeps its watermark, so its next read lists the merges it missed; a repo read in full moves
/// on. The sync names the repo it could not read in full.
#[test]
fn a_failed_repo_keeps_its_watermark_and_the_others_move_on() {
    let mut env = Env::new("pr-read-watermark");
    let first = plan(&mut env);
    let lookback = since(&first, APP);
    assert_eq!(lookback, env.now().minus(pipeline::FIRST_LOOKBACK), "no full read yet");
    apply(&mut env, &first, &[], &[], None);
    let read_at = env.now();

    env.advance(5);
    let second = plan(&mut env);
    assert_eq!(since(&second, APP), read_at.minus(pipeline::OVERLAP));
    let all = apply(&mut env, &second, &[CM], &[], None);
    assert_eq!(all.health.partial, vec![CM.to_string()]);
    assert!(all.health.error.is_none(), "a repo that failed is not the sync failing");

    env.advance(5);
    let third = plan(&mut env);
    assert_eq!(since(&third, CM), read_at.minus(pipeline::OVERLAP), "the failed repo reads from its last full read");
    assert_eq!(since(&third, APP), read_at.plus(std::time::Duration::from_secs(300)).minus(pipeline::OVERLAP));
}

fn stored(at: Ts) -> Pr {
    Pr {
        also_work: vec![],
        url: PR_URL.into(),
        repo: APP.into(),
        number: 7,
        author_id: None,
        branch: Some("b".into()),
        base: Some("main".into()),
        work_id: None,
        title: Some("A".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: Some("h".into()),
        merge_sha: None,
        opened_at: Some(at),
        merged_at: None,
        synced_at: at,
        detail: PrDetail { updated_at: Some(at), ..Default::default() },
    }
}

/// A PR the list showed unchanged is marked synced now, so waits and `--if-stale` see a fresh read.
#[test]
fn a_pr_listed_unchanged_is_marked_synced_now() {
    let mut env = Env::new("pr-read-unchanged");
    let pr = stored(env.now());
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    env.advance(3);
    let p = plan(&mut env);
    assert!(p.prs.known.contains_key(PR_URL));
    apply(&mut env, &p, &[], &[PR_URL], None);
    let row = env.db.read(|r| r.pr(PR_URL)).unwrap().unwrap();
    assert_eq!(row.synced_at, env.now());
}

/// A read that stopped (a sign-in problem, a spent rate limit) is a failed sync, though what it read is kept.
#[test]
fn a_stopped_read_is_a_failed_sync() {
    let mut env = Env::new("pr-read-stopped");
    let p = plan(&mut env);
    let all = apply(&mut env, &p, &[APP], &[], Some("gh: Bad credentials (HTTP 401)"));
    assert_eq!(all.health.error.as_deref(), Some("gh: Bad credentials (HTTP 401)"));
    assert!(all.health.ok_at.is_none());
    assert_eq!(all.prs.unwrap().read.unwrap().stopped.as_deref(), Some("gh: Bad credentials (HTTP 401)"));
}

/// The PR as GitHub's full read gives it, titled `title`.
fn node(title: &str) -> Value {
    json!({
        "repository": {"nameWithOwner": APP}, "number": 7, "title": title, "url": PR_URL, "state": "OPEN",
        "isDraft": false, "createdAt": "2026-11-03T08:00:00Z", "updatedAt": "2026-11-03T09:00:00Z",
        "mergedAt": null, "closedAt": null, "body": "", "headRefName": "b", "headRefOid": "h", "baseRefName": "main",
        "author": {"login": "someone", "__typename": "User"}, "reviews": {"nodes": []}, "commits": {"nodes": []},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []}
    })
}

fn full_read(env: &mut Env, title: &str, fetched_at: Ts) {
    let resp: loom::gh::node::Response =
        serde_json::from_value(json!({"data": {"open": {"nodes": [node(title)]}}})).unwrap();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &Default::default(), fetched_at, None));
}

/// A full read asked for before a list confirmed the PR unchanged still lands: the confirmation moves `synced_at`,
/// but which of two full reads is newer is decided by `read_at`. Before, merge-when-green's `--pr` read was dropped.
#[test]
fn a_full_read_asked_before_a_list_confirmation_still_lands() {
    let mut env = Env::new("pr-read-race");
    let t0 = env.now();
    full_read(&mut env, "A", t0);
    env.advance(31);
    let listed = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::confirm(tx, ctx, &[PR_URL.to_string()], listed));
    full_read(&mut env, "B (fresh read)", t0.plus(Duration::from_secs(30 * 60)));
    let row = env.db.read(|r| r.pr(PR_URL)).unwrap().unwrap();
    assert_eq!(row.title.as_deref(), Some("B (fresh read)"));
    assert_eq!(row.detail.read_at, Some(t0.plus(Duration::from_secs(30 * 60))));

    full_read(&mut env, "C (older read)", t0.plus(Duration::from_secs(10 * 60)));
    let row = env.db.read(|r| r.pr(PR_URL)).unwrap().unwrap();
    assert_eq!(row.title.as_deref(), Some("B (fresh read)"), "an older full read still loses");
}

/// A PR GitHub could not read is tried again by number, later each time, while its repo's watermark moves on.
#[test]
fn a_pr_github_could_not_read_is_tried_again_later_and_its_repo_moves_on() {
    let mut env = Env::new("pr-read-retry");
    let p = plan(&mut env);
    let mut first = got(&p, &[]);
    let unread = prs::Unread { url: PR_URL.into(), repo: APP.into(), number: 7, error: "refused".into() };
    first.unread = vec![unread.clone()];
    let all = apply_got(&mut env, &p, first);
    let at = env.now();
    assert_eq!(all.health.repos[APP].ok_at, Some(at), "one PR does not hold the repo");
    assert_eq!(all.health.unread[PR_URL].tries, 1);
    assert_eq!(all.health.unread[PR_URL].retry_at, at.plus(Duration::from_secs(600)));

    env.advance(5);
    let p = plan(&mut env);
    assert!(p.prs.backoff.contains(PR_URL) && p.prs.retry.is_empty());
    env.advance(6);
    let p = plan(&mut env);
    assert_eq!(p.prs.retry.iter().map(|r| (r.repo.as_str(), r.number)).collect::<Vec<_>>(), vec![(APP, 7)]);
    let mut again = got(&p, &[]);
    again.unread = vec![unread];
    let all = apply_got(&mut env, &p, again);
    assert_eq!(all.health.unread[PR_URL].tries, 2);
    assert_eq!(all.health.unread[PR_URL].retry_at, env.now().plus(Duration::from_secs(1200)));
}

/// A full refresh too big for one sync carries on: each sync stays full and refreshes PRs read before the refresh
/// began, until none is left.
#[test]
fn a_full_refresh_carries_on_until_every_open_pr_was_read() {
    let mut env = Env::new("pr-read-refresh");
    let p = plan(&mut env);
    let began = env.now();
    assert_eq!(p.prs.refresh_before, Some(began), "the first sync is full");
    let mut cut = got(&p, &[]);
    cut.refreshed = false;
    let all = apply_got(&mut env, &p, cut);
    assert!(all.health.full_at.is_none() && all.health.refresh_from == Some(began));

    env.advance(1);
    let p = plan(&mut env);
    assert_eq!(p.prs.refresh_before, Some(began), "the refresh goes on from where it began");
    let all = apply_got(&mut env, &p, got(&p, &[]));
    assert_eq!(all.health.full_at, Some(env.now()));
    assert!(all.health.refresh_from.is_none());
    env.advance(1);
    assert_eq!(plan(&mut env).prs.refresh_before, None);
}

/// A PR a wait watches is read in full on every sync; CI still settles a day after its last check started, however
/// old the PR's last update.
#[test]
fn a_watched_pr_and_recent_check_activity_are_read_again() {
    let mut env = Env::new("pr-read-watched");
    let mut pr = stored(env.now().minus(Duration::from_secs(3 * 86_400)));
    pr.ci = CiState::Pending;
    let started = env.now().minus(Duration::from_secs(3_600));
    pr.checks = json!([{"name": "build", "state": "pending", "started_at": started, "completed_at": null}]);
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    let p = plan(&mut env);
    assert!(p.prs.known[PR_URL].settling, "its checks started an hour ago");
    assert!(!p.prs.watched.contains(PR_URL));

    env.start_session("s1");
    let arm = wait::Arm {
        trigger: wait::Trigger::Ci { pr: PR_URL.into(), head: "h".into() },
        deadline: Duration::from_secs(3_600),
        detached: true,
        then: None,
        fetched_at: Some(env.now()),
        pinned_by: Some(wait::PinnedBy::Github),
    };
    let now = env.now();
    env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm, &wait::Probes::none(now)));
    assert!(plan(&mut env).prs.watched.contains(PR_URL));
}
