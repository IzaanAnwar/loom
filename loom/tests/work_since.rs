//! Work's "since you looked": the open items that moved after a time, by Moved today's rule, and the open items that
//! are stuck, each for a reason it states.

mod common;

use common::*;
use loom::clock::Ts;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::{RunStart, WorkCreate, WorkEdit};
use loom::domain::model::*;
use loom::domain::ops;
use loom::domain::ops::feed::PAGE_MAX;
use loom::domain::ops::moved_since::{self, Reason, SinceLooked};
use loom::domain::ops::timeline::Tone;
use loom::store::{FeedQuery, Store};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const HOUR: u64 = 60;

fn sync() -> loom::cli::app::Caller {
    loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() }
}

const PR_URL: &str = "https://github.com/acme/acme-app/pull/9";

/// An open PR for `works` (the first is its item, the rest its other items) whose CI failed with `checks`.
fn failing_pr(env: &mut Env, works: &[&str], checks: Value) {
    let row = Pr {
        url: PR_URL.into(),
        repo: "acme/acme-app".into(),
        number: 9,
        author_id: Some("owner".into()),
        branch: Some("billing".into()),
        base: Some("release".into()),
        work_id: Some(works[0].to_owned()),
        also_work: works[1..].iter().map(|work| work.to_string()).collect(),
        title: Some("Billing".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Failure,
        checks,
        head_sha: Some("ccccccc0003".into()),
        merge_sha: None,
        opened_at: Some(env.now()),
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail::default(),
    };
    env.as_(&sync(), |tx, _| tx.upsert_pr(&row));
    env.emit(&sync(), Source::Sync, |ctx| ctx.event(ty::PR_OPENED).work(Some(works[0])).subject(PR_URL));
}

/// CI reported `state` on the PR's head.
fn ci_reported(env: &mut Env, state: &str) {
    env.emit(&sync(), Source::Sync, |ctx| {
        ctx.event(ty::PR_CI).subject(PR_URL).data(json!({"head_sha": "ccccccc0003", "state": state}))
    });
}

fn stage(env: &mut Env, work: &str, from: &str, to: &str) {
    let (work, from, to) = (work.to_owned(), from.to_owned(), to.to_owned());
    env.emit(&human(), Source::Sync, move |ctx| {
        NewEvent::new(ty::WORK_STAGE_CHANGED, &ctx.actor.id, Source::Sync)
            .work(Some(&work))
            .data(json!({"from": from, "to": to, "cause_seq": 0}))
    });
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

/// A builder on `work`, admitted whatever the slots allow: what is stuck does not depend on how many may build.
fn on(env: &mut Env, sid: &str, work: &str) {
    let input = RunStart { enforce: false, ..start(work) };
    env.as_(&session(sid), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
}

/// Who is stuck and why, as a table. Only an item someone is on can be stuck; each line names its cause and how long
/// it has held. Only what moved after the time is a change, newest move first.
#[test]
fn each_stuck_item_says_why_and_for_how_long() {
    let mut env = Env::new("work-since");
    let index = env.work("Index");
    let search = env.work("Search");
    env.work_with(WorkCreate { title: "Filters".into(), blocked_by: vec![index.clone()], ..Default::default() });
    let billing = env.work("Billing");
    let backlog = env.work("Old invoices");
    let docs = env.work("Docs");
    let checkout = env.work("Checkout");
    let ranking = env.work("Ranking");
    on(&mut env, "s1", &index);
    on(&mut env, "s6", &ranking);
    let waits_on_index = WorkEdit { blocked_by: Some(vec![index.clone()]), ..Default::default() };
    env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &ranking, &waits_on_index));
    on(&mut env, "s2", &docs);
    on(&mut env, "s3", &billing);
    env.advance(HOUR);
    let red_at = env.now();
    failing_pr(
        &mut env,
        &[&billing, &backlog],
        json!([
            {"name": "test", "conclusion": "failure", "started_at": null, "completed_at": red_at},
            {"name": "lint", "conclusion": "success", "started_at": red_at, "completed_at": null},
        ]),
    );
    env.advance(24 * HOUR);
    env.emit(&session("s2"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_COMMIT).work(Some(docs.as_str())).subject("abc1234")
    });
    env.emit(&session("s3"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_COMMIT).work(Some(billing.as_str())).subject("abc1235")
    });
    env.emit(&session("s6"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_COMMIT).work(Some(ranking.as_str())).subject("abc1236")
    });
    on(&mut env, "s4", &search);
    // A blocker found once building began: Search waits on Index.
    env.as_(&human(), |tx, ctx| ops::work::edit(tx, ctx, &search, &waits_on_index));
    let since = env.now();
    env.advance(10);
    on(&mut env, "s5", &checkout);
    env.advance(HOUR);

    let view = read(&mut env, since);
    let moved: Vec<(&str, &str)> = view.moved.iter().map(|c| (c.id.as_str(), c.line.as_str())).collect();
    assert_eq!(moved, [(checkout.as_str(), "Building started · 1h"), (search.as_str(), "Building started · 1h")]);
    let mut stuck: Vec<(String, Reason, Option<String>, String)> =
        view.stuck.into_iter().map(|s| (s.id, s.reason, s.on, s.line)).collect();
    stuck.sort_by(|a, b| a.0.cmp(&b.0));
    // Not stuck: Docs and Billing have a commit from the last hour, Checkout and Search began building an hour ago,
    // and Filters and Old invoices are planned, with nobody on them, whatever they wait on or however red their PR.
    let mut want = vec![
        (index.clone(), Reason::Silent, None, "No commit or message for 26h".to_owned()),
        // Search waits on Index, stuck 26h, but has waited only since it began building, an hour ago.
        (search.clone(), Reason::WaitingOn, Some(index.clone()), format!("Waiting on {index}, stuck for 1h")),
        // Ranking has waited on Index since both began building, but Index has been stuck only since its silence
        // reached a day, two hours ago.
        (ranking.clone(), Reason::WaitingOn, Some(index.clone()), format!("Waiting on {index}, stuck for 2h")),
        (billing.clone(), Reason::ChecksFailing, None, "CI red on #9 for 25h".to_owned()),
    ];
    want.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(stuck, want);

    // Bad once a reason has held over three days: Index's silence has, Search's wait has not.
    env.advance(2 * 24 * HOUR);
    let tones: BTreeMap<String, Tone> = read(&mut env, since).stuck.into_iter().map(|s| (s.id, s.tone)).collect();
    assert_eq!((tones[&index], tones[&search]), (Tone::Bad, Tone::Plain));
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
        stage(&mut env, id, "planned", "in_pr");
    }

    let view = read(&mut env, since);
    let moved: Vec<&str> = view.moved.iter().map(|change| change.id.as_str()).collect();
    let newest_first: Vec<&str> = ids.iter().rev().map(String::as_str).collect();
    assert_eq!(moved, newest_first);
}

/// The read takes each asked item's newest move and nothing else: one row per item however often it moved, a passing
/// CI run after a move hides no move, and an item not asked for is not read.
#[test]
fn the_read_takes_each_items_newest_move_alone() {
    let mut env = Env::new("work-since-newest");
    let (index, billing, docs) = (env.work("Index"), env.work("Billing"), env.work("Docs"));
    failing_pr(&mut env, &[&billing], json!([]));
    env.advance(1);
    let since = env.now();
    env.advance(1);
    stage(&mut env, &index, "planned", "building");
    env.advance(1);
    stage(&mut env, &index, "building", "in_pr");
    env.advance(1);
    stage(&mut env, &billing, "planned", "building");
    env.advance(1);
    ci_reported(&mut env, "success");
    stage(&mut env, &docs, "planned", "building");

    let query = FeedQuery {
        since: Some(since),
        kinds: vec!["stage".into(), "ci".into()],
        except: vec![("ci".into(), "passed".into())],
        work_ids: vec![index.clone(), billing.clone()],
        newest_per_work: true,
        ..Default::default()
    };
    let rows = env.db_read(|r| r.feed(&query));
    let rows: Vec<(Vec<String>, &str)> = rows.iter().map(|row| (row.works.clone(), row.verb.as_str())).collect();
    assert_eq!(rows, [(vec![billing.clone()], "building"), (vec![index.clone()], "in_pr")]);

    let moved: Vec<(String, String)> =
        read(&mut env, since).moved.into_iter().map(|change| (change.id, change.line)).collect();
    assert_eq!(
        moved,
        [
            (docs, "Building started · 1m".to_owned()),
            (billing, "Building started · 1m".to_owned()),
            (index, "PR opened · 2m".to_owned()),
        ]
    );
}

/// A CI failure on a PR moves every open item the PR is for, as its failing CI makes each of them stuck.
#[test]
fn a_ci_failure_moves_every_item_on_its_pr() {
    let mut env = Env::new("work-since-pr-items");
    let (billing, invoices) = (env.work("Billing"), env.work("Invoices"));
    failing_pr(&mut env, &[&billing, &invoices], json!([]));
    env.advance(1);
    let since = env.now();
    env.advance(1);
    ci_reported(&mut env, "failure");

    let mut moved: Vec<(String, String)> =
        read(&mut env, since).moved.into_iter().map(|change| (change.id, change.line)).collect();
    moved.sort();
    let mut want = vec![(billing, "CI failed · 1m".to_owned()), (invoices, "CI failed · 1m".to_owned())];
    want.sort();
    assert_eq!(moved, want);
}

/// A failure is dated from the first failed check to finish: a check that passed or ran later does not move it.
#[test]
fn ci_is_failing_from_its_first_failed_check() {
    let mut env = Env::new("work-since-red");
    let billing = env.work("Billing");
    env.builder("s1", &billing).unwrap();
    let red_at = env.now();
    env.advance(150);
    let passed_at = env.now();
    failing_pr(
        &mut env,
        &[&billing],
        json!([
            {"name": "test", "conclusion": "failure", "started_at": null, "completed_at": red_at},
            {"name": "e2e", "conclusion": "success", "started_at": null, "completed_at": passed_at},
            {"name": "lint", "conclusion": null, "started_at": passed_at, "completed_at": null},
        ]),
    );
    env.advance(30);

    let stuck: Vec<(String, Reason, String)> =
        read(&mut env, red_at).stuck.into_iter().map(|s| (s.id, s.reason, s.line)).collect();
    assert_eq!(stuck, [(billing, Reason::ChecksFailing, "CI red on #9 for 3h".to_owned())]);
}

/// Only a sign from the last day keeps a built item from being silent, and the read takes the item's newest sign
/// time alone.
#[test]
fn a_sign_older_than_a_day_leaves_a_built_item_silent() {
    let mut env = Env::new("work-since-silent");
    let index = env.work("Index");
    env.builder("s1", &index).unwrap();
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_COMMIT).work(Some(index.as_str())).subject("abc1234")
    });
    let committed = env.now();
    env.advance(24 * HOUR + 1);

    let newest = env.db_read(|r| r.newest_at(&index, &[ty::GIT_COMMIT, ty::MSG_SENT]));
    assert_eq!(newest, Some(committed));
    let stuck: Vec<(String, Reason)> = read(&mut env, committed).stuck.into_iter().map(|s| (s.id, s.reason)).collect();
    assert_eq!(stuck, [(index, Reason::Silent)]);
}
