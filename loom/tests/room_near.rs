//! Nearness on the room map changes who hears whom first and where an open question goes (proof 3). Fixture
//! sessions: ann (A), ben (B) and cal (C), with dee where a fourth is needed.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::msg::{Kind, Member, Post};
use loom::domain::ops::near::place::PITCH;
use loom::domain::ops::near::{self, route};
use loom::domain::ops::{self, msg};
use loom::store::{Reader, Store};
use serde_json::json;

const NAMES: [(&str, &str); 4] = [("sa", "ann"), ("sb", "ben"), ("sc", "cal"), ("sd", "dee")];

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

/// `n` named sessions, oldest first.
fn room(name: &str, n: usize) -> Env {
    let mut env = Env::new(name);
    for (sid, handle) in &NAMES[..n] {
        env.start_session(sid);
        env.as_(&session(sid), |tx, ctx| ops::claim::name_session(tx, ctx, None, handle));
    }
    env
}

fn pin(env: &mut Env, handle: &str, x: f64, z: f64) {
    env.as_(&human(), |tx, ctx| near::pin(tx, ctx, handle, x, z));
}

/// ann beside ben, cal two lots away.
fn seated(name: &str) -> Env {
    let mut env = room(name, 3);
    pin(&mut env, "ann", 0.0, 0.0);
    pin(&mut env, "ben", PITCH, 0.0);
    pin(&mut env, "cal", 2.0 * PITCH, PITCH);
    env
}

fn post(env: &mut Env, from: &str, p: Post) -> String {
    env.as_(&session(from), |tx, ctx| msg::post(tx, ctx, &p)).id
}

fn broadcast(env: &mut Env, from: &str, text: &str) -> String {
    post(env, from, Post { to: Some("all".into()), text: text.into(), ..Default::default() })
}

/// A's unread batch in the order the hook puts it in its context.
fn batch(env: &mut Env, sid: &str) -> Vec<String> {
    let me = Member::main(sid);
    read(env, |r, ctx| route::ordered(r, ctx, &me, msg::list_for(r, ctx.now, &me, false)?))
        .into_iter()
        .map(|m| m.text)
        .collect()
}

fn desk(env: &mut Env, handle: &str) -> near::Seated {
    read(env, |r, ctx| near::layout(r, ctx)).seat(handle).cloned().unwrap()
}

/// Where `who`'s `ask --near` goes.
fn nearest(env: &mut Env, who: &Caller) -> near::Seated {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| route::nearest_for(r, &who.resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn presence(env: &mut Env, sid: &str, state: &str) {
    let now = env.now();
    env.as_(&session(sid), |tx, _| ops::room::set_presence(tx, sid, state, now));
}

#[test]
fn near_orders_delivery() {
    let mut env = seated("near-orders");
    broadcast(&mut env, "sc", "from cal");
    broadcast(&mut env, "sb", "from ben");
    assert_eq!(batch(&mut env, "sa"), ["from ben", "from cal"], "the nearer desk is heard first");

    // cal dropped beside ann takes that spot from ben, who moves to cal's old desk.
    pin(&mut env, "cal", PITCH, 0.0);
    assert_eq!(desk(&mut env, "ben").at.x, 2.0 * PITCH, "the desks swapped");
    assert_eq!(batch(&mut env, "sa"), ["from cal", "from ben"], "moving the desks flips the order");
}

#[test]
fn thread_order_kept() {
    let mut env = seated("near-thread");
    let w = env.work("release notes");
    let about =
        |text: &str| Post { to: Some("all".into()), text: text.into(), work: Some(w.clone()), ..Default::default() };
    post(&mut env, "sc", about("which notes go in?"));
    broadcast(&mut env, "sc", "lunch at one");
    post(&mut env, "sb", about("the ones with a merged PR"));
    let got = batch(&mut env, "sa");
    assert_eq!(got, ["which notes go in?", "the ones with a merged PR", "lunch at one"], "{got:?}");
}

#[test]
fn direct_request_first() {
    let mut env = seated("near-direct");
    broadcast(&mut env, "sb", "fyi from ben");
    post(
        &mut env,
        "sc",
        Post { kind: Kind::Request, to: Some("ann".into()), text: "can you review?".into(), ..Default::default() },
    );
    assert_eq!(batch(&mut env, "sa"), ["can you review?", "fyi from ben"]);
}

#[test]
fn ask_near_routes_to_nearest() {
    let mut env = seated("near-ask");
    assert_eq!(nearest(&mut env, &session("sa")).handle, "ben");
    pin(&mut env, "cal", 0.0, 3.0);
    assert_eq!(nearest(&mut env, &session("sa")).handle, "cal", "the owner seated cal nearer");

    // Equal distances: the idle one is asked, whichever it is.
    pin(&mut env, "cal", 0.0, PITCH);
    presence(&mut env, "sb", "busy");
    presence(&mut env, "sc", "idle");
    assert_eq!(nearest(&mut env, &session("sa")).handle, "cal");
    presence(&mut env, "sb", "idle");
    presence(&mut env, "sc", "busy");
    assert_eq!(nearest(&mut env, &session("sa")).handle, "ben");

    // The question the CLI posts is marked `--near`, so its timeout moves it on.
    let to = Some(nearest(&mut env, &session("sa")).session_id);
    let id = post(
        &mut env,
        "sa",
        Post {
            kind: Kind::Request,
            to,
            text: "who knows CI?".into(),
            detail: Some(json!({"near": true})),
            ..Default::default()
        },
    );
    let sent = env.db.read(|r| msg::original(r, &id)).unwrap();
    assert!(route::near_ask(&sent));
    assert_eq!(sent.data["recipients"], json!(["sb"]));
}

#[test]
fn unanswered_ask_moves_outward() {
    let mut env = Env::new("near-outward");
    env.start_session("sd");
    env.as_(&session("sd"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "dee"));
    env.advance(20);
    for (sid, handle) in &NAMES[..3] {
        env.start_session(sid);
        env.as_(&session(sid), |tx, ctx| ops::claim::name_session(tx, ctx, None, handle));
    }
    pin(&mut env, "ann", 0.0, 0.0);
    pin(&mut env, "ben", PITCH, 0.0);
    pin(&mut env, "dee", 0.0, PITCH);
    pin(&mut env, "cal", 2.0 * PITCH, PITCH);
    assert_eq!(desk(&mut env, "dee").status, "quiet", "dee has been silent past runs.lost_after");

    let near = json!({"near": true});
    let id = post(
        &mut env,
        "sa",
        Post {
            kind: Kind::Request,
            to: Some("sb".into()),
            text: "who owns the sync?".into(),
            detail: Some(near),
            ..Default::default()
        },
    );
    let next = env.as_(&session("sa"), |tx, ctx| route::outward(tx, ctx, &id)).expect("cal is next");
    assert_eq!(next.asked.recipients, vec!["sc".to_string()], "quiet dee is skipped though nearer");
    let again = env.as_(&session("sa"), |tx, ctx| route::outward(tx, ctx, &next.asked.id));
    assert!(again.is_none(), "nobody is left: never back to ann, nor to ben who had it");

    // A plain question doesn't move on by itself.
    let plain = post(
        &mut env,
        "sa",
        Post { kind: Kind::Request, to: Some("sb".into()), text: "and you?".into(), ..Default::default() },
    );
    assert!(env.as_(&session("sa"), |tx, ctx| route::outward(tx, ctx, &plain)).is_none());
}

#[test]
fn subagent_ask_goes_to_parent() {
    let mut env = seated("near-subagent");
    let w = env.work("sync");
    env.subagent("sa", "ag-aa11bb22", &w);
    pin(&mut env, "cal", 0.0, 2.0);
    let ask = Post { kind: Kind::Request, text: "tests pass; push?".into(), ..Default::default() };
    let sent = env.as_(&agent("sa", "ag-aa11bb22"), |tx, ctx| msg::post(tx, ctx, &ask));
    assert_eq!(sent.recipients, vec!["sa".to_string()], "an unaddressed ask still reaches the parent");
    let from_sub = nearest(&mut env, &agent("sa", "ag-aa11bb22"));
    assert_eq!(from_sub.handle, "cal", "`--near` from a subagent reads its session's desk");
}

#[test]
fn pin_survives_resume() {
    let mut env = seated("near-resume");
    env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, "sa", "exit", None));
    env.start_session("sa2");
    env.as_(&session("sa2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "ann"));
    env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    let ann = desk(&mut env, "ann");
    assert_eq!((ann.session_id.as_str(), ann.at.x, ann.at.z, ann.pinned), ("sa2", 0.0, 0.0, true));
}

#[test]
fn affinity_from_data() {
    let mut env = room("near-affinity", 3);
    for n in 0..3 {
        post(
            &mut env,
            "sa",
            Post { kind: Kind::Request, to: Some("ben".into()), text: format!("review {n}?"), ..Default::default() },
        );
    }
    post(&mut env, "sa", Post { to: Some("cal".into()), text: "fyi: CI is green".into(), ..Default::default() });
    let w = env.work("shared item");
    env.subagent("sb", "ag-bb000001", &w);
    env.subagent("sc", "ag-cc000001", &w);
    for sid in ["sb", "sc"] {
        env.emit(&session(sid), Source::Hook, |ctx| {
            ctx.event(ty::CLAIM_TAKE)
                .subject("file:acme-app:src/sync.rs".to_string())
                .data(json!({"repo": "acme-app", "path": "src/sync.rs"}))
        });
    }
    // loom's own notices tie nobody, however many, even one recorded in ann's session.
    let loom = Caller { actor_id: Some("service:loom".into()), ..Default::default() };
    for n in 0..6 {
        let data = json!({"to": "cal", "text": format!("overlap notice {n}"), "recipients": ["sc"], "kind": "fyi"});
        env.emit(&loom, Source::Cli, |ctx| {
            ctx.event(ty::MSG_SENT).session(Some("sa")).subject("cal".to_string()).data(data)
        });
    }
    let lay = read(&mut env, |r, ctx| near::layout(r, ctx));
    let (ab, bc, ac) =
        (lay.sources("ann", "ben").unwrap(), lay.sources("ben", "cal").unwrap(), lay.sources("ann", "cal").unwrap());
    assert!((ab.requests - 4.5).abs() < 1e-6 && ab.messages == 0.0, "{ab:?}");
    assert!((bc.items - 2.0).abs() < 1e-6 && (bc.files - 1.0).abs() < 1e-6, "{bc:?}");
    assert!((ac.messages - 1.0).abs() < 1e-6 && ac.requests == 0.0, "only ann's fyi: {ac:?}");
    assert!(ab.w() > bc.w() && bc.w() > ac.w(), "ranking ann–ben, ben–cal, ann–cal");
    assert_eq!(lay.hearing_order("ann").len(), 2);
}

#[test]
fn placement_is_stable() {
    let mut env = room("near-stable", 4);
    let settled = env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    assert_eq!(settled.placed.len(), 4);
    let gap = |env: &mut Env| desk(env, "cal").at.distance(desk(env, "dee").at) / PITCH;
    assert!(gap(&mut env) > 1.5, "cal and dee start apart");
    let before: Vec<_> = ["ann", "ben", "cal", "dee"].iter().map(|h| desk(&mut env, h).at).collect();

    post(&mut env, "sc", Post { to: Some("dee".into()), text: "hello".into(), ..Default::default() });
    env.advance(11);
    let small = env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    assert!(small.moved.is_empty(), "one message moves nobody: {small:?}");
    let after: Vec<_> = ["ann", "ben", "cal", "dee"].iter().map(|h| desk(&mut env, h).at).collect();
    assert_eq!(before, after);

    for n in 0..6 {
        post(
            &mut env,
            "sc",
            Post { kind: Kind::Request, to: Some("dee".into()), text: format!("pair on {n}?"), ..Default::default() },
        );
    }
    let large = env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    assert!(!large.moved.is_empty() && large.moved.len() <= 2, "{large:?}");
    assert!(gap(&mut env) <= 1.0 + 1e-9, "cal and dee now sit side by side");
    let hold = env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    assert!(hold.moved.is_empty(), "at most one move per 10 minutes");

    // A pinned desk never moves: the other one comes to it.
    let mut env = room("near-stable-pin", 4);
    env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    let dee = desk(&mut env, "dee").at;
    pin(&mut env, "dee", dee.x, dee.z);
    for n in 0..6 {
        post(
            &mut env,
            "sc",
            Post { kind: Kind::Request, to: Some("dee".into()), text: format!("pair on {n}?"), ..Default::default() },
        );
    }
    let moved = env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    assert!(!moved.moved.contains(&"dee".to_string()) && !moved.moved.is_empty(), "{moved:?}");
    assert_eq!(desk(&mut env, "dee").at, dee);
    assert!(gap(&mut env) <= 1.0 + 1e-9);
}

/// The map's raised hand counts a session's open questions for the owner, and no one else's.
#[test]
fn needs_you_counts_open_questions_for_the_owner() {
    let mut env = room("near-needs-you", 2);
    let ask = |to: &str| Post { kind: Kind::Request, to: Some(to.into()), text: "may I?".into(), ..Default::default() };
    post(&mut env, "sa", ask("owner"));
    post(&mut env, "sa", ask("ben"));
    let snap = read(&mut env, near::view::snapshot);
    let of = |h: &str| snap.room.members.iter().find(|m| m.handle == h).unwrap().needs_you;
    assert_eq!(of("ann"), Some(1), "the request to ben is not the owner's");
    assert_eq!(of("ben"), None);
    assert_eq!(snap.owner, env.cfg.me.id);
}

/// A subagent's question for the owner raises its session's hand: the lead carries the count, the subagent none.
#[test]
fn needs_you_adds_subagents_questions_to_the_lead() {
    let mut env = room("near-needs-you-sub", 2);
    let w = env.work("sync");
    env.subagent("sa", "ag-aa11bb22", &w);
    let ask = || Post { kind: Kind::Request, to: Some("owner".into()), text: "may I?".into(), ..Default::default() };
    post(&mut env, "sa", ask());
    env.as_(&agent("sa", "ag-aa11bb22"), |tx, ctx| msg::post(tx, ctx, &ask()));
    let snap = read(&mut env, near::view::snapshot);
    let ann = snap.room.members.iter().find(|m| m.handle == "ann").unwrap();
    assert_eq!(ann.needs_you, Some(2), "the session's own question and its subagent's");
    let subs: Vec<_> = snap.room.members.iter().filter(|m| m.parent.is_some()).collect();
    assert!(!subs.is_empty(), "the subagent is on the map");
    assert!(subs.iter().all(|m| m.needs_you.is_none()), "only the lead walks to the owner's door");
}
