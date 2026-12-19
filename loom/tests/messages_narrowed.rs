//! Messages narrowed (CER-901 step 1.5): agents write no status, a handoff is accepted with a readback, an ask
//! repeated while unanswered is the same op, and a copy whose session went away ends with a stated reason. Each
//! test is one rule's table.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::msg::{Kind, Post};
use loom::domain::ops::{self, msg, room};
use loom::error::Result;
use loom::store::EventQuery;

/// s1 named acme-12 and s2 named acme-a0, both live.
fn two_named(name: &str) -> Env {
    let mut env = Env::new(name);
    for (sid, name) in [("s1", "acme-12"), ("s2", "acme-a0")] {
        env.start_session(sid);
        env.as_(&session(sid), |tx, ctx| ops::claim::name_session(tx, ctx, None, name));
    }
    env
}

fn post(env: &mut Env, who: &Caller, kind: Kind, to: &str, text: &str) -> Result<msg::Sent> {
    let p = Post { kind, to: Some(to.into()), text: text.into(), ..Default::default() };
    env.try_as(who, Source::Cli, |tx, ctx| msg::post(tx, ctx, &p))
}

fn events(env: &mut Env, kind: &str) -> Vec<Event> {
    env.db.read(|r| r.events(&EventQuery { kinds: vec![kind.into()], ..Default::default() })).unwrap()
}

#[test]
fn agents_write_no_status_messages() {
    let mut env = two_named("narrowed-status");
    let w = env.work("Invoices");
    env.subagent("s1", "a1", &w);
    let owner = human();
    let rows: [(&str, Caller, Kind, bool); 6] = [
        ("a session's agent telling", session("s1"), Kind::Fyi, false),
        ("a subagent telling", agent("s1", "a1"), Kind::Fyi, false),
        ("a session's agent asking", session("s1"), Kind::Request, true),
        ("a subagent asking", agent("s1", "a1"), Kind::Request, true),
        ("the owner telling", owner.clone(), Kind::Fyi, true),
        ("the owner asking", owner, Kind::Request, true),
    ];
    for (name, who, kind, sent) in rows {
        let got = post(&mut env, &who, kind, "acme-a0", &format!("{name}: the build is green"));
        assert_eq!(got.is_ok(), sent, "{name}: {got:?}");
        if let Err(e) = got {
            assert_eq!(e.code, loom::error::ErrorCode::Refused, "{name}");
            for points_at in ["loom room now", "loom work block", "loom room ask", "loom room handoff"] {
                assert!(e.message.contains(points_at), "{name}: the refusal names `{points_at}`: {}", e.message);
            }
        }
    }
}

/// s1 hands item `w` to acme-a0.
fn handoff(env: &mut Env, w: &str) -> String {
    let p = Post {
        kind: Kind::Handoff,
        to: Some("acme-a0".into()),
        text: "Invoices are yours: the totals page is half built on cer-1-totals".into(),
        work: Some(w.into()),
        ..Default::default()
    };
    env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &p)).id
}

#[test]
fn a_handoff_is_accepted_with_a_readback() {
    let rows: [(&str, Option<&str>, bool); 5] = [
        ("no readback", None, false),
        ("a bare ack", Some("ok, got it"), false),
        ("the handoff's own words", Some("Invoices are yours: the totals page is half built on cer-1-totals"), false),
        ("too short to say what was taken on", Some("taking invoices now"), false),
        ("its own words", Some("I take Invoices: finish the totals page on cer-1-totals, then its PR"), true),
    ];
    for (n, (name, readback, accepted)) in rows.into_iter().enumerate() {
        let mut env = two_named(&format!("narrowed-readback-{n}"));
        let w = env.work("Invoices");
        let id = handoff(&mut env, &w);
        let got = env.try_as(&session("s2"), Source::Cli, |tx, ctx| room::ack(tx, ctx, &id, readback));
        assert_eq!(got.is_ok(), accepted, "{name}: {:?}", got.as_ref().err());
        match got {
            Ok(a) => {
                let sent = env.db.read(|r| msg::original(r, &a.sent.id)).unwrap();
                assert_eq!(sent.data["text"], readback.unwrap(), "{name}");
                assert_eq!(sent.data["detail"]["readback"], true, "{name}");
            }
            Err(e) => assert!(e.message.contains("in your own words"), "{name}: {}", e.message),
        }
    }
}

#[test]
fn an_ask_repeated_while_unanswered_is_the_same_message() {
    let words = "is cer-1-totals ready for review?";
    let rows: [(&str, u64, bool, bool); 4] = [
        ("again a minute later", 1, false, true),
        ("again two days later, still unanswered", 2 * 24 * 60, false, true),
        ("again after it was answered, two hours later", 120, true, false),
        ("again after it was answered, a minute later", 1, true, true),
    ];
    for (n, (name, after, answered, same)) in rows.into_iter().enumerate() {
        let mut env = two_named(&format!("narrowed-repeat-{n}"));
        let first = post(&mut env, &session("s1"), Kind::Request, "acme-a0", words).unwrap();
        if answered {
            let p =
                Post { kind: Kind::Reply, reply_to: Some(first.id.clone()), text: "yes".into(), ..Default::default() };
            env.as_(&session("s2"), |tx, ctx| msg::post(tx, ctx, &p));
        }
        env.advance(after);
        let again = post(&mut env, &session("s1"), Kind::Request, "acme-a0", words).unwrap();
        assert_eq!(again.id == first.id, same, "{name}: {} then {}", first.id, again.id);
        if same {
            assert!(again.note.as_deref().unwrap_or_default().contains("not sent again"), "{name}: {again:?}");
        }
    }
}

/// What the room recorded about copies that never reached their session: (message, session, reason, held for).
fn ends(env: &mut Env) -> Vec<(String, String, String, Option<String>)> {
    events(env, ty::MSG_UNDELIVERABLE)
        .into_iter()
        .map(|e| {
            let s = |k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::to_string);
            (
                e.subject.unwrap_or_default(),
                s("session").unwrap_or_default(),
                s("reason").unwrap_or_default(),
                s("held_for"),
            )
        })
        .collect()
}

/// The texts of the copies session `sid` got from loom itself.
fn told(env: &mut Env, sid: &str) -> Vec<String> {
    events(env, ty::MSG_RECEIVED)
        .into_iter()
        .filter(|e| e.to_session.as_deref() == Some(sid) && e.data["from_session"].is_null())
        .filter_map(|e| e.data["text"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn a_copy_whose_session_ended_says_why_and_its_sender_is_told() {
    let mut env = two_named("narrowed-ended");
    let ask = post(&mut env, &session("s1"), Kind::Request, "acme-a0", "can you review cer-1-totals?").unwrap();
    env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None));
    let got = ends(&mut env);
    assert_eq!(got, vec![(ask.id.clone(), "s2".into(), "ended".into(), Some("acme-a0".into()))]);
    let notes = told(&mut env, "s1");
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains(&ask.id) && notes[0].contains("acme-a0"), "{}", notes[0]);

    // The next session to take the name gets it.
    env.start_session("s3");
    env.as_(&session("s3"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-a0"));
    let inbox = env.db.read(|r| msg::undelivered(r, "s3")).unwrap();
    assert_eq!(inbox.iter().filter(|e| e.data["msg"] == ask.id.as_str()).count(), 1);
}

#[test]
fn what_ends_with_a_session_and_who_is_told() {
    // (name, sender, read before the end, ends recorded, who is told: s1, the owner, or nobody)
    let rows: [(&str, Option<Caller>, bool, usize, &str); 4] = [
        ("an agent's unread ask", Some(session("s1")), false, 1, "s1"),
        ("an agent's ask read in time", Some(session("s1")), true, 0, "nobody"),
        ("the owner's unread message", Some(human()), false, 1, "owner"),
        ("loom's own unread notice", None, false, 1, "nobody"),
    ];
    for (n, (name, sender, read, ended, who)) in rows.into_iter().enumerate() {
        let mut env = two_named(&format!("narrowed-ends-{n}"));
        let id = match sender {
            Some(who) => post(&mut env, &who, Kind::Request, "acme-a0", "can you take a look?").unwrap().id,
            None => {
                let p = Post { to: Some("acme-a0".into()), text: "loom: an overlap".into(), ..Default::default() };
                env.as_(&human(), |tx, ctx| msg::post(tx, &ops::gate::loom_ctx(tx, ctx)?, &p)).id
            }
        };
        if read {
            let seen = vec![id.clone()];
            env.as_(&session("s2"), |tx, ctx| msg::mark_seen(tx, ctx, &msg::Member::main("s2"), &seen).map(drop));
        }
        env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None));
        assert_eq!(ends(&mut env).len(), ended, "{name}");
        let now = env.now();
        let owner: Vec<String> =
            env.db.read(|r| msg::system_for_owner(r, now)).unwrap().into_iter().map(|m| m.text).collect();
        let owner_told = owner.iter().any(|t| t.contains(&id) && t.contains("acme-a0"));
        let s1_told = told(&mut env, "s1").iter().any(|t| t.contains(&id));
        assert_eq!((s1_told, owner_told), (who == "s1", who == "owner"), "{name}: {owner:?}");
    }
}

#[test]
fn a_session_unreachable_for_the_owner_ends_its_copies_too() {
    let mut env = two_named("narrowed-unreachable");
    let ask = post(&mut env, &session("s1"), Kind::Request, "acme-a0", "can you review cer-1-totals?").unwrap();
    env.as_(&human(), |tx, ctx| ops::undeliverable::went_away(tx, ctx, "s2", ops::undeliverable::Gone::Unreachable));
    assert_eq!(
        ends(&mut env),
        vec![(ask.id, "s2".into(), "unreachable".into(), None)],
        "it may come back: nothing waits for its name"
    );
    env.as_(&human(), |tx, ctx| ops::undeliverable::went_away(tx, ctx, "s2", ops::undeliverable::Gone::Unreachable));
    assert_eq!(ends(&mut env).len(), 1, "a copy ends once");
    assert_eq!(told(&mut env, "s1").len(), 1, "its sender is told once");
}

#[test]
fn a_loom_notice_its_reader_has_not_read_is_not_copied_again() {
    let mut env = two_named("narrowed-notice");
    let notice = |env: &mut Env| {
        let p = Post { to: Some("acme-a0".into()), text: "loom: overlap in acme-app".into(), ..Default::default() };
        env.as_(&human(), |tx, ctx| msg::post(tx, &ops::gate::loom_ctx(tx, ctx)?, &p)).id
    };
    let copies = |env: &mut Env| env.db.read(|r| msg::undelivered(r, "s2")).unwrap().len();
    let first = notice(&mut env);
    notice(&mut env);
    assert_eq!(copies(&mut env), 1, "unread: the repeat is dropped");
    let seen = vec![first];
    env.as_(&session("s2"), |tx, ctx| msg::mark_seen(tx, ctx, &msg::Member::main("s2"), &seen).map(drop));
    notice(&mut env);
    assert_eq!(copies(&mut env), 1, "read: a new one is news");
}

#[test]
fn a_readback_needs_readback_words_words() {
    assert_eq!(room::READBACK_WORDS, 6, "the fewest words that say what was taken on");
    let words = |n: usize| ["I", "take", "Invoices", "and", "finish", "totals", "next"][..n].join(" ");
    for (n, accepted) in [(room::READBACK_WORDS - 1, false), (room::READBACK_WORDS, true)] {
        let mut env = two_named(&format!("narrowed-readback-words-{n}"));
        let w = env.work("Invoices");
        let id = handoff(&mut env, &w);
        let text = words(n);
        let got = env.try_as(&session("s2"), Source::Cli, |tx, ctx| room::ack(tx, ctx, &id, Some(&text)));
        assert_eq!(got.is_ok(), accepted, "{n} words: {text:?}");
    }
}
