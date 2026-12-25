mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::msg::{HandoffDetail, Kind, Member, Post};
use loom::domain::ops::{self, msg, room};
use loom::store::{Reader, Store};

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn two_sessions(name: &str) -> Env {
    let mut env = Env::new(name);
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-12"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-a0"));
    env
}

fn ask(env: &mut Env, from: &Caller, to: &str, text: &str) -> String {
    let p = Post { kind: Kind::Request, to: Some(to.into()), text: text.into(), ..Default::default() };
    env.as_(from, |tx, ctx| msg::post(tx, ctx, &p)).id
}

#[test]
fn a_reply_answers_its_request_and_reaches_the_asker() {
    let mut env = two_sessions("room-reply");
    let id = ask(&mut env, &session("s1"), "acme-a0", "send me the final heads");
    let unread = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false));
    assert_eq!(unread[0].kind, Kind::Request);
    assert!(msg::line(&unread[0]).contains(&format!("loom room reply --to {id}")), "{}", msg::line(&unread[0]));

    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    let s1 = who.members.iter().find(|m| m.handle == "acme-12").unwrap();
    assert!(s1.waiting_on.iter().any(|w| w.starts_with(&format!("reply to {id}"))), "{:?}", s1.waiting_on);
    let s2 = who.members.iter().find(|m| m.handle == "acme-a0").unwrap();
    assert_eq!(s2.owes.len(), 1);

    let reply = Post {
        kind: Kind::Reply,
        reply_to: Some(id.clone()),
        text: "app 3f2a1c, cm 9e0b7d".into(),
        ..Default::default()
    };
    let sent = env.as_(&session("s2"), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(sent.recipients, vec!["s1".to_string()], "a reply goes to whoever asked");
    let got = env.as_(&session("s1"), |tx, ctx| room::take_reply(tx, ctx, &id)).unwrap();
    assert_eq!(got.text, "app 3f2a1c, cm 9e0b7d");
    assert_eq!(got.reply_to.as_deref(), Some(id.as_str()));
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false)).is_empty(), "the waiter saw it");
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    assert!(who.members.iter().all(|m| m.waiting_on.is_empty() && m.owes.is_empty()));

    let view = read(&mut env, |r, ctx| room::show(r, ctx, &id));
    assert_eq!(view.replies.len(), 1);
    assert_eq!(view.receipts.len(), 1);
    assert!(view.receipts[0].seen_at.is_none(), "s2 hasn't been shown it yet");
}

#[test]
fn a_subagent_is_addressable_and_its_mail_falls_back_to_its_session() {
    let mut env = two_sessions("room-agent");
    let w = env.work("room");
    let run = env.subagent("s2", "ag-77aa88bb", &w);
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    let handle = &who.members.iter().find(|m| m.agent_id.as_deref() == Some("ag-77aa88bb")).unwrap().handle;
    assert_eq!(handle, "acme-a0/builder-1");
    let by_name = env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, "acme-a0/builder-1", "by its name"));
    assert_eq!(by_name.recipients, vec!["s2/ag-77aa88bb".to_string()]);

    let id = ask(&mut env, &session("s1"), "acme-a0/builder", "which test fails?");
    let sub = Member { session: "s2".into(), agent: Some("ag-77aa88bb".into()) };
    assert_eq!(read(&mut env, |r, ctx| msg::list_for(r, ctx.now, &sub, false)).len(), 2, "by name and by type");
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false)).is_empty(), "not the main agent's");

    // The subagent answers the other session directly, and speaks to its parent.
    let reply = Post { kind: Kind::Reply, reply_to: Some(id.clone()), text: "room::ack".into(), ..Default::default() };
    let sent = env.as_(&agent("s2", "ag-77aa88bb"), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(sent.recipients, vec!["s1".to_string()]);
    let up = env.as_(&agent("s2", "ag-77aa88bb"), |tx, ctx| msg::send(tx, ctx, "parent", "halfway"));
    assert_eq!(up.recipients, vec!["s2".to_string()], "a subagent reaches its own session");
    let from = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false));
    assert_eq!(from[0].from_name.as_deref(), Some("acme-a0/builder-1"));

    // A message that reached the subagent after it finished is its session's.
    let late = ask(&mut env, &session("s1"), "acme-a0/builder", "and now?");
    env.as_(&session("s2"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    let main = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false));
    assert!(main.iter().any(|m| m.id == late), "{main:?}");

    // A finished subagent is still addressable, but another member's message reaches its session, which
    // decides whether to resume it; the sender is told so.
    let sent = env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, "acme-a0/builder", "hello?"));
    assert_eq!(sent.recipients, vec!["s2".to_string()]);
    let note = sent.note.unwrap();
    assert!(note.contains("isn't running") && note.contains("acme-a0"), "{note}");
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false)).iter().any(|m| m.id == sent.id));
}

#[test]
fn a_reply_to_ones_own_idle_subagent_waits_for_it_and_says_how_to_wake_it() {
    let mut env = two_sessions("room-idle-agent");
    let w = env.work("room");
    let run = env.subagent("s1", "ag-11bb22cc", &w);
    let asked = ask(&mut env, &agent("s1", "ag-11bb22cc"), "parent", "which branch?");
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    let reply = Post { kind: Kind::Reply, reply_to: Some(asked), text: "item-1-x".into(), ..Default::default() };
    let sent = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(sent.recipients, vec!["s1/ag-11bb22cc".to_string()], "not lost: it waits for the subagent");
    assert!(sent.note.as_deref().unwrap().contains("SendMessage"), "{:?}", sent.note);
    let main = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false));
    assert!(main.iter().all(|m| m.id != sent.id), "the parent doesn't read its own reply back: {main:?}");
    let sub = Member { session: "s1".into(), agent: Some("ag-11bb22cc".into()) };
    let waiting = read(&mut env, |r, ctx| msg::list_for(r, ctx.now, &sub, false));
    assert!(waiting.iter().any(|m| m.id == sent.id), "the resumed subagent reads it after a tool call");
}

#[test]
fn a_subagent_without_to_reaches_its_parent_and_is_told_when_it_goes_elsewhere() {
    let mut env = two_sessions("room-parent");
    let w = env.work("room");
    env.subagent("s2", "ag-55dd66ee", &w);
    let me = agent("s2", "ag-55dd66ee");
    let up = env.as_(&me, |tx, ctx| msg::post(tx, ctx, &Post { text: "round 2 pushed".into(), ..Default::default() }));
    assert_eq!(up.recipients, vec!["s2".to_string()]);
    assert_eq!(up.to, "acme-a0", "labelled by name, not id");
    assert!(up.note.is_none());
    let by_name = env.as_(&me, |tx, ctx| msg::send(tx, ctx, "acme-a0", "same parent by name"));
    assert!(by_name.note.is_none());
    let away = env.as_(&me, |tx, ctx| msg::send(tx, ctx, "acme-12", "builder update"));
    assert_eq!(away.recipients, vec!["s1".to_string()], "still delivered");
    assert!(away.note.as_deref().unwrap().contains("past your parent session \"acme-a0\""), "{:?}", away.note);
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| {
            msg::post(tx, ctx, &Post { text: "hi".into(), ..Default::default() })
        })
        .unwrap_err();
    assert!(err.message.contains("--to all"), "a main agent is told how to address: {}", err.message);
}

/// A subagent asks any member directly (another session, that session's subagent, the owner's desk) and the
/// reply comes back to the subagent itself, not its parent. Before, it was told to write only to its parent and
/// Hoshi/qa-1 had to have Hoshi relay a message to Umi by hand (M-298575).
#[test]
fn a_subagent_asks_any_member_and_the_reply_comes_back_to_it() {
    let mut env = two_sessions("room-any-agent");
    let w = env.work("room");
    env.subagent("s1", "ag-aa11bb22", &w);
    env.subagent("s2", "ag-cc33dd44", &w);
    let me = agent("s1", "ag-aa11bb22");
    let mine = Member { session: "s1".into(), agent: Some("ag-aa11bb22".into()) };
    let replies_to_me = |env: &mut Env, id: &str| {
        read(env, |r, ctx| msg::list_for(r, ctx.now, &mine, false))
            .into_iter()
            .filter(|m| m.reply_to.as_deref() == Some(id))
            .count()
    };

    let q = ask(&mut env, &me, "acme-a0", "is the qa lock free?");
    let sent = read(&mut env, |r, ctx| room::show(r, ctx, &q));
    assert_eq!(
        sent.receipts.iter().map(|r| r.to.as_str()).collect::<Vec<_>>(),
        vec!["acme-a0"],
        "straight to the other session"
    );
    let reply = Post { kind: Kind::Reply, reply_to: Some(q.clone()), text: "free now".into(), ..Default::default() };
    let back = env.as_(&session("s2"), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(back.recipients, vec!["s1/ag-aa11bb22".to_string()], "the answer goes to the asking subagent");
    assert!(
        read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false)).iter().all(|m| m.id != back.id),
        "not to its parent"
    );
    assert_eq!(replies_to_me(&mut env, &q), 1);
    let got = env.as_(&me, |tx, ctx| room::take_reply(tx, ctx, &q)).expect("ask --wait gets it");
    assert_eq!(got.text, "free now");

    let q2 = ask(&mut env, &me, "acme-a0/builder-1", "which fixture do you use?");
    let theirs = Member { session: "s2".into(), agent: Some("ag-cc33dd44".into()) };
    assert!(read(&mut env, |r, ctx| msg::list_for(r, ctx.now, &theirs, false)).iter().any(|m| m.id == q2));
    let reply =
        Post { kind: Kind::Reply, reply_to: Some(q2.clone()), text: "fixtures/gh".into(), ..Default::default() };
    let back = env.as_(&agent("s2", "ag-cc33dd44"), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(back.recipients, vec!["s1/ag-aa11bb22".to_string()], "subagent to subagent across sessions");
    assert_eq!(env.as_(&me, |tx, ctx| room::take_reply(tx, ctx, &q2)).unwrap().text, "fixtures/gh");

    let p = Post {
        kind: Kind::Request,
        to: Some("owner".into()),
        text: "may I take the qa slot?".into(),
        ..Default::default()
    };
    let to_owner = env.as_(&me, |tx, ctx| msg::post(tx, ctx, &p));
    assert!(to_owner.for_owner, "a subagent reaches the owner's desk");
    let desk = read(&mut env, |r, ctx| msg::for_owner(r, ctx.now));
    assert!(desk.iter().any(|m| m.id == to_owner.id), "{desk:?}");
    let reply =
        Post { kind: Kind::Reply, reply_to: Some(to_owner.id.clone()), text: "yes".into(), ..Default::default() };
    let back = env.as_(&human(), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(back.recipients, vec!["s1/ag-aa11bb22".to_string()], "the owner's answer reaches the subagent");

    let asked = env.as_(&me, |tx, ctx| {
        msg::post(
            tx,
            ctx,
            &Post { kind: Kind::Request, to: Some("acme-a0".into()), text: "one more?".into(), ..Default::default() },
        )
    });
    assert!(asked.note.is_none(), "a question to another session carries no 'past your parent' note: {:?}", asked.note);
    let fyi = env.as_(&me, |tx, ctx| msg::send(tx, ctx, "acme-a0", "progress: round 2"));
    assert!(
        fyi.note.as_deref().is_some_and(|n| n.contains("past your parent")),
        "progress notes are still the parent's"
    );

    let secret = Post {
        kind: Kind::Request,
        to: Some("acme-a0".into()),
        text: "use ghp_abcdefghijklmnopqrstuvwxyz012345".into(),
        ..Default::default()
    };
    let err = env.try_as(&me, Source::Cli, |tx, ctx| msg::post(tx, ctx, &secret)).unwrap_err();
    assert!(err.message.contains("credential"), "secrets are still refused: {}", err.message);
}

#[test]
fn read_shows_what_the_hooks_already_put_in_context() {
    let mut env = two_sessions("room-recent");
    let id = ask(&mut env, &session("s1"), "acme-a0", "status?");
    env.as_(&session("s2"), |tx, ctx| msg::ack(tx, ctx, "s2", &[]));
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false)).is_empty(), "marked read by the hook");
    let seen = read(&mut env, |r, ctx| msg::recently_seen(r, ctx.now, &Member::main("s2")));
    assert_eq!(seen.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec![id.as_str()]);
    env.advance(31);
    assert!(read(&mut env, |r, ctx| msg::recently_seen(r, ctx.now, &Member::main("s2"))).is_empty());
}

#[test]
fn search_finds_messages_pins_and_artefacts_and_pins_refuse_secrets() {
    let mut env = two_sessions("room-search");
    let w = env.work("search");
    let p = Post {
        to: Some("acme-a0".into()),
        text: "The QA deploy of cm is GREEN now".into(),
        work: Some(w.clone()),
        ..Default::default()
    };
    let sent = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &p));
    env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, "acme-a0", "unrelated"));
    let rule = env.as_(&session("s1"), |tx, ctx| {
        ops::pin::add(tx, ctx, ops::pin::PinKind::Rule, "No prod deploy without QA green", None)
    });
    let on = env.as_(&session("s1"), |tx, ctx| {
        ops::pin::add(tx, ctx, ops::pin::PinKind::Credentials, "QA DB login: 1Password vault Eng, item qa-db", Some(&w))
    });
    let found = read(&mut env, |r, ctx| room::search(r, ctx, "qa", None, 50));
    assert_eq!(found.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec![sent.id.as_str()]);
    assert_eq!(found.pins.len(), 2);
    assert_eq!(read(&mut env, |r, ctx| room::search(r, ctx, "green", Some(&w), 50)).messages.len(), 1);
    assert!(read(&mut env, |r, ctx| room::search(r, ctx, "unrelated", Some(&w), 50)).messages.is_empty());

    let item = read(&mut env, |r, _| ops::pin::list(r, Some(&w), false));
    assert_eq!(item.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec![on.id.as_str()]);
    env.as_(&session("s1"), |tx, ctx| ops::pin::remove(tx, ctx, &rule.id, None));
    assert_eq!(read(&mut env, |r, _| ops::pin::list(r, None, true)).len(), 1, "unpinned");
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| {
            ops::pin::add(tx, ctx, ops::pin::PinKind::Credentials, "QA db password: Pa55w0rd!x", None)
        })
        .unwrap_err();
    assert_eq!(err.exit, 3, "a location, never the value");

    let threads = read(&mut env, |r, ctx| room::threads(r, ctx.now.minus(std::time::Duration::from_secs(3600))));
    assert_eq!((threads.len(), threads[0].messages), (1, 1));
    let digest = read(&mut env, |r, ctx| room::digest(r, ctx.now, ctx.now.minus(std::time::Duration::from_secs(3600))));
    assert_eq!((digest.messages, digest.pins.len()), (2, 1));
}

#[test]
fn a_supervisor_takes_the_owners_questions_while_the_owner_is_away() {
    let mut env = two_sessions("room-supervisor");
    let away = env.as_(&session("s2"), |tx, ctx| msg::send(tx, ctx, "owner", "can I merge?"));
    assert!(away.for_owner && away.recipients.is_empty(), "no supervisor: only the owner's inbox: {away:?}");
    env.as_(&session("s1"), |tx, ctx| room::set_supervisor(tx, ctx, "acme-12", None, Some("owner asked")));
    // Other words: the same words within the hour are the first message.
    let to_owner = env.as_(&session("s2"), |tx, ctx| msg::send(tx, ctx, "owner", "can I merge now?"));
    // A session's words to the owner are the owner's desk; the supervisor hears only that they came.
    assert_eq!((to_owner.recipients.len(), to_owner.for_owner), (0, true));
    let told = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false));
    assert!(told.iter().any(|m| m.text.contains(&to_owner.id) && m.text.contains("owner's desk")), "{told:?}");
    assert!(told.iter().all(|m| !m.text.contains("can I merge")), "{told:?}");
    let ask = loom::domain::input::DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Ship the cm fix first?".into(),
        ask: "yes or no".into(),
        unblocks: "ITEM-9".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    let d = env.as_(&session("s2"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    let inbox = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false));
    let routed = inbox.iter().find(|m| m.text.starts_with(&d.id)).expect("the supervisor got the question");
    assert_eq!(routed.kind, Kind::Request);
    assert_eq!(routed.from_session.as_deref(), Some("s2"), "its reply reaches the asker");
    let own = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false)).iter().all(|m| !m.text.starts_with(&own.id)));
    assert!(read(&mut env, |r, ctx| room::who(r, ctx, false)).supervisor.is_some());
    env.as_(&session("s1"), |tx, ctx| room::clear_supervisor(tx, ctx));
    assert!(read(&mut env, |r, ctx| room::supervisor(r, ctx.now)).is_none());
}

#[test]
fn an_accepted_handoff_moves_every_claim_once() {
    let mut env = two_sessions("room-handoff");
    env.start_session("s3");
    let w = env.work("handed over");
    for (kind, target) in [
        (ClaimKind::Work, w.as_str()),
        (ClaimKind::Branch, "item-1-room"),
        (ClaimKind::Pr, "https://github.com/a/b/pull/9"),
    ] {
        env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, kind, target, ClaimHow::Auto, None));
    }
    env.as_(&session("s3"), |tx, ctx| {
        ops::claim::claim(tx, ctx, ClaimKind::Branch, "item-1-other", ClaimHow::Auto, None)
    });
    let detail = HandoffDetail {
        branches: vec!["item-1-room".into(), "item-1-other".into(), "main".into()],
        prs: vec!["https://github.com/a/b/pull/9".into()],
        ledger: Some("/tmp/ledger.md".into()),
        ..Default::default()
    };
    let p = Post {
        kind: Kind::Handoff,
        to: Some("acme-a0".into()),
        text: "yours from here".into(),
        work: Some(w.clone()),
        detail: Some(serde_json::to_value(detail).unwrap()),
        ..Default::default()
    };
    let id = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &p)).id;

    let err = env.try_as(&session("s3"), Source::Cli, |tx, ctx| room::ack(tx, ctx, &id, None)).unwrap_err();
    assert_eq!(err.exit, 3, "only a recipient accepts");
    let acked = env.as_(&session("s2"), |tx, ctx| room::ack(tx, ctx, &id, None));
    let t = acked.transfer.unwrap();
    assert_eq!(t.moved.len(), 3, "{t:?}");
    assert_eq!(t.kept.len(), 1, "a third live session's claim stays");
    assert_eq!(acked.sent.recipients, vec!["s1".to_string()]);
    for (kind, target) in [
        (ClaimKind::Work, w.as_str()),
        (ClaimKind::Branch, "item-1-room"),
        (ClaimKind::Pr, "https://github.com/a/b/pull/9"),
    ] {
        let owner = read(&mut env, |r, ctx| ops::claim::owner(r, ctx.now, kind, target)).unwrap();
        assert_eq!(owner.claim.session_id, "s2", "{target}");
    }
    let again = env.try_as(&session("s2"), Source::Cli, |tx, ctx| room::ack(tx, ctx, &id, None)).unwrap_err();
    assert_eq!(again.exit, 3);
    assert!(again.message.contains("already accepted"), "{}", again.message);
    let thread = read(&mut env, |r, ctx| room::thread(r, ctx, &w));
    assert_eq!(thread.iter().map(|m| m.kind).collect::<Vec<_>>(), vec![Kind::Handoff, Kind::Ack]);
}

#[test]
fn credentials_are_refused_and_the_owner_is_asked_to_paste_them() {
    let mut env = two_sessions("room-secret");
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| msg::send(tx, ctx, "acme-a0", "QA db password: Pa55w0rd!x"))
        .unwrap_err();
    assert_eq!(err.exit, 3);
    assert!(err.message.contains("loom room secret"), "{}", err.message);
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false)).is_empty(), "nothing was sent");

    let (d, sent) = env.as_(&session("s1"), |tx, ctx| {
        room::secret(tx, ctx, "acme-a0", "the QA DB password", Some("the QA migration check"), None)
    });
    assert_eq!(d.kind, DecisionKind::Command);
    assert!(d.what.contains("acme-a0"), "{}", d.what);
    assert_eq!(sent.recipients, vec!["s2".to_string()]);
    let bad = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        room::secret(tx, ctx, "acme-a0", "token=ab12CD34ef56", None, None)
    });
    assert_eq!(bad.unwrap_err().exit, 2, "the name of a secret, never its value");
}

/// `room who` and an item's card follow handoffs and completion: once the receiver accepts, the item is on
/// the receiver, not on the sender whose own run still names it, and a finished item is on nobody.
#[test]
fn who_and_the_items_owner_follow_a_handoff_and_drop_finished_items() {
    let mut env = two_sessions("room-who-handoff");
    let w = env.work("handed over");
    let run = env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::run::bind(tx, ctx, &run.id, &w, None, Some(RunKind::Session)));
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Auto, None));
    let on = |env: &mut Env, handle: &str| {
        let who = read(env, |r, ctx| room::who(r, ctx, false));
        who.members.iter().find(|m| m.handle == handle).unwrap().work.clone()
    };
    let working = |env: &mut Env, id: &str| read(env, |r, ctx| ops::owner_room::status_of(r, ctx, id)).working;
    assert_eq!(on(&mut env, "acme-12"), vec![w.clone()]);
    assert_eq!(working(&mut env, &w), vec!["acme-12".to_string()]);

    let p = Post {
        kind: Kind::Handoff,
        to: Some("acme-a0".into()),
        text: "yours from here".into(),
        work: Some(w.clone()),
        ..Default::default()
    };
    let id = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &p)).id;
    env.as_(&session("s2"), |tx, ctx| room::ack(tx, ctx, &id, None));
    assert!(on(&mut env, "acme-12").is_empty(), "the sender's run still names it, but the item moved");
    assert_eq!(on(&mut env, "acme-a0"), vec![w.clone()]);
    assert_eq!(working(&mut env, &w), vec!["acme-a0".to_string()]);

    let req = loom::domain::input::MoveRequest { to: WorkState::Done, reason: Some("shipped".into()), accept: true };
    env.as_(&human(), |tx, ctx| ops::work::move_with(tx, ctx, &w, &req));
    assert!(on(&mut env, "acme-a0").is_empty(), "a finished item drops off");
    assert!(on(&mut env, "acme-12").is_empty());
    env.as_(&session("s2"), |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Work, &w));
    assert!(working(&mut env, &w).is_empty(), "the sender's run doesn't come back on a finished item's card");
}

/// A PR held through its branch by a third live session stays with it when a handoff names the PR: the claim on the
/// branch counts as the PR's, as everywhere else.
#[test]
fn a_handoff_leaves_a_pr_another_session_holds_through_its_branch() {
    let mut env = two_sessions("room-handoff-branch");
    env.start_session("s3");
    let w = env.work("handed over");
    let url = "https://github.com/acme/acme-app/pull/9".to_string();
    let now = env.now();
    let pr = Pr {
        also_work: vec![],
        url: url.clone(),
        repo: "acme/acme-app".into(),
        number: 9,
        author_id: None,
        branch: Some("item-1-third".into()),
        base: Some("main".into()),
        work_id: None,
        title: Some("Third".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::None,
        checks: serde_json::json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: Some(now),
        merged_at: None,
        synced_at: now,
        detail: Default::default(),
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    env.as_(&session("s3"), |tx, ctx| {
        ops::claim::claim(tx, ctx, ClaimKind::Branch, "item-1-third", ClaimHow::Auto, None)
    });
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Auto, None));
    let detail = HandoffDetail { prs: vec![url.clone()], ..Default::default() };
    let p = Post {
        kind: Kind::Handoff,
        to: Some("acme-a0".into()),
        text: "yours from here".into(),
        work: Some(w.clone()),
        detail: Some(serde_json::to_value(detail).unwrap()),
        ..Default::default()
    };
    let id = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &p)).id;
    let acked = env.as_(&session("s2"), |tx, ctx| room::ack(tx, ctx, &id, None));
    let t = acked.transfer.unwrap();
    assert!(t.kept.iter().any(|o| o.claim.session_id == "s3"), "{t:?}");
    assert!(!t.moved.iter().any(|c| c.target == url), "{t:?}");
}

/// A refusal says what matched and how long it is, never any of it. A guess can be overruled only by the
/// owner's `--confirm-public` from their own terminal, never by an agent; a known token format never.
#[test]
fn a_guessed_credential_says_what_matched_and_only_the_owner_overrules_it() {
    let mut env = two_sessions("room-not-secret");
    let post = |text: &str, confirm_public: bool| msg::Post {
        to: Some("acme-a0".into()),
        text: text.into(),
        confirm_public,
        ..Default::default()
    };
    let guess = "the QA admin's new login is Upd4ted!2025";
    let err = env.try_as(&session("s1"), Source::Cli, |tx, ctx| msg::post(tx, ctx, &post(guess, false))).unwrap_err();
    assert_eq!(err.exit, 3);
    assert!(err.message.contains("a value of 12 characters"), "{}", err.message);
    let secret: Vec<char> = "Upd4ted!2025".chars().collect();
    for part in secret.windows(3).map(|w| w.iter().collect::<String>()) {
        assert!(!err.message.contains(&part), "nothing of the value ({part}): {}", err.message);
    }
    assert!(err.message.contains("--confirm-public"), "{}", err.message);
    let agent = env.try_as(&session("s1"), Source::Cli, |tx, ctx| msg::post(tx, ctx, &post(guess, true)));
    assert!(agent.is_err(), "an agent can't confirm a false positive");
    let sent = env.as_(&human(), |tx, ctx| msg::post(tx, ctx, &post(guess, true)));
    assert_eq!(sent.recipients, vec!["s2".to_string()], "the owner's confirmation sends it");
    let w = env.work("Rotate the QA login");
    let handoff = msg::Post { kind: Kind::Handoff, work: Some(w), ..post(guess, false) };
    let err = env.try_as(&session("s1"), Source::Cli, |tx, ctx| msg::post(tx, ctx, &handoff)).unwrap_err();
    assert!(err.message.contains("reword it without the value"), "a handoff takes no override: {}", err.message);
    assert!(!err.message.contains("can send it with"), "{}", err.message);

    let jwt = format!("eyJhbGciOiJIUzI1NiJ9.{}.sig", "eyJzdWIiOiIxIn0".repeat(2));
    let quoted = format!("set SESSION_TOKEN=\"{jwt}\" on the runner");
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| msg::post(tx, ctx, &post(&quoted, true))).unwrap_err();
    assert!(err.message.contains("a JWT"), "a quoted assignment is no guess: {}", err.message);
    let token = format!("the token is ghp_{}", "A1b2C3d4e5".repeat(4));
    let err = env.try_as(&human(), Source::Cli, |tx, ctx| msg::post(tx, ctx, &post(&token, true))).unwrap_err();
    assert_eq!(err.exit, 3, "a known token format is refused all the same");
    assert!(!err.message.contains("--confirm-public"), "{}", err.message);

    let refs = "the Actions outage: checkout@v3 -> checkout@v4; the API key is GEMINI_API_KEY";
    env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &post(refs, false)));
}

#[test]
fn presence_shows_busy_idle_and_quiet_members() {
    let mut env = two_sessions("room-presence");
    env.as_(&session("s1"), |tx, ctx| room::set_presence(tx, "s1", "busy", ctx.now));
    env.as_(&session("s2"), |tx, ctx| room::set_presence(tx, "s2", "idle", ctx.now));
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    let status = |h: &str| who.members.iter().find(|m| m.handle == h).unwrap().status.clone();
    assert_eq!(status("acme-12"), "busy");
    assert_eq!(status("acme-a0"), "idle");
    env.advance(24 * 60);
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    assert!(who.members.iter().all(|m| m.status == "quiet"), "{:?}", who.members);
    assert!(who.members.iter().all(|m| m.gone(env.now())), "a day without a sign of life is gone");
}

/// `room who` said "last: run.usage" (a usage sample) for every session. What a member did is its last
/// act, never loom's bookkeeping.
#[test]
fn a_members_last_act_is_never_bookkeeping() {
    let mut env = two_sessions("room-last-act");
    let w = env.work("Something");
    let run = env.subagent("s1", "a1", &w);
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::TOOL_BASH).run(Some(&run.id)).subject("cargo test --test room")
    });
    env.advance(1);
    env.emit(&session("s1"), Source::Hook, |ctx| ctx.event("run.usage").run(Some(&run.id)));
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    let sub = who.members.iter().find(|m| m.run_id.as_deref() == Some(run.id.as_str())).unwrap();
    assert_eq!(sub.doing.as_deref(), Some("cargo test --test room"), "{sub:?}");
    assert!(!sub.gone(env.now()));
}

/// `room who` kept eight owed messages from a sub-agent that had finished long before.
#[test]
fn a_question_from_a_subagent_that_is_gone_is_owed_to_nobody() {
    let mut env = two_sessions("room-gone-asker");
    let w = env.work("room");
    let run = env.subagent("s2", "ag-11bb22cc", &w);
    ask(&mut env, &agent("s2", "ag-11bb22cc"), "acme-12", "which head?");
    let owes = |env: &mut Env| {
        let who = read(env, |r, ctx| room::who(r, ctx, false));
        who.members.iter().find(|m| m.handle == "acme-12").unwrap().owes.len()
    };
    assert_eq!(owes(&mut env), 1);
    env.as_(&session("s2"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    assert_eq!(owes(&mut env), 0, "nobody waits on the answer any more");
}

fn say(env: &mut Env, from: &Caller, p: Post) -> String {
    env.as_(from, |tx, ctx| msg::post(tx, ctx, &p)).id
}

#[test]
fn channels_count_the_owners_unread_per_item_repo_and_owner_and_esc_marks_them_read() {
    use loom::domain::ops::channel;
    let mut env = two_sessions("room-channels");
    let w = env.work("Slack-grade room");
    let about =
        |text: &str| Post { to: Some("all".into()), text: text.into(), work: Some(w.clone()), ..Default::default() };
    let first = say(&mut env, &session("s1"), about("screens are in"));
    say(
        &mut env,
        &session("s2"),
        Post { kind: Kind::Reply, reply_to: Some(first.clone()), text: "looks good".into(), ..Default::default() },
    );
    say(
        &mut env,
        &session("s2"),
        Post { to: Some("owner".into()), text: "the QA login expired".into(), ..Default::default() },
    );
    say(&mut env, &human(), about("merge when green"));

    let list = read(&mut env, |r, ctx| channel::channels(r, ctx));
    let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids[..2], ["all", "owner"], "{ids:?}");
    let get = |id: &str| list.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("{id} in {ids:?}")).clone();
    // The owner's words and a session's words to the owner are the owner's desk: private, so not in a repo
    // channel, but still in their item's channel and in Needs you. The owner's word to everyone is in All as well
    // (the owner sees their post where they sent it); a session's words to the owner are not.
    assert_eq!((get("all").messages, get("all").unread), (2, 2), "the owner's own post is in All, never unread");
    assert_eq!((get(&w).messages, get(&w).unread), (2, 2), "the reply counts in its root's channel");
    assert_eq!(get(&w).label, "Slack-grade room");
    assert_eq!(get("repo:app").messages, 1, "a repo's channel is its configured short name");
    assert!(!ids.contains(&"repo:acme-app"), "and only that: {ids:?}");
    assert_eq!((get("owner").messages, get("owner").unread), (1, 1));

    env.as_(&human(), |tx, ctx| channel::mark_read(tx, ctx, &w, None));
    let list = read(&mut env, |r, ctx| channel::channels(r, ctx));
    assert_eq!(list.iter().find(|c| c.id == w).unwrap().unread, 0);
    assert_eq!(list.iter().find(|c| c.id == "all").unwrap().unread, 2, "reading one channel leaves the others");
    env.as_(&human(), |tx, ctx| channel::mark_read(tx, ctx, "all", None));
    assert!(read(&mut env, |r, ctx| channel::channels(r, ctx)).iter().all(|c| c.unread == 0), "Esc on All reads all");
    env.as_(&human(), |tx, ctx| channel::mark_read(tx, ctx, "all", Some(1)));
    assert!(
        read(&mut env, |r, ctx| channel::channels(r, ctx)).iter().all(|c| c.unread == 0),
        "a cursor never moves back"
    );
}

#[test]
fn a_stream_pages_top_level_messages_with_reply_counts_open_requests_and_ref_cards() {
    use loom::domain::ops::{channel, settings};
    let mut env = two_sessions("room-stream");
    let w = env.work("Paged stream");
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, "room.page", Some("3"), None));
    let mut ids = Vec::new();
    for i in 0..5 {
        ids.push(say(
            &mut env,
            &session("s1"),
            Post {
                to: Some("all".into()),
                text: format!("note {i} on {w}"),
                work: Some(w.clone()),
                ..Default::default()
            },
        ));
    }
    let asked = ask(&mut env, &session("s2"), "acme-12", "which head did QA take?");
    say(
        &mut env,
        &session("s2"),
        Post { kind: Kind::Reply, reply_to: Some(ids[4].clone()), text: "seen".into(), ..Default::default() },
    );
    say(
        &mut env,
        &session("s1"),
        Post { kind: Kind::Reply, reply_to: Some(ids[4].clone()), text: "thanks".into(), ..Default::default() },
    );

    let page = read(&mut env, |r, ctx| channel::stream(r, ctx, "all", None, true));
    let got: Vec<&str> = page.posts.iter().map(|p| p.message.id.as_str()).collect();
    assert_eq!(got, [ids[3].as_str(), ids[4].as_str(), asked.as_str()], "newest page, oldest first, no replies inline");
    assert_eq!(page.posts[1].replies, 2);
    assert_eq!(page.posts[1].repliers, ["acme-a0", "acme-12"]);
    assert!(page.posts[2].open);
    assert_eq!(page.waiting.iter().map(|p| p.message.id.as_str()).collect::<Vec<_>>(), [asked.as_str()]);
    let card = &page.refs[&w];
    assert_eq!((card.kind, card.title.as_str()), ("work", "Paged stream"));

    let older = read(&mut env, |r, ctx| channel::stream(r, ctx, "all", page.before, true));
    assert_eq!(
        older.posts.iter().map(|p| p.message.id.as_str()).collect::<Vec<_>>(),
        [ids[0].as_str(), ids[1].as_str(), ids[2].as_str()]
    );
    let last = read(&mut env, |r, ctx| channel::stream(r, ctx, "all", older.before, true));
    assert!(last.posts.is_empty() && last.before.is_none(), "{:?}", last.before);

    let item = read(&mut env, |r, ctx| channel::stream(r, ctx, &w, None, true));
    assert!(item.posts.iter().all(|p| p.message.work.as_deref() == Some(w.as_str())));
    assert!(item.waiting.is_empty(), "the request isn't about the item");
}

/// `room who` showed "running since <morning>: <old command>" for a live session whose call was cut off
/// (no PostToolUse). A call counts as running only while the member did nothing since it began, and the newest wins.
#[test]
fn a_call_the_member_moved_on_from_is_not_running() {
    let mut env = Env::new("room-running");
    let run = env.start_session("s1");
    let call = |id: &str, cmd: &str, at| ops::call::Call {
        tool_use_id: id.into(),
        session: "s1".into(),
        agent: None,
        command: cmd.into(),
        calls_loom: false,
        blocks: None,
        at,
    };
    let morning = env.now();
    env.as_(&session("s1"), |tx, _| ops::call::start(tx, &call("tu-old", "cargo test --workspace", morning)));
    env.advance(5);
    let who = |env: &mut Env| {
        let (now, cfg) = (env.now(), env.cfg.clone());
        env.db.read(|r| ops::room::who(r, &session("s1").resolve(r, &cfg, now, Source::Cli)?, false)).unwrap()
    };
    let running = |env: &mut Env| who(env).members[0].running.clone().map(|r| r.command);
    assert_eq!(running(&mut env).as_deref(), Some("cargo test --workspace"), "still running: nothing since");
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(loom::domain::event::ty::TOOL_BASH).run(Some(&run.id)).subject("ls".to_string())
    });
    env.advance(60);
    assert_eq!(running(&mut env), None, "the session acted since: the old call is not what it runs");
    let now = env.now();
    env.as_(&session("s1"), |tx, _| ops::call::start(tx, &call("tu-new", "pnpm build", now)));
    env.advance(1);
    assert_eq!(running(&mut env).as_deref(), Some("pnpm build"), "the newest call is");
}

/// A message over the cap says how to send the detail to a session, not only "a handoff".
#[test]
fn a_long_message_points_at_an_attachment() {
    let mut env = two_sessions("room-long");
    let p = Post { kind: Kind::Fyi, to: Some("acme-a0".into()), text: "x".repeat(4001), ..Default::default() };
    let err = env.try_as(&session("s1"), Source::Cli, |tx, ctx| msg::post(tx, ctx, &p)).unwrap_err();
    assert_eq!(err.exit, 2);
    assert!(
        err.message.contains("loom room attach <file> --msg M-n") && err.message.contains("4001 given"),
        "{}",
        err.message
    );
}

// Privacy is a message's own, not a recent-ids set: a desk message older than the room window
// never shows in All, and a reply to it, inside the window, stays private too.
#[test]
fn an_old_desk_message_and_a_new_reply_to_it_stay_out_of_the_agents_channels() {
    use loom::domain::ops::{channel, desk, settings};
    let mut env = two_sessions("room-old-desk");
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, "room.window", Some("1h"), None));
    let old = env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, "an old private word", None, vec![])).id;
    let to_s1 = say(
        &mut env,
        &human(),
        Post { to: Some("s1".into()), text: "owner to s1, privately".into(), ..Default::default() },
    );
    env.advance(120);
    say(
        &mut env,
        &session("s1"),
        Post { kind: Kind::Reply, reply_to: Some(to_s1.clone()), text: "late reply".into(), ..Default::default() },
    );
    say(&mut env, &session("s2"), Post { to: Some("all".into()), text: "public and new".into(), ..Default::default() });

    let all = read(&mut env, |r, ctx| channel::stream(r, ctx, "all", None, true));
    let texts: Vec<&str> = all.posts.iter().map(|p| p.message.text.as_str()).collect();
    assert_eq!(texts, ["public and new"], "{old} and {to_s1} are the owner's desk");
    let channels = read(&mut env, |r, ctx| channel::channels(r, ctx));
    let all = channels.iter().find(|c| c.id == "all").unwrap();
    assert_eq!((all.messages, all.unread), (1, 1), "the late reply to a private message isn't agents' talk");
}

// A desk thread pages back by cursor, past the room window too.
#[test]
fn a_desk_thread_pages_back_past_the_window() {
    use loom::domain::ops::{desk, settings};
    let mut env = two_sessions("room-desk-pages");
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, "room.window", Some("1h"), None));
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, "room.page", Some("3"), None));
    for i in 0..5 {
        env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, &format!("word {i}"), None, vec![]));
        env.advance(30);
    }
    say(&mut env, &session("s2"), Post { to: Some("all".into()), text: "not the desk".into(), ..Default::default() });
    let first = read(&mut env, |r, ctx| desk::stream(r, ctx, "s1", None));
    let texts = |p: &desk::Page| p.messages.iter().map(|m| m.text.clone()).collect::<Vec<_>>();
    assert_eq!(texts(&first), ["word 2", "word 3", "word 4"]);
    let before = first.before.expect("an older page");
    let older = read(&mut env, |r, ctx| desk::stream(r, ctx, "s1", Some(before)));
    assert_eq!(texts(&older), ["word 0", "word 1"], "older than the 1h window, still the thread's");
    assert!(older.before.is_none());
}

/// A `msg.sent` as an older loom wrote it: no `desk`, maybe a `reply_to`.
fn legacy(env: &mut Env, from: &str, reply_to: Option<String>, text: &str) -> Event {
    let mut data = serde_json::json!({"to": "acme-a0", "text": text, "recipients": ["s2"]});
    if let Some(p) = reply_to {
        data["reply_to"] = p.into();
    }
    env.emit(&session(from), Source::Cli, move |ctx| ctx.event("msg.sent").data(data)).unwrap()
}

fn classify(env: &mut Env, e: &Event) -> Option<String> {
    let e = e.clone();
    read(env, move |r, ctx| ops::desk::classify(r, ctx.cfg, &e, &mut ops::desk::Memo::default()))
}

// An ancestry that can't be read to its end is private, never public: a chain deeper than the
// walk whose private root is past the cutoff, a cycle, a missing parent.
#[test]
fn an_unresolved_reply_chain_fails_closed_as_private() {
    use loom::domain::ops::desk;
    let mut env = two_sessions("room-chain");
    let root = env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, "private root", None, vec![])).id;
    let mut prev = root;
    let mut last = None;
    for i in 0..40 {
        let e = legacy(&mut env, if i % 2 == 0 { "s2" } else { "s1" }, Some(prev.clone()), &format!("reply {i}"));
        prev = format!("M-{}", e.seq);
        last = Some(e);
    }
    assert!(classify(&mut env, &last.unwrap()).is_some(), "40 deep under a private root is private");

    let a_seq = legacy(&mut env, "s2", None, "placeholder").seq + 1;
    let a = legacy(&mut env, "s2", Some(format!("M-{}", a_seq + 1)), "a, in a cycle");
    assert_eq!(a.seq, a_seq);
    let b = legacy(&mut env, "s1", Some(format!("M-{}", a.seq)), "b, in a cycle");
    assert!(classify(&mut env, &b).is_some(), "a cycle is private");
    let orphan = legacy(&mut env, "s1", Some("M-999999".into()), "its parent is gone");
    assert!(classify(&mut env, &orphan).is_some(), "a missing parent is private");
    let public = legacy(&mut env, "s1", None, "agents' talk");
    assert!(classify(&mut env, &public).is_none(), "a plain agent message stays public");
}

// A scan that stops at its cap hands back where it stopped, so older history stays reachable.
#[test]
fn a_desk_page_past_the_scan_cap_hands_back_a_cursor() {
    use loom::domain::ops::{desk, settings};
    let mut env = two_sessions("room-desk-cap");
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, "room.page", Some("3"), None));
    env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, "the old desk word", None, vec![]));
    for i in 0..5200 {
        legacy(&mut env, "s2", None, &format!("noise {i}"));
    }
    let mut before = None;
    let mut found = Vec::new();
    for _ in 0..5 {
        let p = read(&mut env, move |r, ctx| desk::stream(r, ctx, "s1", before));
        found.extend(p.messages.iter().map(|m| m.text.clone()));
        match p.before {
            Some(b) => before = Some(b),
            None => break,
        }
    }
    assert_eq!(found, ["the old desk word"], "reached through the continuation cursor");
}

fn read_as<T>(env: &mut Env, who: &Caller, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &who.resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

// Search shows what its reader may read, judged before the limit: a session finds another
// session's desk words nowhere, the owner finds them, and an unresolved message never shows.
#[test]
fn search_keeps_a_desk_thread_to_its_session_and_the_owner() {
    use loom::domain::ops::desk;
    let mut env = two_sessions("room-search-desk");
    for i in 0..3 {
        say(
            &mut env,
            &session("s2"),
            Post { to: Some("all".into()), text: format!("zebra public {i}"), ..Default::default() },
        );
    }
    env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, "zebra private plan", None, vec![]));
    say(&mut env, &human(), Post { to: Some("s1".into()), text: "zebra owner to s1".into(), ..Default::default() });
    legacy(&mut env, "s2", Some("M-999999".into()), "zebra orphan reply");
    let texts = |f: room::Found| f.messages.into_iter().map(|m| m.text).collect::<Vec<_>>();

    let other = read_as(&mut env, &session("s2"), |r, ctx| room::search(r, ctx, "zebra", None, 3));
    assert_eq!(
        texts(other),
        ["zebra public 2", "zebra public 1", "zebra public 0"],
        "the limit counts what it may read"
    );
    let own = read_as(&mut env, &session("s1"), |r, ctx| room::search(r, ctx, "zebra", None, 10));
    let own = texts(own);
    assert!(
        own.contains(&"zebra private plan".to_string()) && own.contains(&"zebra owner to s1".to_string()),
        "{own:?}"
    );
    let owner = texts(read(&mut env, |r, ctx| room::search(r, ctx, "zebra", None, 10)));
    assert!(owner.contains(&"zebra private plan".to_string()), "{owner:?}");
    for found in [&own, &owner] {
        assert!(!found.iter().any(|t| t.contains("orphan")), "an unresolved message never shows: {found:?}");
    }
}

// LOOM-316, the same class as review r3 S7: an item's channel, its thread and `room show` give a session another
// session's desk words never, the owner always.
#[test]
fn an_items_stream_thread_and_show_keep_a_desk_message_private() {
    use loom::domain::ops::{channel, desk};
    let mut env = two_sessions("room-item-desk");
    let w = env.work("Desk on an item");
    let id = env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, "private about the item", Some(&w), vec![])).id;
    say(
        &mut env,
        &session("s2"),
        Post {
            to: Some("all".into()),
            work: Some(w.clone()),
            text: "public about the item".into(),
            ..Default::default()
        },
    );
    let texts = |ms: Vec<msg::Message>| ms.into_iter().map(|m| m.text).collect::<Vec<_>>();

    let w2 = w.clone();
    let other = read_as(&mut env, &session("s2"), move |r, ctx| channel::stream(r, ctx, &w2, None, true));
    assert_eq!(texts(other.posts.into_iter().map(|p| p.message).collect()), ["public about the item"]);
    let w2 = w.clone();
    assert_eq!(
        texts(read_as(&mut env, &session("s2"), move |r, ctx| room::thread(r, ctx, &w2))),
        ["public about the item"]
    );
    let id2 = id.clone();
    let shown = read_as(&mut env, &session("s2"), move |r, ctx| Ok(room::show(r, ctx, &id2).is_err()));
    assert!(shown, "another session can't open {id}");

    let w2 = w.clone();
    let owner = read(&mut env, move |r, ctx| channel::stream(r, ctx, &w2, None, true));
    assert_eq!(owner.posts.len(), 2, "the owner reads both");
    let mine = read_as(&mut env, &session("s1"), move |r, ctx| room::show(r, ctx, &id));
    assert_eq!(mine.message.text, "private about the item");
}

// `room wait` never hands over a message the caller may not read, nor a reply it may
// not read; a desk message to the owner reaches the supervisor as a notice with no words.
#[test]
fn wait_and_the_supervisor_never_read_another_sessions_desk() {
    use loom::domain::ops::desk;
    let mut env = two_sessions("room-wait-desk");
    env.start_session("s3");
    let id = say(
        &mut env,
        &human(),
        Post { to: Some("s1".into()), text: "owner to s1, privately".into(), ..Default::default() },
    );
    say(
        &mut env,
        &session("s1"),
        Post {
            kind: Kind::Reply,
            reply_to: Some(id.clone()),
            text: "s1's private answer".into(),
            ..Default::default()
        },
    );
    let other = env.try_as(&session("s2"), Source::Cli, |tx, ctx| room::take_reply(tx, ctx, &id));
    assert!(other.is_err(), "another session can't wait on the owner's desk words: {other:?}");
    let own = env.as_(&session("s1"), |tx, ctx| room::take_reply(tx, ctx, &id));
    assert_eq!(own.map(|m| m.text).as_deref(), Some("s1's private answer"), "the desk's session reads it");

    env.as_(&session("s3"), |tx, ctx| room::set_supervisor(tx, ctx, "s3", None, Some("owner asked")));
    let sent = env.as_(&session("s2"), |tx, ctx| desk::say(tx, ctx, "the private plan", None, vec![]));
    let sup = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s3", false));
    assert!(sup.iter().all(|m| !m.text.contains("private plan")), "{sup:?}");
    assert!(sup.iter().any(|m| m.text.starts_with(&format!("{}: ", sent.id))), "{sup:?}");
}

// A reply can't be written into another session's desk thread, and a session's question to
// the owner (desk words) never becomes a feed line, which `loom feed` shows any session.
#[test]
fn a_desk_is_not_replied_into_and_never_reaches_the_feed() {
    use loom::domain::ops::feed;
    let mut env = two_sessions("room-desk-feed");
    let private = say(
        &mut env,
        &session("s1"),
        Post {
            kind: Kind::Request,
            to: Some("owner".into()),
            text: "may I ship the narwhal?".into(),
            ..Default::default()
        },
    );
    let public = say(
        &mut env,
        &session("s1"),
        Post {
            kind: Kind::Request,
            to: Some("acme-a0".into()),
            text: "send me the walrus heads".into(),
            ..Default::default()
        },
    );
    let into = env.try_as(&session("s2"), Source::Cli, |tx, ctx| {
        msg::post(
            tx,
            ctx,
            &Post { kind: Kind::Reply, reply_to: Some(private.clone()), text: "sure".into(), ..Default::default() },
        )
    });
    assert!(into.is_err(), "s2 can't reply into s1's desk");
    let lines = read_as(&mut env, &session("s2"), |r, ctx| feed::page(r, ctx, &feed::FeedFilter::default()));
    let text: Vec<String> =
        lines.rows.iter().map(|l| format!("{} {}", l.text, l.outcome.clone().unwrap_or_default())).collect();
    let all = text.join("\n");
    assert!(all.contains("walrus"), "the public request is a feed line: {all} ({public})");
    assert!(!all.contains("narwhal"), "the desk question isn't: {all}");
}

/// A file sent on `desk` by `who`, the way an upload or `desk say --attach` records it.
fn desk_file(env: &mut Env, who: &Caller, desk: &str, name: &str) -> String {
    let dir = env.dir.join("artefacts");
    let stored = ops::artefact::store(&dir, name, b"notes on the desk").unwrap();
    let desk = desk.to_string();
    env.as_(who, move |tx, ctx| {
        let on = ops::artefact::On { work: None, msg: None, decision: None, desk: Some(&desk) };
        ops::artefact::record(tx, ctx, name, &stored, &on, None)
    })
    .id
}

fn feed_ids(env: &mut Env, f: loom::domain::ops::feed::FeedFilter) -> (Vec<String>, Option<String>) {
    let page = read(env, move |r, ctx| loom::domain::ops::feed::page(r, ctx, &f));
    (page.rows.into_iter().map(|l| l.id).collect(), page.next)
}

fn as_session(env: &mut Env, session: &str) {
    let owner = env.cfg.me.id.clone();
    env.db.set_viewer(Some(loom::store::Viewer { owner, session: Some(session.to_string()) }));
}

// An agent's `loom rebuild` replays every event, so the owner keeps the feed rows of other
// sessions' desks.
#[test]
fn an_agents_rebuild_keeps_the_owners_desk_feed_rows() {
    let mut env = two_sessions("room-rebuild-desk");
    desk_file(&mut env, &session("s1"), "s1", "desk-notes.md");
    let (before, _) = feed_ids(&mut env, Default::default());
    assert!(!before.is_empty(), "the desk file is a feed line for the owner");
    as_session(&mut env, "s2");
    env.as_(&session("s2"), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    env.db.set_viewer(None);
    assert_eq!(feed_ids(&mut env, Default::default()).0, before, "the rebuild read the whole log");
}

// A feed page an agent reads is full and says where the next one starts, though a hidden
// line sat in it.
#[test]
fn an_agents_feed_page_is_full_and_pages_on_past_a_hidden_line() {
    let mut env = two_sessions("room-feed-page");
    for i in 0..4 {
        say(
            &mut env,
            &session("s2"),
            Post {
                kind: Kind::Request,
                to: Some("acme-12".into()),
                text: format!("public ask {i}"),
                ..Default::default()
            },
        );
        env.advance(1);
    }
    desk_file(&mut env, &session("s1"), "s1", "hidden.md");
    as_session(&mut env, "s2");
    let f =
        |before: Option<String>| loom::domain::ops::feed::FeedFilter { limit: Some(3), before, ..Default::default() };
    let (first, next) = feed_ids(&mut env, f(None));
    assert_eq!(first.len(), 3, "{first:?}");
    let (second, _) = feed_ids(&mut env, f(Some(next.expect("a next page past the hidden line"))));
    assert_eq!(second.len(), 1, "{second:?}");
    env.db.set_viewer(None);
}

/// A message to a session that has ended waits in its mailbox for the next session that takes the name and
/// says so; a reply to loom's own notice is refused at once instead of reaching nobody.
#[test]
fn a_message_to_an_ended_session_waits_and_a_reply_to_a_notice_is_refused() {
    let mut env = two_sessions("room-ended");
    env.start_session("s3");
    env.as_(&session("s3"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-qa"));
    env.as_(&session("s3"), |tx, ctx| ops::session::end(tx, ctx, "s3", "exit", None));
    let sent = env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, "acme-qa", "row 7 is blocked on the login"));
    assert!(sent.recipients.is_empty());
    assert!(sent.note.as_deref().is_some_and(|n| n.contains("mailbox")), "{:?}", sent.note);
    env.start_session("s4");
    env.as_(&session("s4"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-qa"));
    let got = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s4", false));
    assert!(got.iter().any(|m| m.id == sent.id), "the next acme-qa gets it: {got:?}");

    env.as_(&human(), |tx, _| {
        tx.upsert_actor(&Actor {
            id: "service:loom".into(),
            kind: ActorKind::Service,
            name: None,
            gh_login: None,
            linear_id: None,
            is_self: false,
        })
    });
    let loom_ctx = loom::cli::app::Caller { actor_id: Some("service:loom".into()), ..Default::default() };
    let notice = env.as_(&loom_ctx, |tx, ctx| msg::send(tx, ctx, "acme-12", "overlap: ux-integration and item-9"));
    let reply = Post {
        kind: Kind::Reply,
        reply_to: Some(notice.id.clone()),
        text: "that branch is gone".into(),
        ..Default::default()
    };
    let err = env.try_as(&session("s1"), Source::Cli, |tx, ctx| msg::post(tx, ctx, &reply)).unwrap_err();
    assert!(err.message.contains("loom's own notice"), "{}", err.message);
}

/// REVIEW repro: the held mail must reach the next session that takes the name, whatever case the sender typed.
#[test]
fn review_held_mail_reaches_the_name_in_any_case() {
    let mut env = two_sessions("review-room-case");
    env.start_session("s3");
    env.as_(&session("s3"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Umi"));
    env.as_(&session("s3"), |tx, ctx| ops::session::end(tx, ctx, "s3", "exit", None));
    let sent = env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, "umi", "row 7 is blocked on the login"));
    assert!(sent.note.as_deref().is_some_and(|n| n.contains("mailbox")), "{:?}", sent.note);
    env.start_session("s4");
    env.as_(&session("s4"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Umi"));
    let got = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s4", false));
    assert!(got.iter().any(|m| m.id == sent.id), "the next Umi gets it: {got:?}");
}

/// REVIEW repro: a reply to a question from a named session that has since ended waits for the name too.
#[test]
fn review_reply_to_an_ended_named_session_reaches_its_successor() {
    let mut env = two_sessions("review-room-reply");
    env.start_session("s3");
    env.as_(&session("s3"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Umi"));
    let q = ask(&mut env, &session("s3"), "acme-12", "which branch?");
    env.as_(&session("s3"), |tx, ctx| ops::session::end(tx, ctx, "s3", "usage limit", None));
    let reply = Post { kind: Kind::Reply, reply_to: Some(q), text: "item-9".into(), ..Default::default() };
    let sent = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &reply));
    env.start_session("s4");
    env.as_(&session("s4"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Umi"));
    let got = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s4", false));
    assert!(got.iter().any(|m| m.id == sent.id), "the restarted Umi gets the answer: {got:?} note {:?}", sent.note);
}

/// The inbox the hooks module polls, as it would see it: what wakes the session and what asks it to resume a subagent.
fn inbox(env: &mut Env, sid: &str) -> Vec<loom::domain::model::InboxItem> {
    env.as_(&session(sid), |tx, ctx| ops::inbox::list(tx, ctx, sid))
}

#[test]
fn item_561_a_reply_to_a_finished_subagents_question_reaches_its_session_with_no_resume_prompt() {
    let mut env = two_sessions("room-561-reply");
    let w = env.work("room");
    let run = env.subagent("s1", "ag-aa11cc22", &w);
    let q = ask(&mut env, &agent("s1", "ag-aa11cc22"), "acme-a0", "is the qa lock free?");
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));

    let reply = Post { kind: Kind::Reply, reply_to: Some(q.clone()), text: "free now".into(), ..Default::default() };
    let back = env.as_(&session("s2"), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(back.recipients, vec!["s1".to_string()], "the session that asked, not a finished mailbox");
    assert!(back.note.as_deref().is_some_and(|n| n.contains("reached its session")), "{:?}", back.note);
    let main = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false));
    assert!(main.iter().any(|m| m.id == back.id), "{main:?}");
    let items = inbox(&mut env, "s1");
    let it = items.iter().find(|i| i.data.get("msg").and_then(|v| v.as_str()) == Some(back.id.as_str())).unwrap();
    assert!(it.stopped_agent.is_none() && it.data.get("to_agent").is_none(), "no resume prompt: {it:?}");

    // The session's own reply to its finished subagent stays the subagent's and never wakes the session.
    let q2 = ask(&mut env, &agent("s1", "ag-aa11cc22"), "parent", "which branch?");
    let own = Post { kind: Kind::Reply, reply_to: Some(q2), text: "item-1-x".into(), ..Default::default() };
    let own = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &own));
    assert_eq!(own.recipients, vec!["s1/ag-aa11cc22".to_string()]);
    let items = inbox(&mut env, "s1");
    assert!(
        items.iter().all(|i| i.data.get("msg").and_then(|v| v.as_str()) != Some(own.id.as_str())),
        "its own reply is no mail for it: {items:?}"
    );
}

#[test]
fn item_561_mail_that_reached_a_subagent_before_it_finished_wakes_its_session_as_mail() {
    let mut env = two_sessions("room-561-late");
    let w = env.work("room");
    let run = env.subagent("s2", "ag-77aa88bb", &w);
    let id = ask(&mut env, &session("s1"), "acme-a0/builder-1", "which fixture?");
    env.as_(&session("s2"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    let items = inbox(&mut env, "s2");
    let it = items.iter().find(|i| i.data.get("msg").and_then(|v| v.as_str()) == Some(id.as_str())).unwrap();
    assert!(it.stopped_agent.is_none(), "no resume prompt");
    assert!(it.data.get("to_agent").is_none(), "it wakes the session as its own mail");
    assert_eq!(it.data.get("for_agent").and_then(|v| v.as_str()), Some("ag-77aa88bb"));
}

#[test]
fn item_561_nobody_is_reminded_of_their_own_request() {
    let mut env = two_sessions("room-561-own");
    let w = env.work("room");
    let run = env.subagent("s1", "ag-11bb22cc", &w);
    // The main agent asks its own subagent, which finishes without answering.
    ask(&mut env, &session("s1"), "acme-12/builder-1", "push when green");
    env.as_(&session("s1"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    // A live subagent asks everyone: its own session is no one to chase.
    let run2 = env.subagent("s1", "ag-33dd44ee", &w);
    ask(&mut env, &agent("s1", "ag-33dd44ee"), "all", "anyone on the qa lock?");
    env.advance(24 * 60);
    let chased = env.as_(&human(), |tx, ctx| room::chase(tx, ctx));
    assert_eq!(chased.resent, 1, "only the other session is reminded: {chased:?}");
    let chases = |env: &mut Env, sid: &str| inbox(env, sid).into_iter().filter(|i| i.kind == ty::MSG_CHASED).count();
    assert_eq!(chases(&mut env, "s1"), 0, "no 'still waiting for your reply' about its own questions");
    assert_eq!(chases(&mut env, "s2"), 1);
    let _ = run2;
}

#[test]
fn item_561_a_mid_turn_parent_gets_its_builders_message() {
    let mut env = two_sessions("room-561-midturn");
    let w = env.work("room");
    env.subagent("s2", "ag-55dd66ee", &w);
    // A process check on another session's start took the parent for gone while it ran a long turn.
    env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, "s2", "process gone", None));
    let up = env.as_(&agent("s2", "ag-55dd66ee"), |tx, ctx| msg::send(tx, ctx, "parent", "round 2 pushed"));
    assert_eq!(up.recipients, vec!["s2".to_string()], "delivered, not put in a mailbox");
    assert!(up.note.is_none(), "{:?}", up.note);
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false)).iter().any(|m| m.id == up.id));
}

#[test]
fn item_561_the_same_hand_back_is_delivered_once() {
    let mut env = two_sessions("room-561-once");
    let w = env.work("room");
    env.subagent("s2", "ag-55dd66ee", &w);
    let me = agent("s2", "ag-55dd66ee");
    let report = "done: PR open, 4 commits, tests pass";
    let first = env.as_(&me, |tx, ctx| msg::send(tx, ctx, "parent", report));
    env.advance(5);
    let again = env.as_(&me, |tx, ctx| msg::send(tx, ctx, "parent", report));
    assert_eq!(again.id, first.id, "the second post is the first message");
    assert!(again.note.as_deref().is_some_and(|n| n.contains("not sent again")), "{:?}", again.note);
    let got = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false));
    assert_eq!(got.iter().filter(|m| m.text == report).count(), 1, "{got:?}");
    // Other words, or the same words an hour later, are new messages.
    let other = env.as_(&me, |tx, ctx| msg::send(tx, ctx, "parent", "round 2 pushed"));
    assert_ne!(other.id, first.id);
    env.advance(61);
    let later = env.as_(&me, |tx, ctx| msg::send(tx, ctx, "parent", report));
    assert_ne!(later.id, first.id);
}

fn status_of(env: &mut Env, id: &str) -> Option<loom::domain::ops::request::Status> {
    read(env, |r, ctx| room::show(r, ctx, id)).status
}

#[test]
fn item_561_a_request_moves_open_accepted_running_done_and_reminders_stop_once_accepted() {
    use loom::domain::ops::request::{self, Status};
    let mut env = two_sessions("room-561-status");
    let id = ask(&mut env, &session("s1"), "acme-a0", "run the qa check on the new head");
    assert_eq!(status_of(&mut env, &id), Some(Status::Open));
    let acc = env.as_(&session("s2"), |tx, ctx| request::advance(tx, ctx, &id, Status::Accepted, None));
    assert_eq!(acc.recipients, vec!["s1".to_string()], "the asker hears it");
    assert_eq!(status_of(&mut env, &id), Some(Status::Accepted));
    // Accepted: nobody is reminded any more, though the asker still waits on the result.
    env.advance(30);
    assert_eq!(env.as_(&human(), |tx, ctx| room::chase(tx, ctx)).resent, 0);
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    let s2 = who.members.iter().find(|m| m.handle == "acme-a0").unwrap();
    assert!(s2.owes.iter().any(|o| o.contains("(accepted)")), "{:?}", s2.owes);
    // A progress note is no answer for `ask --wait`.
    assert!(env.as_(&session("s1"), |tx, ctx| room::take_reply(tx, ctx, &id)).is_none());
    env.as_(&session("s2"), |tx, ctx| request::advance(tx, ctx, &id, Status::Running, Some("on it")));
    assert_eq!(status_of(&mut env, &id), Some(Status::Running));
    env.as_(&session("s2"), |tx, ctx| request::advance(tx, ctx, &id, Status::Done, Some("qa passed on 3f2a1c")));
    assert_eq!(status_of(&mut env, &id), Some(Status::Done));
    let got = env.as_(&session("s1"), |tx, ctx| room::take_reply(tx, ctx, &id)).expect("the result");
    assert_eq!(got.text, "qa passed on 3f2a1c");
    let err = env.try_as(&session("s2"), Source::Cli, |tx, ctx| request::advance(tx, ctx, &id, Status::Running, None));
    assert!(err.unwrap_err().message.contains("already done"));
    // Only a member it reached moves it on.
    let other = ask(&mut env, &session("s1"), "acme-a0", "and the prod check?");
    let err =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| request::advance(tx, ctx, &other, Status::Accepted, None));
    assert!(err.unwrap_err().message.contains("wasn't addressed to you"));
}

#[test]
fn item_561_cancel_and_reroute_tell_the_receiver() {
    use loom::domain::ops::request::{self, Status};
    let mut env = two_sessions("room-561-cancel");
    env.start_session("s3");
    env.as_(&session("s3"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-b7"));
    let id = ask(&mut env, &session("s1"), "acme-a0", "deploy cm to qa");
    let err = env.try_as(&session("s2"), Source::Cli, |tx, ctx| request::cancel(tx, ctx, &id, None));
    assert!(err.unwrap_err().message.contains("asker"), "only the asker cancels");
    let moved = env.as_(&session("s1"), |tx, ctx| request::reroute(tx, ctx, &id, "acme-b7", Some("acme-a0 is busy")));
    assert_eq!(moved.cancelled.recipients, vec!["s2".to_string()], "the old receiver is told");
    assert_eq!(moved.asked.recipients, vec!["s3".to_string()]);
    assert_eq!(status_of(&mut env, &id), Some(Status::Cancelled));
    assert_eq!(status_of(&mut env, &moved.asked.id), Some(Status::Open));
    let told = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false));
    let line = told.iter().find(|m| m.id == moved.cancelled.id).expect("s2 hears where it went");
    assert!(line.text.contains(&moved.asked.id) && msg::line(line).contains("status cancelled"), "{}", msg::line(line));
    let new = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s3", false));
    assert!(new.iter().any(|m| m.id == moved.asked.id && m.text == "deploy cm to qa"));
    let gone = env.as_(&session("s1"), |tx, ctx| request::cancel(tx, ctx, &moved.asked.id, Some("done by hand")));
    assert_eq!(gone.recipients, vec!["s3".to_string()]);
    assert_eq!(status_of(&mut env, &moved.asked.id), Some(Status::Cancelled));
    env.advance(24 * 60);
    assert_eq!(env.as_(&human(), |tx, ctx| room::chase(tx, ctx)).resent, 0, "nothing cancelled is chased");
}

#[test]
fn item_561_room_inbox_lists_unread_owed_asked_and_stuck_owner_questions() {
    use loom::domain::ops::request;
    let mut env = two_sessions("room-561-inbox");
    let d = env.as_(&human(), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &loom::domain::input::DecisionAsk {
                kind: DecisionKind::Approval,
                what: "acme release approval".into(),
                ask: "Approve the release?".into(),
                unblocks: "the release".into(),
                options: vec!["Approve".into(), "Hold".into()],
                gate_for: None,
                work_id: None,
            },
        )
    });
    let asked = ask(&mut env, &session("s2"), "acme-12", "review my PR");
    let p = Post {
        kind: Kind::Request,
        to: Some("acme-12".into()),
        text: "tag the release".into(),
        covered_by: Some(d.id.clone()),
        ..Default::default()
    };
    let covered = env.as_(&session("s2"), |tx, ctx| msg::post(tx, ctx, &p));
    let mine = ask(&mut env, &session("s1"), "acme-a0", "which head?");
    let ib = read_as(&mut env, &session("s1"), |r, ctx| request::inbox(r, ctx));
    assert_eq!(ib.unread.len(), 2);
    assert_eq!(ib.owes.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), vec![asked.as_str(), covered.id.as_str()]);
    assert_eq!(ib.owes[1].covered_by.as_deref(), Some(d.id.as_str()), "a request names the approval that covers it");
    assert_eq!(ib.asked.iter().map(|q| q.id.as_str()).collect::<Vec<_>>(), vec![mine.as_str()]);
    let line = msg::line(&read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false))[1]);
    assert!(line.contains(&format!("covered by {}", d.id)), "{line}");
}

#[test]
fn item_561_an_owner_question_open_over_an_hour_is_shown_to_its_asker_once() {
    use loom::domain::ops::request;
    let mut env = two_sessions("room-561-stuck");
    let d = env.as_(&session("s2"), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &loom::domain::input::DecisionAsk {
                kind: DecisionKind::Decision,
                what: "acme vault cleanup".into(),
                ask: "Purge the leftover test secrets?".into(),
                unblocks: "the cleanup".into(),
                options: vec!["Purge".into(), "Leave".into()],
                gate_for: None,
                work_id: None,
            },
        )
    });
    env.advance(30);
    assert_eq!(env.as_(&human(), |tx, ctx| room::chase(tx, ctx)).stuck, 0, "not yet");
    assert!(read_as(&mut env, &session("s2"), |r, ctx| request::inbox(r, ctx)).stuck.is_empty());
    env.advance(35);
    assert_eq!(env.as_(&human(), |tx, ctx| room::chase(tx, ctx)).stuck, 1);
    assert_eq!(env.as_(&human(), |tx, ctx| room::chase(tx, ctx)).stuck, 0, "once");
    let told = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s2", false));
    assert!(told.iter().any(|m| m.text.starts_with(&d.id) && m.text.contains("waited on the owner")), "{told:?}");
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false)).is_empty(), "only its asker");
    let stuck = read_as(&mut env, &session("s2"), |r, ctx| request::inbox(r, ctx)).stuck;
    assert_eq!(stuck.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), vec![d.id.as_str()]);
}

/// A cancel reaches a member that got the request after it was sent (from a mailbox).
#[test]
fn review_f47_cancel_reaches_a_member_that_got_it_from_a_mailbox() {
    use loom::domain::ops::request::{self, Status};
    let mut env = two_sessions("room-f47-mailbox");
    let id = ask(&mut env, &session("s1"), "acme-qa", "run the qa check");
    env.start_session("s3");
    env.as_(&session("s3"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "acme-qa"));
    assert!(read(&mut env, |r, ctx| msg::list(r, ctx.now, "s3", false)).iter().any(|m| m.id == id));
    let gone = env.as_(&session("s1"), |tx, ctx| request::cancel(tx, ctx, &id, None));
    assert_eq!(gone.recipients, vec!["s3".to_string()], "the member that has it is told");
    assert_eq!(status_of(&mut env, &id), Some(Status::Cancelled));
}

/// Accepting and then closing a request with the same words are two steps, not one message.
#[test]
fn review_f48_accept_then_done_with_the_same_words_both_count() {
    use loom::domain::ops::request::{self, Status};
    let mut env = two_sessions("room-f48");
    let id = ask(&mut env, &session("s1"), "acme-a0", "deploy cm to qa");
    env.as_(&session("s2"), |tx, ctx| request::advance(tx, ctx, &id, Status::Accepted, Some("on it")));
    env.as_(&session("s2"), |tx, ctx| request::advance(tx, ctx, &id, Status::Done, Some("on it")));
    assert_eq!(status_of(&mut env, &id), Some(Status::Done));
}

/// The owner cancels a session's request: the receiver is told, not the asker.
#[test]
fn review_r2_f47_the_owners_cancel_tells_the_receiver() {
    use loom::domain::ops::request::{self, Status};
    let mut env = two_sessions("room-r2-f47");
    let id = ask(&mut env, &session("s1"), "acme-a0", "deploy cm to qa");
    let gone = env.as_(&human(), |tx, ctx| request::cancel(tx, ctx, &id, Some("not needed")));
    assert_eq!(gone.recipients, vec!["s2".to_string()], "{gone:?}");
    assert_eq!(status_of(&mut env, &id), Some(Status::Cancelled));
}

// A channel counts the unread messages that name the owner; reading the channel clears both counts, and
// the owner's own words or a message about someone else never count.
#[test]
fn channels_count_unread_mentions_of_the_owner_until_read() {
    use loom::domain::ops::channel;
    let mut env = two_sessions("room-mentions");
    let w = env.work("Mention counts");
    let about = |text: &str| Post { to: Some("all".into()), text: text.into(), work: Some(w.clone()), ..Default::default() };
    say(&mut env, &session("s1"), about("@owner the QA deploy is green, can I merge?"));
    say(&mut env, &session("s2"), about("@acme-12 rebased on main"));
    say(&mut env, &session("s1"), about("for @me: screenshots are in"));
    say(&mut env, &human(), about("@owner noted"));
    let get = |env: &mut Env, id: &str| {
        read(env, |r, ctx| channel::channels(r, ctx)).into_iter().find(|c| c.id == id).unwrap()
    };
    let item = get(&mut env, &w);
    assert_eq!((item.unread, item.mentions), (3, 2), "two name the owner; the owner's own message is read");
    env.as_(&human(), |tx, ctx| channel::mark_read(tx, ctx, &w, None));
    let item = get(&mut env, &w);
    assert_eq!((item.unread, item.mentions), (0, 0));
    say(&mut env, &session("s2"), about("@Owner one more question."));
    assert_eq!(get(&mut env, &w).mentions, 1, "any case, trailing punctuation");
    // Each post says whether it names the owner, by the same rule, for "For you".
    // An agent's chatter is muted for the owner; what names the owner still shows.
    let page = read(&mut env, |r, ctx| channel::stream(r, ctx, &w, None, false));
    let flagged: Vec<(&str, bool)> = page.posts.iter().map(|p| (p.message.text.as_str(), p.for_owner)).collect();
    for (text, want) in [
        ("@owner the QA deploy is green, can I merge?", true),
        ("for @me: screenshots are in", true),
        ("@Owner one more question.", true),
    ] {
        assert!(flagged.contains(&(text, want)), "{text}: {flagged:?}");
    }
    assert!(!flagged.iter().any(|(text, _)| *text == "@acme-12 rebased on main"), "{flagged:?}");
    assert_eq!(page.notices_hidden, 1);
    let all = read(&mut env, |r, ctx| channel::stream(r, ctx, &w, None, true));
    assert!(all.posts.iter().any(|p| p.message.text == "@acme-12 rebased on main" && !p.for_owner));
}

/// No table an agent's `db query` can read carries another session's desk words: not the
/// message index (`event_fts` and its FTS5 shadow tables), not the archive, not any rollup. Every column of every
/// table is searched for the hidden word, so a new table that copies message text fails here too.
#[test]
fn r1_d_s1_no_table_leaks_another_sessions_desk_words_to_db_query() {
    use loom::domain::ops::desk;
    use loom::store::readonly;
    let mut env = two_sessions("r1-ds1");
    env.as_(&session("s1"), |tx, ctx| desk::say(tx, ctx, "the privatecobaltlaunch plan", None, vec![]));
    // A desk file's name too (it was a run's "doing" in `run_activity`).
    desk_file(&mut env, &session("s1"), "s1", "zebrafinchcobaltlaunch.md");
    let kinds: Vec<String> =
        [ty::MSG_SENT, ty::MSG_RECEIVED, ty::MSG_CHASED, ty::MSG_ESCALATED, ty::ARTEFACT_ADDED, ops::team::HELD]
            .map(String::from)
            .to_vec();
    let path = env.db.path().to_path_buf();
    let upto = readonly::max_seq(&path).unwrap();
    let q = loom::store::EventQuery { kinds: kinds.clone(), ..Default::default() };
    let owner = env.cfg.me.id.clone();
    env.db.set_viewer(Some(loom::store::Viewer { owner, session: Some("s2".into()) }));
    let seen = env.db.read(|r| r.events(&q)).unwrap().into_iter().map(|e| e.seq).collect();
    env.db.set_viewer(None);
    let hidden = readonly::hidden(&path, &kinds, &seen, upto).unwrap();
    assert!(!hidden.seqs.is_empty(), "the desk message is hidden from s2");
    let tables = readonly::query(
        &path,
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
        &[],
        usize::MAX,
    )
    .unwrap()
    .rows;
    let mut checked = 0;
    for t in tables.iter().filter_map(|r| r.get("name").and_then(|v| v.as_str()).map(str::to_string)) {
        let cols =
            readonly::query(&path, &format!("SELECT name FROM pragma_table_info('{t}')"), &[], usize::MAX).unwrap().rows;
        for c in cols.iter().filter_map(|r| r.get("name").and_then(|v| v.as_str())) {
            let sql = format!(
                // The word's tail: FTS5 stores a term after the prefix it shares with the term before it.
                "SELECT count(*) AS n FROM \"{t}\" WHERE instr(CAST(\"{c}\" AS BLOB), CAST('cobaltlaunch' AS BLOB)) > 0"
            );
            let got = readonly::query_as_agent(&path, &sql, &hidden, 10);
            if let Ok(got) = got {
                let n = got.rows[0].get("n").and_then(|v| v.as_i64()).unwrap_or(0);
                assert_eq!(n, 0, "{t}.{c} gives an agent another session's desk words");
            }
            checked += 1;
        }
    }
    assert!(checked > 50, "every table was searched ({checked} columns)");
    // The FTS index itself, by MATCH.
    let m = readonly::query_as_agent(
        &path,
        "SELECT rowid FROM event_fts WHERE event_fts MATCH 'privatecobaltlaunch'",
        &hidden,
        10,
    );
    assert!(m.as_ref().map_or(true, |t| t.rows.is_empty()), "{m:?}");
}

#[cfg(unix)]
#[test]
fn the_sweeper_closes_a_killed_agent_run_without_waiting_for_a_heartbeat() {
    let mut env = two_sessions("room-agent-exited");
    let work = env.work("Run a worker");
    let run = env.subagent("s2", "ag-deadbeef", &work);
    let mut process = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    env.as_(&agent("s2", "ag-deadbeef"), |tx, _| ops::run::track_agent_process(tx, &run, process.id()));
    process.kill().unwrap();
    process.wait().unwrap();
    let lost = env.as_(&session("s2"), ops::run::sweep);
    assert!(lost.iter().any(|lost| lost.id == run.id && lost.exec_state == ExecState::Lost));
}

/// A pid a live run holds is never recorded for a second run, but only while it is the process on record: a pid the
/// system gave to a later process (its start differs from the recorded one) is held by no one.
#[cfg(unix)]
#[test]
fn a_pid_is_held_only_by_the_process_on_record() {
    let mut env = two_sessions("room-agent-held");
    let mut child = std::process::Command::new("sleep").arg("60").spawn().unwrap();
    let pid = child.id();
    let work = env.work("Run a worker");
    let (first, second) = (env.subagent("s2", "ag-1", &work), env.subagent("s2", "ag-2", &work));
    let tracked = |env: &mut Env, run: &Run| env.db.read(|r| ops::run::agent_process(r, run)).unwrap();
    env.as_(&agent("s2", "ag-1"), |tx, _| ops::run::track_agent_process(tx, &first, pid));
    env.as_(&agent("s2", "ag-2"), |tx, _| ops::run::track_agent_process(tx, &second, pid));
    assert_eq!(tracked(&mut env, &first), Some(pid));
    assert_eq!(tracked(&mut env, &second), None, "the same process, which a live run holds");
    // The first run's record is of an earlier process that had this pid.
    env.as_(&session("s2"), |tx, _| tx.set_meta(&format!("run.agent_start.{}", first.id), "1000"));
    env.as_(&agent("s2", "ag-2"), |tx, _| ops::run::track_agent_process(tx, &second, pid));
    assert_eq!(tracked(&mut env, &second), Some(pid), "a pid given to a later process is not the one held");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A subagent whose session was reopened under a new process works again at its next tool call, whether the sweep had
/// marked its run lost or it had completed, and the next sweep leaves it running. A heartbeat that isn't the agent's
/// own (a lock's renewer thread) brings neither back.
#[cfg(unix)]
#[test]
fn a_subagent_resumed_under_a_new_process_is_tracked_under_it() {
    let mut env = two_sessions("room-agent-resumed");
    let mut exited = std::process::Command::new("true").spawn().unwrap();
    let old = exited.id();
    exited.wait().unwrap();
    let now = std::process::id();
    for (id, completed) in [("ag-1057", false), ("ag-d04e", true)] {
        let work = env.work("Run a worker");
        let run = env.subagent("s2", id, &work);
        env.as_(&agent("s2", id), |tx, _| ops::run::track_agent_process(tx, &run, old));
        if completed {
            env.as_(&session("s2"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
        }
        env.as_(&session("s2"), ops::run::sweep);
        let stopped = if completed { ExecState::Completed } else { ExecState::Lost };
        assert_eq!(env.run(&run.id).exec_state, stopped);

        env.as_(&agent("s2", id), |tx, ctx| ops::run::heartbeat(tx, ctx, &run.id));
        assert_eq!(env.run(&run.id).exec_state, stopped, "a renewer that outlives its agent brings nothing back");

        env.as_(&agent("s2", id), |tx, ctx| ops::run::heartbeat_from_agent(tx, ctx, &run.id, Some(id), None, || Some(now)));
        assert_eq!(env.run(&run.id).exec_state, ExecState::Running, "{id}: its own tool call does");
        env.as_(&session("s2"), ops::run::sweep);
        assert_eq!(env.run(&run.id).exec_state, ExecState::Running, "{id}: and it is tracked under the new process");
    }
}

/// A start is the agent itself at work: its lost run is back at once, not at whichever heartbeat comes next. The
/// process the runtime names for the agent is the one to watch; the runtime's own stands in only once that is gone.
#[cfg(unix)]
#[test]
fn a_resumed_subagent_is_revived_by_its_start_and_watched_under_its_own_process() {
    let mut env = two_sessions("room-agent-start");
    let mut exited = std::process::Command::new("true").spawn().unwrap();
    let gone = exited.id();
    exited.wait().unwrap();
    let (own, host) = (std::process::id(), std::os::unix::process::parent_id());
    let work = env.work("Run a worker");
    let run = env.subagent("s2", "ag-1057", &work);
    let tracked = |env: &mut Env| {
        let key = format!("run.agent_pid.{}", run.id);
        env.db.read(|r| r.meta(&key)).unwrap().map(|pid| pid.parse::<u32>().unwrap())
    };
    let start = |env: &mut Env, named, host| {
        env.as_(&session("s2"), |tx, ctx| ops::run::resumed(tx, ctx, &run, named, || host));
        tracked(env)
    };
    let call = |env: &mut Env, named, host| {
        env.as_(&agent("s2", "ag-1057"), |tx, ctx| {
            ops::run::heartbeat_from_agent(tx, ctx, &run.id, Some("ag-1057"), named, || host)
        });
        tracked(env)
    };

    assert_eq!(start(&mut env, None, Some(gone)), Some(gone), "none recorded: the host's");
    env.as_(&session("s2"), ops::run::sweep);
    assert_eq!(env.run(&run.id).exec_state, ExecState::Lost);
    assert_eq!(start(&mut env, None, Some(host)), Some(host), "the recorded one is gone: the host's");
    assert_eq!(env.run(&run.id).exec_state, ExecState::Running, "back with its start");

    assert_eq!(call(&mut env, Some(own), None), Some(own), "a tool call's own process, though the recorded one lives");
    assert_eq!(start(&mut env, None, Some(host)), Some(own), "the host's never replaces one that lives");
    assert_eq!(call(&mut env, None, Some(host)), Some(own));
    assert_eq!(start(&mut env, Some(host), None), Some(host), "a start's own process too");
    assert_eq!(call(&mut env, Some(0), None), Some(host), "0 names no process");
}

#[test]
fn naming_a_subagent_keeps_the_parent_session_handle() {
    let mut env = two_sessions("room-agent-rename");
    let work = env.work("Read local history");
    let run = env.subagent("s2", "ag-77aa88bb", &work);
    let caller = agent("s2", "ag-77aa88bb");
    let name = env.as_(&caller, |tx, ctx| ops::names::name_agent(tx, ctx, &run, "History"));
    assert_eq!(name, "acme-a0/History");
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    assert!(who.members.iter().any(|member| member.handle == "acme-a0/History"));
    assert!(who.members.iter().any(|member| member.handle == "acme-a0"));
    let sent = env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, &name, "Check the history"));
    assert_eq!(sent.recipients, ["s2/ag-77aa88bb"]);
}
