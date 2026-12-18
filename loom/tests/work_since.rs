//! Work's "since you looked": the open items that moved after a time, by Moved today's rule, and the open items that
//! are stuck, each for a reason it states.

mod common;

use common::*;
use loom::clock::Ts;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::WorkCreate;
use loom::domain::model::*;
use loom::domain::ops::feed::PAGE_MAX;
use loom::domain::ops::moved_since::{self, Reason, SinceLooked};
use loom::store::Store;
use serde_json::json;

const HOUR: u64 = 60;

fn sync() -> loom::cli::app::Caller {
    loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() }
}

/// An open PR on `work` whose CI failed on its head at `failed_at`.
fn failing_pr(env: &mut Env, work: &str, failed_at: Ts) {
    let url = "https://github.com/acme/acme-app/pull/9".to_owned();
    let row = Pr {
        url: url.clone(),
        repo: "acme/acme-app".into(),
        number: 9,
        author_id: Some("owner".into()),
        branch: Some("billing".into()),
        base: Some("release".into()),
        work_id: Some(work.into()),
        also_work: vec![],
        title: Some("Billing".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Failure,
        checks: json!([
            {"name": "test", "conclusion": "failure", "started_at": null, "completed_at": failed_at},
            {"name": "lint", "conclusion": "success", "started_at": failed_at, "completed_at": null},
        ]),
        head_sha: Some("ccccccc0003".into()),
        merge_sha: None,
        opened_at: Some(env.now()),
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail::default(),
    };
    env.as_(&sync(), |tx, _| tx.upsert_pr(&row));
    env.emit(&sync(), Source::Sync, |ctx| ctx.event(ty::PR_OPENED).work(Some(work)).subject(url.as_str()));
}

fn read(env: &mut Env, since: Ts) -> SinceLooked {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, loom::domain::model::Source::Cli)?;
            moved_since::read(r, &ctx, since)
        })
        .unwrap()
}

/// Failing CI over two hours, a day of building with no commit or message, and waiting on a stuck item are the
/// reasons; an item with none is not stuck. Only what moved after the time is a change, newest move first.
#[test]
fn each_stuck_item_says_why_and_each_move_reads_as_one_line() {
    let mut env = Env::new("work-since");
    let index = env.work("Index");
    let search =
        env.work_with(WorkCreate { title: "Search".into(), blocked_by: vec![index.clone()], ..Default::default() });
    let billing = env.work("Billing");
    let docs = env.work("Docs");
    let checkout = env.work("Checkout");
    env.builder("s1", &index).unwrap();
    env.builder("s2", &docs).unwrap();
    env.advance(HOUR);
    let failed_at = env.now();
    failing_pr(&mut env, &billing, failed_at);
    env.advance(24 * HOUR);
    env.emit(&session("s2"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_COMMIT).work(Some(docs.as_str())).subject("abc1234")
    });
    let since = env.now();
    env.advance(10);
    env.builder("s3", &checkout).unwrap();
    env.advance(HOUR);

    let view = read(&mut env, since);
    let moved: Vec<(&str, &str)> = view.moved.iter().map(|c| (c.id.as_str(), c.line.as_str())).collect();
    assert_eq!(moved, [(checkout.as_str(), "Building started · 1h")]);
    let mut stuck: Vec<(String, Reason, Option<String>, String)> =
        view.stuck.into_iter().map(|s| (s.id, s.reason, s.on, s.line)).collect();
    stuck.sort_by(|a, b| a.0.cmp(&b.0));
    let mut want = vec![
        (index.clone(), Reason::Silent, None, "No commit or message in a day".to_owned()),
        (search.clone(), Reason::WaitingOn, Some(index.clone()), format!("Waiting on {index}, which is stuck")),
        (billing.clone(), Reason::ChecksFailing, None, "CI failing for 25h".to_owned()),
    ];
    want.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(stuck, want);
}

/// More moves than one feed page holds are all read, newest first: the read pages back to the time, it does not stop
/// at a page.
#[test]
fn every_move_since_the_time_is_read_past_one_page() {
    let mut env = Env::new("work-since-pages");
    let ids: Vec<String> = (0..=2 * PAGE_MAX).map(|i| env.work(&format!("Item {i}"))).collect();
    let since = env.now();
    for id in &ids {
        env.advance(1);
        let id = id.clone();
        env.emit(&human(), Source::Sync, move |ctx| {
            NewEvent::new(ty::WORK_STAGE_CHANGED, &ctx.actor.id, Source::Sync)
                .work(Some(&id))
                .data(json!({"from": "planned", "to": "in_pr", "cause_seq": 0}))
        });
    }

    let view = read(&mut env, since);
    let moved: Vec<&str> = view.moved.iter().map(|change| change.id.as_str()).collect();
    let newest_first: Vec<&str> = ids.iter().rev().map(String::as_str).collect();
    assert_eq!(moved, newest_first);
}
