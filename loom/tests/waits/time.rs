//! Deadlines, wait ids, the inbox, the sweep and cancelling.

use std::time::Duration;

use loom::cli::core::run::Heartbeat;
use loom::domain::event::ty;
use loom::domain::model::Source;
use loom::domain::ops::{self, wait};
use loom::store::{EventQuery, Store};

use super::common::{Env, human, session};
use super::{Fake, arm, arm_as, settle};
use wait::{Arm, Probes, Trigger, WaitState};

/// A wait whose end could not be recorded fires on a probe taken by its deadline, never on one taken after it.
#[test]
fn an_unrecorded_end_fires_only_on_a_probe_by_the_deadline() {
    let mut env = Env::new("waits-unrecorded-deadline");
    env.start_session("s1");
    let fake = Fake::default();
    let a = Arm { deadline: Duration::from_secs(60), ..arm(Trigger::Process { pid: 4242 }) };
    let w = arm_as(&mut env, "s1", a, &fake);
    fake.exited.set(true);
    let at_deadline = Probes::take([&w.trigger], &fake, w.deadline);
    let fired = wait::fired_unrecorded(&w, &at_deadline).expect("exited by the deadline");
    assert_eq!((fired.state, fired.ended_at), (WaitState::Fired, Some(w.deadline)));
    let late = Probes::take([&w.trigger], &fake, w.deadline.plus(Duration::from_millis(1)));
    assert!(wait::fired_unrecorded(&w, &late).is_none(), "a probe after the deadline is a timeout");
}

/// A trigger counts by when it happened: a timer due after the deadline, or a port sampled listening only after it,
/// is a timeout however late the settle; an answer recorded before the deadline fires even when settled after.
#[test]
fn a_trigger_after_the_deadline_is_a_timeout_and_one_before_it_fires_however_late_it_is_settled() {
    let mut env = Env::new("waits-deadline-order");
    env.start_session("s1");
    let fake = Fake::default();
    let minute = Duration::from_secs(60);
    let late_timer = Arm { deadline: minute, ..arm(Trigger::Timer { at: env.now().plus(2 * minute) }) };
    let timer = arm_as(&mut env, "s1", late_timer, &fake).id;
    let port = arm_as(&mut env, "s1", arm(Trigger::Port { port: 8080 }), &fake).id;
    let d = super::messages::ask(&mut env, "s1");
    let ask = arm_as(&mut env, "s1", arm(Trigger::Ask { decision: d.clone() }), &fake).id;

    env.advance(10);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "east"));
    env.advance(55);
    fake.listening.set(true);
    assert_eq!(settle(&mut env, "s1", &timer, &fake).state, WaitState::TimedOut, "due after its deadline");
    assert_eq!(settle(&mut env, "s1", &port, &fake).state, WaitState::TimedOut, "seen listening only after it");
    assert_eq!(settle(&mut env, "s1", &ask, &fake).state, WaitState::Fired, "answered before it");
}

/// A wait nobody settled stays unsettled however old: listed, swept, and timed out by the sweep. The sweep records
/// its end as the waiter's (its session and run), and as its session's inbox item.
#[test]
fn a_wait_nobody_settled_is_never_forgotten() {
    let mut env = Env::new("waits-forgotten");
    let run = env.start_session("s1");
    let week = Arm { deadline: wait::DEADLINE_MAX, detached: true, ..arm(Trigger::Port { port: 1 }) };
    let w = arm_as(&mut env, "s1", week, &Fake::default());
    env.advance(7 * 24 * 60 + 1);
    let listed = env.db_read(|r| wait::unsettled(r, Some("s1")));
    assert_eq!(listed.iter().map(|w| w.id.as_str()).collect::<Vec<_>>(), [w.id.as_str()]);

    let now = env.now();
    env.as_(&human(), |tx, ctx| wait::sweep(tx, ctx, &Probes::none(now)));
    assert_eq!(env.db_read(|r| wait::get(r, &w.id)).state, WaitState::TimedOut);
    let end = env.db_read(|r| r.events(&EventQuery { kinds: vec![ty::WAIT_TIMEOUT.into()], ..Default::default() }));
    assert_eq!((end[0].session_id.as_deref(), end[0].run_id.as_deref()), (Some("s1"), Some(run.id.as_str())));
    assert_eq!(end[0].to_session.as_deref(), Some("s1"), "its session's inbox item");
}

/// A wait id names one wait however it is written, and anything else is refused, never a panic.
#[test]
fn a_wait_id_is_read_once_and_named_one_way() {
    let mut env = Env::new("waits-ids");
    env.start_session("s1");
    let w = arm_as(&mut env, "s1", arm(Trigger::Port { port: 1 }), &Fake::default());
    env.as_(&session("s1"), |tx, ctx| wait::cancel(tx, ctx, &w.id));
    let padded = w.id.replace("W-", "W-000");
    let seen = env.db_read(|r| wait::get(r, &padded));
    assert_eq!((seen.id, seen.state), (w.id.clone(), WaitState::Cancelled), "its end too, under the padded id");
    for bad in ["W--9223372036854775808", "W-0", "W-x", "7"] {
        let err = env.db.read(|r| wait::get(r, bad)).unwrap_err();
        assert_eq!(err.exit, 2, "{bad}: {}", err.message);
    }
}

/// A detached wait is settled when its session's inbox is read (`loom inbox`), and its end is an inbox item for that
/// session alone, which is what wakes it.
#[test]
fn a_detached_wait_reaches_its_session_through_the_inbox() {
    let mut env = Env::new("waits-detached");
    env.start_session("s1");
    env.start_session("s2");
    let soon = Trigger::Timer { at: env.now().plus(Duration::from_secs(120)) };
    let w = arm_as(&mut env, "s1", Arm { detached: true, ..arm(soon) }, &Fake::default());
    let inbox = |env: &mut Env, sid: &str| {
        let probes = Probes::none(env.now());
        env.as_(&session(sid), |tx, ctx| {
            wait::settle_session(tx, ctx, sid, &probes)?;
            ops::inbox::list(tx, ctx, sid)
        })
    };
    assert!(inbox(&mut env, "s1").is_empty());

    env.advance(3);
    let items = inbox(&mut env, "s1");
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(items[0].text.starts_with(&format!("{} fired: ", w.id)), "{}", items[0].text);
    assert!(inbox(&mut env, "s2").is_empty(), "another session's wait is not its mail");
}

#[test]
fn only_the_waiting_session_cancels_its_wait_and_nothing_waits_more_than_a_week() {
    let mut env = Env::new("waits-cancel");
    env.start_session("s1");
    env.start_session("s2");
    let w = arm_as(&mut env, "s1", arm(Trigger::Port { port: 1 }), &Fake::default());
    let other = env.try_as(&session("s2"), Source::Cli, |tx, ctx| wait::cancel(tx, ctx, &w.id));
    assert!(other.unwrap_err().message.contains("another session's wait"));
    let mine = env.as_(&session("s1"), |tx, ctx| wait::cancel(tx, ctx, &w.id));
    assert_eq!(mine.state, WaitState::Cancelled);
    assert!(env.db_read(|r| wait::unsettled(r, Some("s1"))).is_empty());

    let too_long = Arm { deadline: Duration::from_secs(8 * 86_400), ..arm(Trigger::Port { port: 1 }) };
    let probes = Probes::none(env.now());
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| wait::arm(tx, ctx, too_long, &probes));
    assert_eq!(refused.unwrap_err().exit, 2, "a week at most");
}

/// A wait record this loom can't read stops nothing (review S59): a kind a newer loom armed is listed, swept and
/// cancelled like any other, and a broken record is left out of the inbox read and the sweep.
#[test]
fn a_wait_this_loom_cannot_read_stops_no_inbox_sweep_or_cancel() {
    let mut env = Env::new("waits-unreadable");
    env.start_session("s1");
    let deadline = env.now().plus(Duration::from_secs(3600));
    let raw = |env: &mut Env, trigger: serde_json::Value| {
        let data = serde_json::json!({"trigger": trigger, "deadline": deadline, "detached": true});
        let armed =
            env.as_(&session("s1"), |tx, ctx| ops::emit(tx, ctx, ctx.event(ty::WAIT_ARM).subject("x").data(data)));
        format!("W-{}", armed.unwrap().seq)
    };
    let newer = raw(&mut env, serde_json::json!({"on": "deploy", "env": "prod"}));
    raw(&mut env, serde_json::json!({"on": "port"}));
    let soon = Trigger::Timer { at: env.now().plus(Duration::from_secs(60)) };
    let mine = arm_as(&mut env, "s1", Arm { detached: true, ..arm(soon) }, &Fake::default());

    let listed: Vec<String> = env.db_read(|r| wait::unsettled(r, Some("s1"))).into_iter().map(|w| w.id).collect();
    assert_eq!(listed, [newer.clone(), mine.id.clone()], "the broken record is left out");
    env.advance(2);
    let probes = Probes::none(env.now());
    let items = env.as_(&session("s1"), |tx, ctx| {
        wait::settle_session(tx, ctx, "s1", &probes)?;
        ops::inbox::list(tx, ctx, "s1")
    });
    assert_eq!(items.len(), 1, "its own wait still reaches it: {items:?}");
    env.as_(&human(), |tx, ctx| wait::sweep(tx, ctx, &probes));
    assert_eq!(env.as_(&session("s1"), |tx, ctx| wait::cancel(tx, ctx, &newer)).state, WaitState::Cancelled);
}

/// A blocking wait's heartbeat runs on loom's clock (review S60): a beat is due each minute of loom's time, and a
/// run that beats through a wait longer than a call may take is not lost, where one that does not beat is.
#[test]
fn a_blocking_wait_beats_its_run_on_looms_clock() {
    let mut env = Env::new("waits-heartbeat");
    env.start_session("s1");
    let w = env.work("Waits long");
    let run = env.builder("s1", &w).unwrap();
    let mut heartbeat = Heartbeat::start(env.now());
    env.clock.advance(Duration::from_secs(59));
    assert!(!heartbeat.due(env.now()));
    env.clock.advance(Duration::from_secs(1));
    assert!(heartbeat.due(env.now()));

    for _ in 0..121 {
        env.advance(1);
        if heartbeat.due(env.now()) {
            env.as_(&session("s1"), |tx, ctx| ops::run::heartbeat(tx, ctx, &run.id));
        }
    }
    let seen = env.db_read(|r| r.run(&run.id)).unwrap().last_seen_at;
    assert_eq!(seen, env.now(), "the last beat moved its run");
    assert!(env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx)).is_empty(), "two hours of beats: not lost");
    env.advance(121);
    let lost = env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx));
    assert_eq!(lost.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [run.id.as_str()], "no beat: lost");
}
