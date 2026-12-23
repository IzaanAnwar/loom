//! The whole sync's PR read as the pipeline plans and applies it: each repo's own watermark, rows GitHub listed
//! unchanged, and a read that stopped.

mod common;

use common::*;
use loom::clock::Ts;
use loom::domain::model::*;
use loom::gh::{pipeline, prs};
use loom::store::Store;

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

/// Applies a read in which `missed` repos were not read in full and `unchanged` PRs were listed unchanged.
fn apply(
    env: &mut Env,
    p: &pipeline::Plan,
    missed: &[&str],
    unchanged: &[&str],
    stopped: Option<&str>,
) -> pipeline::SyncAll {
    let mut got = prs::Got::from(loom::gh::node::Response { data: Some(Default::default()), errors: vec![] });
    for r in &p.prs.repos {
        let missed = missed.contains(&r.repo.as_str()).then(|| "GitHub returned nothing for it".to_string());
        got.repos.insert(r.repo.clone(), prs::RepoGot { missed, ..Default::default() });
    }
    got.unchanged = unchanged.iter().map(|u| u.to_string()).collect();
    got.stats.stopped = stopped.map(str::to_string);
    got.stats.listed = 1;
    let f = pipeline::Fetched {
        renames: Default::default(),
        at: env.now(),
        prs: Ok(got),
        lineage: None,
        tags: vec![],
        threads: vec![],
        contained: vec![],
        releases: vec![],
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

/// A PR the list showed unchanged is marked synced now, so waits and `--if-stale` see a fresh read.
#[test]
fn a_pr_listed_unchanged_is_marked_synced_now() {
    let mut env = Env::new("pr-read-unchanged");
    let before = env.now();
    let pr = Pr {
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
        opened_at: Some(before),
        merged_at: None,
        synced_at: before,
        detail: PrDetail { updated_at: Some(before), ..Default::default() },
    };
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
