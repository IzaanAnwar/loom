//! `room.now` (CER-901 step 1.3): each lane's state and line come from facts alone, so no agent has to write a
//! status message for the room to know where its work is. Each test is one row of the rule's table.

mod common;

use std::time::Duration;

use common::{Env, human, session};
use loom::contract::{CheckState, LaneState, RoomNow};
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::wait::{self, Arm, Probes, Trigger};
use loom::domain::ops::{self, room_now};
use serde_json::json;

/// Session `sid` building item `work`.
fn building(env: &mut Env, sid: &str, title: &str) -> String {
    env.start_session(sid);
    let work = env.work(title);
    env.builder(sid, &work).unwrap();
    work
}

fn now(env: &mut Env) -> RoomNow {
    env.as_(&human(), |tx, ctx| room_now::now(&*tx, ctx))
}

fn claim(env: &mut Env, sid: &str, path: &str) {
    let data = json!({"repo": "acme-app", "branch": "b", "path": path, "by": "edit", "dir": "/w"});
    env.as_(&session(sid), |tx, ctx| {
        let ev = ctx.event(ty::CLAIM_TAKE).subject(format!("file:acme-app:{path}")).data(data);
        ops::emit(tx, ctx, ev).map(drop)
    });
}

#[test]
fn a_builder_with_nothing_armed_is_building() {
    let mut env = Env::new("now-building");
    let work = building(&mut env, "s1", "Invoices");
    let n = now(&mut env);
    assert_eq!(n.outcomes.len(), 1);
    let lane = &n.outcomes[0].lanes[0];
    assert_eq!((lane.work.as_str(), lane.state), (work.as_str(), LaneState::Building));
    assert_eq!(lane.line, "Building since 10:00");
    assert_eq!(n.summary, "No two agents hold the same files. 0 waits armed, 0 model calls spent on them.");
}

#[test]
fn an_armed_wait_makes_the_lane_wait_and_is_counted() {
    let mut env = Env::new("now-waiting");
    building(&mut env, "s1", "Invoices");
    let at = env.now().plus(Duration::from_secs(600));
    let arm = Arm {
        trigger: Trigger::Timer { at },
        deadline: Duration::from_secs(3600),
        detached: true,
        then: None,
        fetched_at: None,
        pinned_by: None,
    };
    let probes = Probes::none(env.now());
    let w = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm, &probes));
    let n = now(&mut env);
    let lane = &n.outcomes[0].lanes[0];
    assert_eq!(lane.state, LaneState::Waiting);
    assert_eq!(lane.waits.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), vec![w.id.as_str()]);
    assert_eq!(lane.waits[0].model_calls, 0);
    assert!(lane.line.starts_with("Waiting on "), "{}", lane.line);
    assert!(n.summary.ends_with("1 wait armed, 0 model calls spent on them."), "{}", n.summary);
}

#[test]
fn a_blocked_item_blocks_its_lane() {
    let mut env = Env::new("now-blocked");
    let work = building(&mut env, "s1", "Invoices");
    env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &work, "waiting on the vendor's API keys"));
    let lane = &now(&mut env).outcomes[0].lanes[0];
    assert_eq!(lane.state, LaneState::Blocked);
    assert!(!lane.line.contains("vendor"), "the line is loom's words, not the reason someone typed");
}

#[test]
fn a_file_two_sessions_claim_is_named_in_the_summary() {
    let mut env = Env::new("now-files");
    building(&mut env, "s1", "Invoices");
    building(&mut env, "s2", "Totals");
    claim(&mut env, "s1", "src/app.rs");
    claim(&mut env, "s2", "src/app.rs");
    claim(&mut env, "s2", "src/totals.rs");
    let n = now(&mut env);
    assert!(n.summary.starts_with("1 file is held by two agents: src/app.rs."), "{}", n.summary);
    let files: Vec<&Vec<String>> = n.outcomes.iter().map(|o| &o.lanes[0].files).collect();
    assert_eq!(files, vec![&vec!["src/app.rs".to_string()], &vec!["src/app.rs".into(), "src/totals.rs".into()]]);
}

#[test]
fn ci_on_the_items_open_pr_is_a_check() {
    let mut env = Env::new("now-checks");
    let work = building(&mut env, "s1", "Invoices");
    let pr = Pr {
        also_work: vec![],
        url: "https://github.com/acme/acme-app/pull/7".into(),
        repo: "acme/acme-app".into(),
        number: 7,
        author_id: None,
        branch: Some("cer-1-x".into()),
        base: Some("main".into()),
        work_id: Some(work),
        title: Some("Invoices".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Failure,
        checks: serde_json::Value::Array(vec![]),
        head_sha: Some("a".repeat(40)),
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    let checks = &now(&mut env).outcomes[0].lanes[0].checks;
    assert_eq!((checks[0].text.as_str(), checks[0].state), ("CI on #7", CheckState::Failing));
}

#[test]
fn a_session_on_no_item_has_no_outcome() {
    let mut env = Env::new("now-none");
    env.start_session("s1");
    assert!(now(&mut env).outcomes.is_empty());
}
