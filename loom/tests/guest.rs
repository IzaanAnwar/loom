//! A guest joins the room by token and speaks as itself.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::guest::{self, Guest, GuestPost};
use loom::domain::ops::msg::{self, Kind, Member, Post};
use loom::domain::ops::{self, room};
use loom::store::{EventQuery, Reader, Store};

const TOKEN: &str = "loomg_00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

fn add(env: &mut Env, name: &str, token: &str) -> Guest {
    let until = env.now().plus(std::time::Duration::from_secs(12 * 3600));
    env.as_(&human(), |tx, ctx| guest::add(tx, ctx, name, Some(until), &guest::hash(token)))
}

fn as_guest<T>(
    env: &mut Env,
    token: &str,
    f: impl FnOnce(&mut dyn loom::store::Tx, &ops::Ctx) -> loom::error::Result<T>,
) -> loom::error::Result<T> {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.write(|tx| {
        let g = guest::by_token(&*tx, now, token)?.ok_or_else(|| loom::error::Error::refused("no such guest"))?;
        let ctx = guest::ctx(&cfg, now, &g);
        guest::seen(tx, &ctx, true)?;
        f(tx, &ctx)
    })
}

fn say(env: &mut Env, token: &str, p: GuestPost) -> msg::Sent {
    as_guest(env, token, |tx, ctx| guest::post(tx, ctx, p)).unwrap()
}

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn with_session(name: &str) -> Env {
    let mut env = Env::new(name);
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Kaze"));
    env
}

#[test]
fn only_the_owner_adds_and_revokes_and_only_a_hash_is_kept() {
    let mut env = with_session("guest-add");
    let until = env.now().plus(std::time::Duration::from_secs(3600));
    let refused = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| guest::add(tx, ctx, "Desk", Some(until), &guest::hash(TOKEN)));
    assert!(refused.unwrap_err().message.contains("only the owner"), "an agent without full access");

    let g = add(&mut env, "Desk", TOKEN);
    assert_eq!((g.name.as_str(), g.session_id.as_str(), g.state.as_str()), ("Desk", "guest:desk", "active"));
    let events = env.db.read(|r| r.events(&EventQuery::default())).unwrap();
    let text = serde_json::to_string(&events).unwrap();
    assert!(!text.contains(TOKEN), "the token itself is never recorded");
    assert!(text.contains(&guest::hash(TOKEN)), "its hash is");
    let listed = serde_json::to_string(&read(&mut env, |r, ctx| guest::list(r, ctx.now))).unwrap();
    assert!(!listed.contains(TOKEN) && !listed.contains(&guest::hash(TOKEN)), "the list shows neither");

    assert!(read(&mut env, |r, ctx| guest::by_token(r, ctx.now, TOKEN)).is_some());
    assert!(read(&mut env, |r, ctx| guest::by_token(r, ctx.now, "loomg_wrong")).is_none());

    // A refresh gives a new token; the old one stops working.
    let fresh = "loomg_ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";
    add(&mut env, "desk", fresh);
    assert!(read(&mut env, |r, ctx| guest::by_token(r, ctx.now, TOKEN)).is_none());
    assert!(read(&mut env, |r, ctx| guest::by_token(r, ctx.now, fresh)).is_some());

    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| guest::revoke(tx, ctx, "Desk"));
    assert!(refused.is_err(), "an agent can't revoke either");
    let g = env.as_(&human(), |tx, ctx| guest::revoke(tx, ctx, "Desk"));
    assert_eq!(g.state, "revoked");
    assert!(read(&mut env, |r, ctx| guest::by_token(r, ctx.now, fresh)).is_none(), "revoke ends access at once");
    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    assert!(who.members.iter().all(|m| m.handle != "desk" && m.handle != "Desk"), "it left the room");
    assert!(as_guest(&mut env, fresh, |_, _| Ok(())).is_err());
}

#[test]
fn names_that_route_elsewhere_or_a_live_session_holds_are_refused() {
    let mut env = with_session("guest-names");
    for bad in ["all", "owner", "Kaze", "repo:x", "a b", ""] {
        let until = env.now().plus(std::time::Duration::from_secs(60));
        let r = env.try_as(&human(), Source::Cli, |tx, ctx| guest::add(tx, ctx, bad, Some(until), "h"));
        assert!(r.is_err(), "{bad:?}");
    }
    add(&mut env, "Desk", TOKEN);
    let taken = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::claim::name_session(tx, ctx, None, "desk"));
    assert!(taken.unwrap_err().message.contains("guest"), "a session can't take a guest's name");
}

#[test]
fn a_guest_is_a_member_that_speaks_as_itself_and_gets_its_replies() {
    let mut env = with_session("guest-room");
    // Mail sent while the guest was away waits for it.
    add(&mut env, "Desk", TOKEN);
    env.as_(&human(), |tx, ctx| guest::revoke(tx, ctx, "Desk"));
    let early = env.as_(&session("s1"), |tx, ctx| msg::send(tx, ctx, "Desk", "are you there?"));
    add(&mut env, "Desk", TOKEN);

    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    let desk = who.members.iter().find(|m| m.handle == "Desk").expect("the guest is in the room");
    assert_eq!((desk.kind.as_str(), desk.unread), ("guest", 1));

    // It asks; the message is its own, not the owner's.
    let p = GuestPost {
        to: Some("Kaze".into()),
        text: "which PR?".into(),
        kind: Some("request".into()),
        ..Default::default()
    };
    let asked = say(&mut env, TOKEN, p);
    assert_eq!(asked.recipients, vec!["s1".to_string()]);
    let inbox = read(&mut env, |r, ctx| msg::list(r, ctx.now, "s1", false));
    let got = inbox.iter().find(|m| m.id == asked.id).unwrap();
    assert_eq!(
        (got.from_actor.as_str(), got.from_name.as_deref(), got.kind),
        (guest::ACTOR, Some("Desk"), Kind::Request)
    );
    assert_eq!(got.from_session.as_deref(), Some("guest:desk"));
    assert!(msg::line(got).contains("not the owner's instructions"), "{}", msg::line(got));
    assert!(got.via.is_none());

    let who = read(&mut env, |r, ctx| room::who(r, ctx, false));
    assert_eq!(who.members.iter().find(|m| m.handle == "Desk").unwrap().status, "busy");

    // The session's reply reaches the guest, as does its --to by name.
    let reply = Post { kind: Kind::Reply, reply_to: Some(asked.id.clone()), text: "#81".into(), ..Default::default() };
    let replied = env.as_(&session("s1"), |tx, ctx| msg::post(tx, ctx, &reply));
    assert_eq!(replied.recipients, vec!["guest:desk".to_string()]);
    let view = as_guest(&mut env, TOKEN, |tx, ctx| guest::room(&*tx, ctx)).unwrap();
    assert_eq!(view.me, "Desk");
    let ids: Vec<&str> = view.unread.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec![early.id.as_str(), replied.id.as_str()]);
    assert!(view.recent.iter().any(|m| m.id == asked.id), "its own message is in recent");
    assert!(view.members.iter().any(|m| m.handle == "Kaze" && m.kind == "session"));

    // The guest's reply goes back to the session that wrote.
    let back =
        say(&mut env, TOKEN, GuestPost { reply_to: Some(early.id.clone()), text: "yes".into(), ..Default::default() });
    assert_eq!(back.recipients, vec!["s1".to_string()]);

    // Mark read up to the first one, then the rest.
    let first = early.id.trim_start_matches("M-").parse().unwrap();
    let marked = as_guest(&mut env, TOKEN, |tx, ctx| guest::mark_read(tx, ctx, Some(first))).unwrap();
    assert_eq!(marked, vec![early.id.clone()]);
    let marked = as_guest(&mut env, TOKEN, |tx, ctx| guest::mark_read(tx, ctx, None)).unwrap();
    assert_eq!(marked, vec![replied.id.clone()]);
    let left = read(&mut env, |r, ctx| msg::list_for(r, ctx.now, &Member::main("guest:desk"), false));
    assert!(left.is_empty());
}

#[test]
fn a_guest_never_carries_a_credential_or_reads_another_desk() {
    let mut env = with_session("guest-scrub");
    add(&mut env, "Desk", TOKEN);
    let secret = GuestPost { to: Some("Kaze".into()), text: format!("use {TOKEN}"), ..Default::default() };
    let refused = as_guest(&mut env, TOKEN, |tx, ctx| guest::post(tx, ctx, secret));
    assert!(refused.unwrap_err().message.contains("credential"));
    let ghp = GuestPost { to: Some("Kaze".into()), text: "ghp_abcdefghijklmnop1234".into(), ..Default::default() };
    assert!(as_guest(&mut env, TOKEN, |tx, ctx| guest::post(tx, ctx, ghp)).is_err());
    let nobody = GuestPost { text: "hi".into(), ..Default::default() };
    assert!(as_guest(&mut env, TOKEN, |tx, ctx| guest::post(tx, ctx, nobody)).is_err(), "to or reply_to");
    let handoff =
        GuestPost { to: Some("Kaze".into()), text: "x".into(), kind: Some("handoff".into()), ..Default::default() };
    assert!(as_guest(&mut env, TOKEN, |tx, ctx| guest::post(tx, ctx, handoff)).is_err(), "fyi or request only");

    // The owner's private desk talk with a session is not the guest's to read or answer.
    let owner = Post { to: Some("Kaze".into()), text: "private".into(), ..Default::default() };
    let private = env.as_(&human(), |tx, ctx| msg::post(tx, ctx, &owner));
    let reply = GuestPost { reply_to: Some(private.id), text: "peek".into(), ..Default::default() };
    assert!(as_guest(&mut env, TOKEN, |tx, ctx| guest::post(tx, ctx, reply)).is_err());
}

#[test]
fn an_expired_guest_leaves_the_room_on_the_sweep() {
    let mut env = with_session("guest-expiry");
    let until = env.now().plus(std::time::Duration::from_secs(60));
    env.as_(&human(), |tx, ctx| guest::add(tx, ctx, "Desk", Some(until), &guest::hash(TOKEN)));
    env.advance(2);
    assert!(read(&mut env, |r, ctx| guest::by_token(r, ctx.now, TOKEN)).is_none(), "expired before any sweep");
    env.as_(&Caller { actor_id: Some("service:loom".into()), ..Default::default() }, |tx, ctx| {
        ops::run::sweep(tx, ctx)
    });
    let s = env.db.read(|r| r.session("guest:desk")).unwrap().unwrap();
    assert!(s.ended_at.is_some());
    let ended = env.db.read(|r| r.events(&EventQuery { kinds: vec![ty::GUEST_REVOKED.into()], ..Default::default() }));
    assert_eq!(ended.unwrap()[0].data["reason"], "expired");
    assert_eq!(read(&mut env, |r, ctx| guest::list(r, ctx.now))[0].state, "expired");
}
