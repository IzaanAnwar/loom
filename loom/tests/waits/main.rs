//! Waits: armed once, checked against loom's facts or the machine, fired once with no model call, never for a
//! trigger after their deadline; a detached wait's end reaches its session's inbox, which wakes it.

mod clone;
#[path = "../common/mod.rs"]
mod common;
mod heads;
mod messages;
mod time;

use std::cell::Cell;
use std::time::Duration;

use common::{Env, human, session};
use loom::clock::Ts;
use loom::domain::model::*;
use loom::domain::ops::wait::{self, Arm, Machine, PinnedBy, Probes, Trigger, Wait, WaitState};
use serde_json::{Value, json};

const PR: &str = "https://github.com/acme/acme-app/pull/77";

/// A machine the test sets: whether process 4242 runs, whether port 8080 listens.
#[derive(Default)]
struct Fake {
    exited: Cell<bool>,
    listening: Cell<bool>,
}

impl Machine for Fake {
    fn is_running(&self, _: u32) -> bool {
        !self.exited.get()
    }
    fn is_listening(&self, _: u16) -> bool {
        self.listening.get()
    }
}

fn arm(trigger: Trigger) -> Arm {
    Arm {
        trigger,
        deadline: Duration::from_secs(3600),
        detached: false,
        then: Some("rebase and push".into()),
        fetched_at: None,
        pinned_by: None,
    }
}

/// Arms `a` as session `sid`, its process or port probed on `machine` first, as `loom wait` does.
fn arm_as(env: &mut Env, sid: &str, a: Arm, machine: &Fake) -> Wait {
    let probes = Probes::take([&a.trigger], machine, env.now());
    env.as_(&session(sid), |tx, ctx| wait::arm(tx, ctx, a, &probes))
}

/// Settles wait `id` as session `sid`, its process or port probed on `machine` now.
fn settle(env: &mut Env, sid: &str, id: &str, machine: &Fake) -> Wait {
    let trigger = env.db_read(|r| wait::get(r, id)).trigger;
    let probes = Probes::take([&trigger], machine, env.now());
    env.as_(&session(sid), |tx, ctx| wait::settle(tx, ctx, id, &probes))
}

/// A check as the sync stores it (`gh::snapshot::check_json`).
fn check(name: &str, state: &str, completed: Option<Ts>) -> Value {
    json!({"name": name, "state": state, "completed_at": completed})
}

/// The PR's row as a sync at `synced_at` writes it.
fn set_pr(env: &mut Env, head: &str, ci: CiState, checks: Vec<Value>, synced_at: Ts) {
    let p = Pr {
        also_work: vec![],
        url: PR.into(),
        repo: "acme/acme-app".into(),
        number: 77,
        author_id: None,
        branch: Some("item-1-invoices".into()),
        base: Some("main".into()),
        work_id: None,
        title: Some("Invoices".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci,
        checks: Value::Array(checks),
        head_sha: Some(head.into()),
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at,
        detail: PrDetail::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&p));
}

/// A CI wait on `head`, GitHub's head as fetched at `fetched_at`.
fn ci_wait(head: &str, fetched_at: Ts) -> Arm {
    pinned(Trigger::Ci { pr: PR.into(), head: head.into() }, fetched_at, PinnedBy::Github)
}

/// A PR wait armed on a fetch at `fetched_at`, its commit pinned `by`.
fn pinned(trigger: Trigger, fetched_at: Ts, by: PinnedBy) -> Arm {
    Arm { fetched_at: Some(fetched_at), pinned_by: Some(by), ..arm(trigger) }
}

/// CI finishes when every check on the head has an outcome: a failed lint while integration still runs is no end,
/// though GitHub's rollup already says failure.
#[test]
fn ci_waits_for_every_check_on_the_head_and_names_what_failed() {
    let mut env = Env::new("waits-ci");
    env.start_session("s1");
    let (now, fake) = (env.now(), Fake::default());
    let lint = check("lint", "failure", Some(now));
    set_pr(&mut env, "aaaaaaa1", CiState::Failure, vec![lint.clone(), check("integration", "pending", None)], now);
    let w = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", now), &fake);
    assert_eq!(w.state, WaitState::Armed, "integration still runs");

    env.advance(5);
    let done = env.now();
    set_pr(&mut env, "aaaaaaa1", CiState::Failure, vec![lint, check("integration", "success", Some(done))], done);
    let fired = settle(&mut env, "s1", &w.id, &fake);
    let found = fired.found.unwrap();
    assert_eq!((found.outcome.as_str(), found.detail.as_str()), ("failure", "CI failed: lint"));
    settle(&mut env, "s1", &w.id, &fake);
    let ends = env.db_read(|r| r.events(&loom::store::EventQuery { subject: Some(w.id.clone()), ..Default::default() }));
    assert_eq!(ends.len(), 1, "one fire, however often it is settled again");
}

/// A trigger that already happened fires as it is armed (Weft WT2); a CI wait whose PR moved on fires as moved,
/// never with the CI of another head.
#[test]
fn a_wait_fires_at_once_when_its_trigger_already_happened_and_a_moved_head_ends_it() {
    let mut env = Env::new("waits-arrived");
    env.start_session("s1");
    let (now, fake) = (env.now(), Fake::default());
    set_pr(&mut env, "aaaaaaa1", CiState::Success, vec![check("test", "success", Some(now))], now);
    let w = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", now), &fake);
    assert_eq!((w.state, w.found.unwrap().outcome.as_str()), (WaitState::Fired, "success"));

    let other = pinned(Trigger::Ci { pr: PR.into(), head: "0000000".into() }, now, PinnedBy::Flag);
    let moved = arm_as(&mut env, "s1", other, &fake);
    assert_eq!(moved.state, WaitState::Armed, "green CI on another head is not this head's");
    env.clock.advance(wait::HEAD_SETTLE);
    let settled = env.now();
    set_pr(&mut env, "aaaaaaa1", CiState::Success, vec![check("test", "success", Some(now))], settled);
    assert_eq!(settle(&mut env, "s1", &moved.id, &fake).found.unwrap().outcome, "moved");
}

/// A PR wait never arms without a fresh read from GitHub (review S56): loom's stored row may name a head the branch
/// has left, and the first fresh read would then report a move made before the wait. Armed on a fresh read, it is
/// judged only on rows synced since (what `loom serve` fetches for the PRs waits watch).
#[test]
fn a_pr_wait_arms_only_on_a_fresh_read_and_reads_only_rows_since() {
    let mut env = Env::new("waits-fresh");
    env.start_session("s1");
    let (then, fake) = (env.now(), Fake::default());
    set_pr(&mut env, "aaaaaaa1", CiState::Success, vec![check("test", "success", Some(then))], then);
    env.advance(30);
    let unfetched = arm(Trigger::Head { pr: PR.into(), head: "aaaaaaa1".into() });
    let probes = Probes::none(env.now());
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| wait::arm(tx, ctx, unfetched, &probes));
    assert_eq!(refused.unwrap_err().exit, 3, "GitHub unread: nothing is armed");
    assert!(env.db_read(|r| wait::unsettled(r, Some("s1"))).is_empty());

    let fetched = env.now();
    let w = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", fetched), &fake);
    assert_eq!(w.state, WaitState::Armed, "a row from before the wait proves nothing");
    assert_eq!(env.db_read(wait::pr_targets), vec![PR.to_string()], "the sweep fetches what waits watch");

    env.advance(1);
    let fetched = env.now();
    set_pr(&mut env, "aaaaaaa1", CiState::Success, vec![check("test", "success", Some(then))], fetched);
    assert_eq!(settle(&mut env, "s1", &w.id, &fake).state, WaitState::Fired);
    assert!(env.db_read(wait::pr_targets).is_empty());
}

#[test]
fn answers_processes_ports_and_time_fire_their_waits() {
    let mut env = Env::new("waits-kinds");
    env.start_session("s1");
    let fake = Fake::default();
    let d = messages::ask(&mut env, "s1");
    let triggers = [
        Trigger::Ask { decision: d.clone() },
        Trigger::Process { pid: 4242 },
        Trigger::Port { port: 8080 },
        Trigger::Timer { at: env.now().plus(Duration::from_secs(600)) },
    ];
    let ids: Vec<String> = triggers.into_iter().map(|t| arm_as(&mut env, "s1", arm(t), &fake).id).collect();
    let states = |env: &mut Env, fake: &Fake| -> Vec<WaitState> {
        ids.iter().map(|id| settle(env, "s1", id, fake).state).collect()
    };
    assert!(states(&mut env, &fake).iter().all(|s| *s == WaitState::Armed));

    env.as_(&human(), |tx, ctx| loom::domain::ops::decide::answer(tx, ctx, &d, "east"));
    fake.exited.set(true);
    fake.listening.set(true);
    env.advance(10);
    assert!(states(&mut env, &fake).iter().all(|s| *s == WaitState::Fired));
    assert_eq!(env.db_read(|r| wait::get(r, &ids[0])).found.unwrap().detail, "east");
}

/// A CI wait ends, and says so, when its PR merges or closes.
#[test]
fn a_ci_wait_ends_when_its_pr_merges_or_closes_and_says_so() {
    for (state, outcome) in [(PrState::Merged, "merged"), (PrState::Closed, "closed")] {
        let mut env = Env::new(&format!("waits-ci-{outcome}"));
        env.start_session("s1");
        let (now, fake) = (env.now(), Fake::default());
        set_pr(&mut env, "aaaaaaa1", CiState::Pending, vec![check("test", "pending", None)], now);
        let w = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", now), &fake);
        assert_eq!(w.state, WaitState::Armed);
        env.advance(1);
        let at = env.now();
        set_pr(&mut env, "aaaaaaa1", CiState::Pending, vec![check("test", "pending", None)], at);
        env.as_(&human(), |tx, _| {
            let mut p = tx.pr(PR)?.unwrap();
            p.state = state;
            tx.upsert_pr(&p)
        });
        let found = settle(&mut env, "s1", &w.id, &fake).found.unwrap();
        assert_eq!(found.outcome, outcome);
        assert!(found.detail.contains(&format!("{PR} {outcome}")), "{}", found.detail);
    }
}

/// A sync ends the waits on the PRs it read, even when the `loom wait` that armed them is gone.
#[test]
fn a_sync_ends_waits_whose_waiter_is_gone() {
    let mut env = Env::new("waits-ci-synced");
    env.start_session("s1");
    let (now, fake) = (env.now(), Fake::default());
    set_pr(&mut env, "aaaaaaa1", CiState::Pending, vec![check("test", "pending", None)], now);
    let w = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", now), &fake);
    assert_eq!(w.state, WaitState::Armed);

    env.advance(5);
    let at = env.now();
    let node = json!({
        "id": "PR_77", "number": 77, "title": "Invoices", "url": PR, "state": "MERGED", "isDraft": false,
        "createdAt": "2026-11-03T09:00:00Z", "mergedAt": at, "closedAt": at, "headRefName": "item-1-invoices",
        "headRefOid": "aaaaaaa1", "baseRefName": "main", "author": {"login": "owner-login", "__typename": "User"},
        "mergeCommit": {"oid": "m3rg3d0000"},
        "commits": {"nodes": [{"commit": {"oid": "aaaaaaa1", "statusCheckRollup": null}}]}
    });
    let resp: loom::gh::node::Response = serde_json::from_value(json!({"data": {"r0": {
        "nameWithOwner": "acme/acme-app", "databaseId": 101, "pullRequest": node}}}))
    .unwrap();
    sync_read(&mut env, &resp, at, Some(PR));
    let ended = env.db_read(|r| wait::get(r, &w.id));
    assert_eq!(ended.state, WaitState::Fired, "ended by the sync itself, with no settle call");
    assert_eq!(ended.found.unwrap().outcome, "merged");
}

/// Applies a GitHub read made at `at`, as `loom sync gh` does.
fn sync_read(env: &mut Env, resp: &loom::gh::node::Response, at: Ts, only: Option<&str>) {
    let renames = loom::gh::sync::prefetch(&env.cfg.gh, &env.cfg.me.logins(), resp, at);
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, resp, &renames, at, only));
}

/// A sync times out every wait past its deadline, of any kind, though nothing else settles it.
#[test]
fn a_sync_times_out_waits_past_their_deadline() {
    let mut env = Env::new("waits-synced-deadline");
    env.start_session("s1");
    let fake = Fake::default();
    let later = Trigger::Timer { at: env.now().plus(Duration::from_secs(7200)) };
    let w = arm_as(&mut env, "s1", Arm { deadline: Duration::from_secs(600), ..arm(later) }, &fake);
    assert_eq!(w.state, WaitState::Armed);
    env.advance(11);
    let empty: loom::gh::node::Response = serde_json::from_value(json!({"data": {"open": {"nodes": []}}})).unwrap();
    let at = env.now();
    sync_read(&mut env, &empty, at, None);
    assert_eq!(env.db_read(|r| wait::get(r, &w.id)).state, WaitState::TimedOut);
}

/// A CI wait held by a required check that never reports ends as held once its checks are done for a while.
#[test]
fn a_ci_wait_held_on_a_missing_required_check_ends_as_held() {
    let mut env = Env::new("waits-ci-held");
    env.start_session("s1");
    let (now, fake) = (env.now(), Fake::default());
    let hold = |env: &mut Env, at: Ts| {
        set_pr(env, "aaaaaaa1", CiState::Pending, vec![check("lint", "success", Some(now))], at);
        env.as_(&human(), |tx, _| {
            let mut p = tx.pr(PR)?.unwrap();
            p.detail.ci_hold = Some("required checks not reported yet: e2e".into());
            p.detail.ci_blocked = true;
            p.detail.ci_slow_check = true;
            tx.upsert_pr(&p)
        });
    };
    hold(&mut env, now);
    let w = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", now), &fake);
    assert_eq!(w.state, WaitState::Armed);
    env.advance(5);
    let at = env.now();
    hold(&mut env, at);
    assert_eq!(settle(&mut env, "s1", &w.id, &fake).state, WaitState::Armed, "a required check may still come");
    env.advance(6);
    let at = env.now();
    hold(&mut env, at);
    let found = settle(&mut env, "s1", &w.id, &fake).found.unwrap();
    assert_eq!(found.outcome, "held");
    assert!(found.detail.contains("required checks not reported yet: e2e"), "{}", found.detail);
    assert!(found.detail.contains("arm `loom wait ci` again"), "a held wait isn't final: {}", found.detail);
}

/// A CI wait held on a person (a workflow run awaiting approval) ends as held without asking to wait again.
#[test]
fn a_ci_wait_held_on_an_approval_does_not_ask_to_wait_again() {
    let mut env = Env::new("waits-ci-held-approval");
    env.start_session("s1");
    let (now, fake) = (env.now(), Fake::default());
    let hold = |env: &mut Env, at: Ts| {
        set_pr(env, "aaaaaaa1", CiState::Pending, vec![check("lint", "success", Some(now))], at);
        env.as_(&human(), |tx, _| {
            let mut p = tx.pr(PR)?.unwrap();
            p.detail.ci_hold = Some("1 workflow waiting for approval to run".into());
            p.detail.ci_blocked = true;
            tx.upsert_pr(&p)
        });
    };
    hold(&mut env, now);
    let w = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", now), &fake);
    env.advance(11);
    let at = env.now();
    hold(&mut env, at);
    let found = settle(&mut env, "s1", &w.id, &fake).found.unwrap();
    assert_eq!(found.outcome, "held");
    assert!(!found.detail.contains("arm `loom wait ci` again"), "{}", found.detail);
}

/// A cancelled CI run ends a CI wait as cancelled, never as a failure or a pass.
#[test]
fn a_cancelled_ci_run_is_reported_as_cancelled() {
    let mut env = Env::new("waits-ci-cancelled");
    env.start_session("s1");
    let (now, fake) = (env.now(), Fake::default());
    let cancelled =
        |name: &str| json!({"name": name, "state": "failure", "conclusion": "cancelled", "completed_at": now});
    let jobs = vec![cancelled("Plan ent-prod"), cancelled("Plan access")];
    set_pr(&mut env, "aaaaaaa1", CiState::Failure, jobs.clone(), now);
    let found = arm_as(&mut env, "s1", ci_wait("aaaaaaa1", now), &fake).found.unwrap();
    assert_eq!(
        (found.outcome.as_str(), found.detail.as_str()),
        ("cancelled", "CI cancelled: Plan ent-prod, Plan access")
    );

    let mut mixed = jobs;
    mixed.push(check("lint", "failure", Some(now)));
    set_pr(&mut env, "bbbbbbb2", CiState::Failure, mixed, now);
    let found = arm_as(&mut env, "s1", ci_wait("bbbbbbb2", now), &fake).found.unwrap();
    assert_eq!(found.outcome, "failure", "a real failure beside a cancelled job is a failure");
}
