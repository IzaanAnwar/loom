//! `room.now` (CER-901 step 1.3): each lane's state and line come from facts alone, so no agent has to write a
//! status message for the room to know where its work is. Each test is one row of the rule's table.

mod common;

use std::time::Duration;

use common::{Env, human, session};
use loom::contract::{CheckState, LaneState, RoomNow};
use loom::domain::event::ty;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::wait::{self, Arm, Probes, Trigger};
use loom::domain::ops::{self, file_claim, room_now};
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

/// Session `sid` reserved `path` for item `work`, and the edit landed.
fn claim(env: &mut Env, sid: &str, path: &str, work: &str) {
    let data = json!({"repo": "acme-app", "branch": "b", "path": path, "by": "edit", "dir": format!("/w/{sid}"),
        "objects": "/w/.git/objects", "head": "h", "tree": "t", "work": work});
    env.as_(&session(sid), |tx, ctx| {
        let ev = ctx.event(ty::CLAIM_TAKE).subject(format!("file:acme-app:{path}")).data(data);
        let take = ops::emit(tx, ctx, ev)?.expect("taken");
        let res = file_claim::held::parse(&take).expect("a reservation");
        file_claim::held::settle(tx, ctx, &res, &file_claim::Settle::Land(None))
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
    let one = building(&mut env, "s1", "Invoices");
    let two = building(&mut env, "s2", "Totals");
    claim(&mut env, "s1", "src/app.rs", &one);
    claim(&mut env, "s2", "src/app.rs", &two);
    claim(&mut env, "s2", "src/totals.rs", &two);
    let n = now(&mut env);
    assert!(n.summary.starts_with("1 file is held by two agents: acme-app:src/app.rs."), "{}", n.summary);
    let files: Vec<&Vec<String>> = n.outcomes.iter().map(|o| &o.lanes[0].files).collect();
    assert_eq!(files, vec![&vec!["src/app.rs".to_string()], &vec!["src/app.rs".into(), "src/totals.rs".into()]]);
}

/// A lane shows the files reserved for its own item only, and a reservation that no longer holds (its holder's
/// session ended) shows nowhere: the same predicate the guard uses (S12, S13).
#[test]
fn a_lane_shows_only_its_own_items_live_reservations() {
    let mut env = Env::new("now-attribution");
    let one = building(&mut env, "s1", "Invoices");
    let other = env.work("Totals");
    env.builder("s1", &other).unwrap();
    claim(&mut env, "s1", "src/app.rs", &one);
    claim(&mut env, "s1", "src/totals.rs", &other);
    let n = now(&mut env);
    let files =
        |work: &str| n.outcomes.iter().find(|o| o.work == work).map(|o| o.lanes[0].files.clone()).unwrap_or_default();
    assert_eq!(files(&one), vec!["src/app.rs".to_string()]);
    assert_eq!(files(&other), vec!["src/totals.rs".to_string()]);

    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "exit", None).map(drop));
    building(&mut env, "s2", "Reports");
    claim(&mut env, "s2", "src/app.rs", "CER-3");
    let n = now(&mut env);
    assert!(n.summary.starts_with("No two agents hold the same files."), "{}", n.summary);
}

/// Commits loom has yet to judge (made outside any agent's command) name their repo in the summary, by the clone's
/// own remote.
#[test]
fn a_repo_with_commits_yet_to_judge_is_named() {
    let mut env = Env::new("now-late");
    building(&mut env, "s1", "Invoices");
    assert!(now(&mut env).late.is_empty());
    let common = env.dir.join("clone").join(".git");
    std::fs::create_dir_all(&common).unwrap();
    std::fs::write(common.join("config"), "[remote \"origin\"]\n\turl = https://github.com/acme/acme-app.git\n")
        .unwrap();
    let entry = json!([{"kind": "outside", "gitdir": common, "dir": common.parent(), "to": "a".repeat(40),
        "seen": "2026-11-03T10:00:00.000Z"}]);
    let key = format!("claims.unjudged.{}", common.display());
    env.as_(&human(), |tx, _| tx.set_meta(&key, &entry.to_string()));
    let n = now(&mut env);
    assert_eq!(n.late, vec!["acme-app".to_string()]);
    assert!(n.summary.contains("Late commits in acme-app"), "{}", n.summary);
}

/// A lane waiting on the owner says so by the decision's id, never the words of the ask.
#[test]
fn a_lane_waiting_on_the_owner_names_the_decision_not_its_words() {
    let mut env = Env::new("now-owner");
    let work = building(&mut env, "s1", "Invoices");
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "the vendor's secret pricing tier".into(),
        ask: "pick a tier".into(),
        unblocks: "the invoices".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(work),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    let lane = &now(&mut env).outcomes[0].lanes[0];
    assert_eq!(lane.state, LaneState::Waiting);
    assert_eq!(lane.line, format!("Waiting on the owner ({})", d.id));
    assert!(!lane.line.contains("vendor"), "{}", lane.line);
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

/// Session `sid` reserved `path` in the clone whose objects are `objects`, for no item.
fn claim_in(env: &mut Env, sid: &str, path: &str, objects: &str) {
    let data = json!({"repo": "acme-app", "branch": "b", "path": path, "by": "edit", "dir": format!("/w/{sid}"),
        "objects": objects, "head": "h", "tree": "t"});
    env.as_(&session(sid), |tx, ctx| {
        let ev = ctx.event(ty::CLAIM_TAKE).subject(format!("file:acme-app:{path}")).data(data);
        let take = ops::emit(tx, ctx, ev)?.expect("taken");
        let res = file_claim::held::parse(&take).expect("a reservation");
        file_claim::held::settle(tx, ctx, &res, &file_claim::Settle::Land(None))
    });
}

/// A member on two items with a wait and a reservation that name no item: they are shown once, for the member, not
/// copied onto each item's lane (S13).
#[test]
fn facts_that_name_no_item_are_shown_once_for_their_member() {
    let mut env = Env::new("now-unscoped");
    let one = building(&mut env, "s1", "Invoices");
    let other = env.work("Totals");
    env.builder("s1", &other).unwrap();
    claim_in(&mut env, "s1", "src/shared.rs", "/w/.git/objects");
    let arm = Arm {
        trigger: Trigger::Timer { at: env.now().plus(Duration::from_secs(600)) },
        deadline: Duration::from_secs(3600),
        detached: true,
        then: None,
        fetched_at: None,
        pinned_by: None,
    };
    let probes = Probes::none(env.now());
    let w = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm, &probes));
    let v = serde_json::to_value(now(&mut env)).unwrap();
    for id in [&one, &other] {
        let lane = &v["outcomes"].as_array().unwrap().iter().find(|o| o["work"] == id.as_str()).unwrap()["lanes"][0];
        assert_eq!(lane["waits"], json!([]), "{id}: {lane}");
        assert_eq!(lane["files"], json!([]), "{id}: {lane}");
    }
    let member = &v["members"][0];
    assert_eq!(member["waits"][0]["id"], w.id.as_str(), "{v}");
    assert_eq!(member["files"], json!(["src/shared.rs"]), "{v}");
}
