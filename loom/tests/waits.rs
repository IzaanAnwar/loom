//! Waits: armed once, checked against loom's facts or the machine, fired once with no model call, never longer
//! than their deadline; a detached wait's end reaches its session's inbox, which wakes it.

mod common;

use std::cell::Cell;
use std::time::Duration;

use common::{Env, human, session};
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::wait::{Arm, Machine, Trigger, WaitState};
use loom::domain::ops::{self, wait};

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
    Arm { trigger, deadline: Duration::from_secs(3600), detached: false, then: Some("rebase and push".into()) }
}

fn pr(env: &Env, head: &str, ci: CiState, state: PrState) -> Pr {
    Pr {
        also_work: vec![],
        url: PR.into(),
        repo: "acme/acme-app".into(),
        number: 77,
        author_id: None,
        branch: Some("cer-1-invoices".into()),
        base: Some("main".into()),
        work_id: None,
        title: Some("Invoices".into()),
        state,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci,
        checks: serde_json::json!([{"name": "test", "conclusion": "FAILURE"}, {"name": "lint", "conclusion": "SUCCESS"}]),
        head_sha: Some(head.into()),
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail::default(),
    }
}

fn set_pr(env: &mut Env, head: &str, ci: CiState, state: PrState) {
    let p = pr(env, head, ci, state);
    env.as_(&human(), |tx, _| tx.upsert_pr(&p));
}

#[test]
fn ci_on_the_armed_head_fires_once_with_what_failed() {
    let mut env = Env::new("waits-ci");
    env.start_session("s1");
    set_pr(&mut env, "aaaaaaa1", CiState::Pending, PrState::Open);
    let ci = Trigger::Ci { pr: PR.into(), head: "aaaaaaa1".into() };
    let w = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm(ci), &Fake::default()));
    assert_eq!(w.state, WaitState::Armed, "CI is still running");
    let again = env.as_(&session("s1"), |tx, ctx| wait::settle(tx, ctx, &w.id, &Fake::default()));
    assert_eq!(again.state, WaitState::Armed, "nothing changed, nothing fires");

    set_pr(&mut env, "aaaaaaa1", CiState::Failure, PrState::Open);
    let fired = env.as_(&session("s1"), |tx, ctx| wait::settle(tx, ctx, &w.id, &Fake::default()));
    assert_eq!(fired.state, WaitState::Fired);
    let found = fired.found.unwrap();
    assert_eq!((found.outcome.as_str(), found.detail.as_str()), ("failure", "CI failed: test"));
    let ends =
        env.db_read(|r| r.events(&loom::store::EventQuery { subject: Some(w.id.clone()), ..Default::default() }));
    assert_eq!(ends.len(), 1, "one fire, however often it is settled again");
}

/// A trigger that already happened fires as it is armed (Weft WT2); a CI wait whose PR moved on fires as moved,
/// never with the CI of another head.
#[test]
fn a_wait_fires_at_once_when_its_trigger_already_happened_and_a_moved_head_ends_it() {
    let mut env = Env::new("waits-arrived");
    env.start_session("s1");
    set_pr(&mut env, "aaaaaaa1", CiState::Success, PrState::Open);
    let ci = Trigger::Ci { pr: PR.into(), head: "aaaaaaa1".into() };
    let w = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm(ci), &Fake::default()));
    assert_eq!((w.state, w.found.unwrap().outcome.as_str()), (WaitState::Fired, "success"));

    let old = Trigger::Ci { pr: PR.into(), head: "0000000".into() };
    let moved = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm(old), &Fake::default()));
    assert_eq!(moved.found.unwrap().outcome, "moved", "green CI on another head is not this head's");
}

#[test]
fn answers_replies_processes_ports_and_time_fire_their_waits() {
    let mut env = Env::new("waits-kinds");
    env.start_session("s1");
    let fake = Fake::default();
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Which region?".into(),
        ask: "east or west".into(),
        unblocks: "the deploy".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    let triggers = [
        Trigger::Ask { decision: d.id.clone() },
        Trigger::Process { pid: 4242 },
        Trigger::Port { port: 8080 },
        Trigger::Timer { at: env.now().plus(Duration::from_secs(600)) },
    ];
    let ids: Vec<String> =
        triggers.into_iter().map(|t| env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm(t), &fake)).id).collect();
    let states = |env: &mut Env, fake: &Fake| -> Vec<WaitState> {
        ids.iter().map(|id| env.as_(&session("s1"), |tx, ctx| wait::settle(tx, ctx, id, fake)).state).collect()
    };
    assert!(states(&mut env, &fake).iter().all(|s| *s == WaitState::Armed));

    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "east"));
    fake.exited.set(true);
    fake.listening.set(true);
    env.advance(10);
    assert!(states(&mut env, &fake).iter().all(|s| *s == WaitState::Fired));
    let asked = env.db_read(|r| wait::get(r, &ids[0]));
    assert_eq!(asked.found.unwrap().detail, "east");
}

#[test]
fn nothing_waits_past_its_deadline() {
    let mut env = Env::new("waits-deadline");
    env.start_session("s1");
    let far = Trigger::Timer { at: env.now().plus(Duration::from_secs(86_400)) };
    let w = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm(far), &Fake::default()));
    env.advance(61);
    let ended = env.as_(&session("s1"), |tx, ctx| wait::settle(tx, ctx, &w.id, &Fake::default()));
    assert_eq!(ended.state, WaitState::TimedOut);
    let too_long = Arm { deadline: Duration::from_secs(8 * 86_400), ..arm(Trigger::Port { port: 1 }) };
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| wait::arm(tx, ctx, too_long, &Fake::default()));
    assert_eq!(refused.unwrap_err().exit, 2, "a week at most");
}

/// A detached wait is checked when its session's inbox is read, and its fire is an inbox item for that session
/// alone, which is what wakes it.
#[test]
fn a_detached_wait_reaches_its_session_through_the_inbox() {
    let mut env = Env::new("waits-detached");
    env.start_session("s1");
    env.start_session("s2");
    let soon = Trigger::Timer { at: env.now().plus(Duration::from_secs(120)) };
    let detached = Arm { detached: true, ..arm(soon) };
    let w = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, detached, &Fake::default()));
    let inbox = |env: &mut Env, sid: &str| env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid));
    assert!(inbox(&mut env, "s1").is_empty());

    env.advance(3);
    let items = inbox(&mut env, "s1");
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(items[0].text.starts_with(&format!("{} fired: ", w.id)), "{}", items[0].text);
    assert!(inbox(&mut env, "s2").is_empty(), "another session's wait is not its mail");
}

#[test]
fn only_the_waiting_session_cancels_its_wait() {
    let mut env = Env::new("waits-cancel");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.as_(&session("s1"), |tx, ctx| wait::arm(tx, ctx, arm(Trigger::Port { port: 1 }), &Fake::default()));
    let other = env.try_as(&session("s2"), Source::Cli, |tx, ctx| wait::cancel(tx, ctx, &w.id));
    assert!(other.unwrap_err().message.contains("another session's wait"));
    let mine = env.as_(&session("s1"), |tx, ctx| wait::cancel(tx, ctx, &w.id));
    assert_eq!(mine.state, WaitState::Cancelled);
    let now = env.now();
    assert!(env.db_read(|r| wait::armed(r, now, Some("s1"))).is_empty());
}
