//! Reply waits take the answer `room wait` takes, and only from what the waiter may read.

use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::msg::{self, Kind, Post};
use loom::domain::ops::request::{self, Status};
use loom::domain::ops::{self, desk, wait};

use super::common::{Env, human, session};
use super::{Fake, arm, arm_as, settle};
use wait::{Arm, Probes, Trigger, WaitState};

/// Session `sid` asks the owner a question; its D-n.
pub fn ask(env: &mut Env, sid: &str) -> String {
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Which region?".into(),
        ask: "east or west".into(),
        unblocks: "the deploy".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    env.as_(&session(sid), |tx, ctx| ops::decide::ask(tx, ctx, &ask)).id
}

fn post(env: &mut Env, sid: &str, p: Post) -> String {
    env.as_(&session(sid), |tx, ctx| msg::post(tx, ctx, &p)).id
}

fn reply(env: &mut Env, sid: &str, to: &str, text: &str) -> String {
    post(env, sid, Post { kind: Kind::Reply, reply_to: Some(to.into()), text: text.into(), ..Default::default() })
}

/// A request's accepted and running notes and the asker's own follow-up are no answer; the reply that answers it
/// is, and the wait names it under the message's one id however the waiter wrote it.
#[test]
fn a_reply_wait_takes_the_answer_not_progress_or_the_askers_follow_up() {
    let mut env = Env::new("waits-reply");
    env.start_session("s1");
    env.start_session("s2");
    let fake = Fake::default();
    let request = Post { kind: Kind::Request, to: Some("s2".into()), text: "rebase #77?".into(), ..Default::default() };
    let m = post(&mut env, "s1", request);
    let padded = m.replace("M-", "M-00");
    let w = arm_as(&mut env, "s1", arm(Trigger::Reply { message: padded }), &fake);
    assert_eq!(w.trigger, Trigger::Reply { message: m.clone() }, "one name for the message");

    env.as_(&session("s2"), |tx, ctx| request::advance(tx, ctx, &m, Status::Accepted, None));
    env.as_(&session("s2"), |tx, ctx| request::advance(tx, ctx, &m, Status::Running, None));
    reply(&mut env, "s1", &m, "also the docs, please");
    assert_eq!(settle(&mut env, "s1", &w.id, &fake).state, WaitState::Armed, "no answer yet");

    let answer = reply(&mut env, "s2", &m, "rebased and pushed");
    let fired = settle(&mut env, "s1", &w.id, &fake);
    assert_eq!(fired.state, WaitState::Fired);
    assert!(fired.found.unwrap().detail.starts_with(&format!("{answer} answers {m}")));
}

/// A waiter reads only what its session may read: arming on another session's desk message is refused as not found,
/// and the service sweep settles a wait with the waiter's eyes, never with a reply on someone else's desk.
#[test]
fn a_reply_wait_settles_with_the_waiters_eyes_even_in_the_service_sweep() {
    let mut env = Env::new("waits-reply-private");
    env.start_session("s1");
    env.start_session("s2");
    let fake = Fake::default();
    let private = env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, "a word to the owner", None, vec![])).id;
    let probes = Probes::none(env.now());
    let spying = Arm { detached: true, ..arm(Trigger::Reply { message: private }) };
    let refused = env.try_as(&session("s2"), Source::Cli, |tx, ctx| wait::arm(tx, ctx, spying, &probes));
    let refused = refused.unwrap_err();
    assert_eq!((refused.exit, refused.message.contains("no message")), (2, true), "as `room show`: {}", refused.message);

    let public = Post { to: Some("all".into()), text: "who has the invoices PR?".into(), ..Default::default() };
    let m = post(&mut env, "s1", public);
    let w = arm_as(&mut env, "s1", Arm { detached: true, ..arm(Trigger::Reply { message: m.clone() }) }, &fake);
    let on_desk = Post {
        kind: Kind::Reply,
        reply_to: Some(m.clone()),
        desk: Some("s2".into()),
        text: "mine, between us".into(),
        ..Default::default()
    };
    post(&mut env, "s2", on_desk);
    let sweep = |env: &mut Env| {
        let now = env.now();
        env.as_(&human(), |tx, ctx| wait::sweep(tx, ctx, &Probes::none(now)));
        env.db_read(|r| wait::get(r, &w.id))
    };
    assert_eq!(sweep(&mut env).state, WaitState::Armed, "a reply only s2's desk may read is not s1's answer");

    let open = reply(&mut env, "s2", &m, "mine");
    let fired = sweep(&mut env);
    assert!(fired.found.unwrap().detail.starts_with(&format!("{open} answers {m}")));
}
