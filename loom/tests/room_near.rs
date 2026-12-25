//! Nearness on the room map: who hears whom first, where an open question goes, and that the map never costs the
//! room its mail. Fixture sessions: ann (A), ben (B) and cal (C), with dee where a fourth is needed.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::event::ty;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::msg::{Kind, Member, Post};
use loom::domain::ops::near::place::PITCH;
use loom::domain::ops::near::{self, route};
use loom::domain::ops::{self, msg};
use loom::store::{Reader, Store, fault};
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
    pin(&mut env, "ben", 2.0 * PITCH, 0.0);
    pin(&mut env, "cal", 0.0, PITCH);
    assert_eq!(nearest(&mut env, &session("sa")).handle, "cal", "the owner seated cal nearer");

    // Equal distances: the idle one is asked, whichever it is.
    pin(&mut env, "ben", PITCH, 0.0);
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
    pin(&mut env, "ben", 2.0 * PITCH, 0.0);
    pin(&mut env, "cal", 0.0, PITCH);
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
    env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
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

/// ann's inbox as the mid-turn hook takes it: the oldest `max`, in hearing order.
fn window(env: &mut Env, sid: &str, max: usize) -> (Vec<String>, usize) {
    let me = Member::main(sid);
    let (shown, more) = read(env, |r, ctx| Ok(route::window(r, ctx, &me, msg::list_for(r, ctx.now, &me, false)?, max)));
    (shown.into_iter().map(|m| m.text).collect(), more)
}

fn to(whom: &str, text: &str) -> Post {
    Post { to: Some(whom.into()), text: text.into(), ..Default::default() }
}

#[test]
fn nearness_never_starves_a_message() {
    let mut env = seated("near-starve");
    post(&mut env, "sc", to("ann", "far fyi from cal"));
    for n in 0..6 {
        post(&mut env, "sb", to("ann", &format!("near {n}")));
    }
    let (shown, more) = window(&mut env, "sa", 5);
    assert!(shown.contains(&"far fyi from cal".to_string()), "the oldest is in the first five: {shown:?}");
    assert_eq!(more, 2);
    assert_eq!(shown[0], "near 0", "inside the window the nearer desk is heard first: {shown:?}");
}

#[test]
fn a_reply_never_comes_before_its_question() {
    // A reply filed under another item stays in its question's thread, though a nearer desk wrote on that item.
    let mut env = seated("near-reply");
    let other = env.work("other item");
    let q = post(&mut env, "sc", to("ann", "which branch?"));
    post(&mut env, "sb", Post { work: Some(other.clone()), ..to("ann", "notes on the other item") });
    post(&mut env, "sc", Post { reply_to: Some(q), work: Some(other), ..to("ann", "main, see the other item") });
    let got = batch(&mut env, "sa");
    let at = |t: &str| got.iter().position(|g| g == t).unwrap_or_else(|| panic!("{t} missing: {got:?}"));
    assert!(at("which branch?") < at("main, see the other item"), "{got:?}");

    // A request sent in reply still waits for its question.
    let mut env = seated("near-reply-ask");
    let q = post(&mut env, "sc", to("ann", "which branch?"));
    post(&mut env, "sc", Post { kind: Kind::Request, reply_to: Some(q), ..to("ann", "and can you check CI?") });
    assert_eq!(batch(&mut env, "sa"), ["which branch?", "and can you check CI?"]);
}

#[test]
fn the_map_never_stops_the_mail() {
    let mut env = seated("near-fault");
    post(&mut env, "sc", to("ann", "first note"));
    post(&mut env, "sb", to("ann", "second note"));
    fault::drop_table(&env.dir.join("loom.db"), "room_desks").unwrap();
    let me = Member::main("sa");
    let err = read(&mut env, |r, ctx| Ok(route::ordered(r, ctx, &me, msg::list_for(r, ctx.now, &me, false)?).is_err()));
    assert!(err, "the map can't be read");
    assert_eq!(window(&mut env, "sa", 5).0, ["first note", "second note"], "the mail goes on, in the order sent");

    // The hook itself: its look at the map fails on its own, and the messages still reach ann mid-turn.
    let (said, errs) = post_tool(&env, "sa", "toolu_near_1");
    assert!(said.contains("first note") && said.contains("second note"), "delivered mid-turn: {said} / {errs}");
    assert!(errs.contains("loom hook: room map"), "the failure is printed: {errs}");
}

/// The PostToolUse hook for `sid`, run by the loom binary on this env's database: its context and its stderr.
fn post_tool(env: &Env, sid: &str, call: &str) -> (String, String) {
    let config = env.dir.join("loom.toml");
    let clones = format!("clones = \"{}\"", toml_path(&env.dir.join("clones")));
    let cfg = include_str!("../fixtures/test-loom.toml")
        .replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]")
        .replace("clones = \"~/Work/acme\"", &clones);
    std::fs::write(&config, cfg).unwrap();
    let input = json!({"session_id": sid, "cwd": "/tmp", "hook_event_name": "PostToolUse", "tool_name": "Bash",
        "tool_use_id": call, "tool_input": {"command": "ls"}, "tool_response": {"stdout": ""}});
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_loom"));
    cmd.args(["hook", "post-tool"])
        .env("LOOM_DB", env.dir.join("loom.db"))
        .env("LOOM_CONFIG", &config)
        .env("LOOM_NOW", env.now().to_string())
        .env_remove("LOOM_SESSION")
        .env_remove("LOOM_AGENT")
        .env_remove("LOOM_RUN")
        .env_remove("LOOM_ACTOR")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDECODE")
        .env_remove("CODEX_THREAD_ID");
    stand_in::apply(&mut cmd, &env.dir);
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.to_string().as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    (String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_failed_settle_waits_a_minute() {
    let env = seated("near-attempt");
    fault::drop_table(&env.dir.join("loom.db"), "room_desks").unwrap();
    let (_, errs) = post_tool(&env, "sa", "toolu_attempt_1");
    assert!(errs.contains("loom hook: room map"), "the first look fails: {errs}");
    let (_, errs) = post_tool(&env, "sa", "toolu_attempt_2");
    assert!(!errs.contains("loom hook: room map"), "a failed look counts as the minute's: {errs}");
    env.advance(1);
    let (_, errs) = post_tool(&env, "sa", "toolu_attempt_3");
    assert!(errs.contains("loom hook: room map"), "a minute on, it tries again: {errs}");
}

#[test]
fn the_room_shows_without_its_map() {
    let mut env = seated("near-no-map");
    fault::drop_column(&env.dir.join("loom.db"), "room_desks", "seen_at").unwrap();
    assert!(read(&mut env, |r, ctx| Ok(near::layout(r, ctx).is_err())), "the desks can't be read");
    let room = read(&mut env, |r, ctx| near::view::map(r, ctx));
    assert_eq!(room.members.len(), 3, "everyone is still listed");
    assert!(room.members.iter().all(|m| m.desk.is_none() && m.near.is_empty()));
    let snap = read(&mut env, |r, ctx| near::view::snapshot(r, ctx));
    assert!(snap.away.is_empty() && snap.room.members.len() == 3);
}

#[test]
fn a_settle_is_due_once_a_minute() {
    let mut env = room("near-due", 2);
    let look = |env: &mut Env| {
        env.as_(&human(), |tx, ctx| {
            let worked = near::work_out(&*tx, ctx)?;
            near::settle_if_due(tx, ctx, worked)
        })
    };
    assert_eq!(look(&mut env).placed.len(), 2);
    env.start_session("sc");
    env.as_(&session("sc"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "cal"));
    assert!(look(&mut env).placed.is_empty(), "two hooks in one minute settle once");
    env.advance(1);
    assert_eq!(look(&mut env).placed, ["cal"]);
}

#[test]
fn away_pins_keep_their_lot_and_lapse() {
    let mut env = room("near-away", 4);
    for (h, x, z) in [("ann", 0.0, 0.0), ("ben", PITCH, 0.0), ("cal", 2.0 * PITCH, 0.0), ("dee", 0.0, PITCH)] {
        pin(&mut env, h, x, z);
    }
    for sid in ["sc", "sd"] {
        env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, sid, "exit", None));
    }
    let spots = read(&mut env, |r, ctx| near::view::spots(r, ctx));
    let on = |x: f64, z: f64| spots.iter().find(|s| s.x == x && s.z == z).and_then(|s| s.taken_by.clone());
    assert_eq!(on(2.0 * PITCH, 0.0).as_deref(), Some("cal"), "an away pin keeps its lot: {spots:?}");
    let snap = read(&mut env, |r, ctx| near::view::snapshot(r, ctx));
    assert_eq!(snap.away.iter().map(|a| a.handle.as_str()).collect::<Vec<_>>(), ["cal", "dee"]);

    // Dropping ben on cal's lot swaps them: never two desks on one lot.
    let p = env.as_(&human(), |tx, ctx| near::pin(tx, ctx, "ben", 2.0 * PITCH + 1.0, 0.5));
    assert_eq!(p.desk, near::Desk { x: 2.0 * PITCH, z: 0.0, pinned: true }, "an off-lot drop snaps to the lot");
    assert_eq!(p.swapped.map(|s| (s.handle, s.desk.x)), Some(("cal".to_string(), PITCH)));

    // The owner frees an away desk by its handle.
    env.as_(&human(), |tx, ctx| near::unpin(tx, ctx, "dee"));
    let away = read(&mut env, |r, ctx| near::layout(r, ctx)).away;
    assert_eq!(away.iter().map(|a| a.handle.as_str()).collect::<Vec<_>>(), ["cal"]);

    // A pin starts the away desk's week again; a week after the last one, it lapses and its lot is free again.
    env.advance(4 * 24 * 60);
    pin(&mut env, "cal", PITCH, 0.0);
    env.advance(3 * 24 * 60 + 1);
    let settled = env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    assert!(!settled.lapsed.contains(&"cal".to_string()), "re-pinned four days in: {settled:?}");
    env.advance(4 * 24 * 60);
    let settled = env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    assert!(settled.lapsed.contains(&"cal".to_string()), "{settled:?}");
    assert!(read(&mut env, |r, ctx| near::layout(r, ctx)).away.iter().all(|a| a.handle != "cal"));
    let feed = read(&mut env, |r, ctx| near::view::events(r, ctx, 0, 500));
    let lapse = feed.events.iter().find(|e| e.kind == ty::ROOM_DESK_UNPINNED && e.who.as_deref() == Some("cal"));
    assert_eq!(lapse.and_then(|e| e.why.as_deref()), Some("lapsed"));
}

#[test]
fn the_feed_shows_first_desks_and_swaps() {
    let mut env = room("near-feed", 2);
    let seq = read(&mut env, |r, _| r.last_seq());
    env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    let feed = read(&mut env, |r, ctx| near::view::events(r, ctx, seq, 500));
    let first: Vec<_> = feed.events.iter().filter(|e| e.kind == ty::ROOM_DESK_PLACED).collect();
    assert_eq!(first.len(), 2, "each first desk is news: {feed:?}");
    assert!(first.iter().all(|e| e.why.as_deref() == Some("new") && e.desk.is_some()));

    let ben = desk(&mut env, "ben").at;
    let seq = feed.next_seq;
    pin(&mut env, "ann", ben.x, ben.z);
    let feed = read(&mut env, |r, ctx| near::view::events(r, ctx, seq, 500));
    let swap = feed.events.iter().find(|e| e.kind == ty::ROOM_DESK_PINNED).and_then(|e| e.swapped.clone());
    assert_eq!(swap.map(|s| s.handle), Some("ben".to_string()), "the desk that made way moves in the feed too");

    // A cursor past the log (another database) says so.
    let past = read(&mut env, |r, ctx| near::view::events(r, ctx, feed.next_seq + 100, 500));
    assert!(past.reset && past.next_seq == feed.next_seq && past.events.is_empty());

    // Desks are the owner's.
    let refused = env.try_as(&session("sb"), Source::Cli, |tx, ctx| near::pin(tx, ctx, "ben", 0.0, 0.0));
    assert_eq!(refused.unwrap_err().code, loom::error::ErrorCode::Refused);
}

#[test]
fn bubbles_withhold_secrets() {
    let mut env = seated("near-mask");
    let seq = read(&mut env, |r, _| r.last_seq());
    let data =
        json!({"to": "ann", "text": "password: Hunter22 is the staging login", "recipients": ["sa"], "kind": "fyi"});
    env.emit(&session("sb"), Source::Cli, |ctx| ctx.event(ty::MSG_SENT).subject("ann".to_string()).data(data));
    let feed = read(&mut env, |r, ctx| near::view::events(r, ctx, seq, 500));
    let text = feed.events.iter().find_map(|e| e.text.clone()).unwrap();
    assert!(!text.contains("Hunter22") && text.contains("withheld"), "{text}");
}

/// What the room map costs: one `settle` (once a minute) and one hook's read of the stored map, on a room of
/// `NEAR_COST` sessions × runs (default `5x100`). Run with `--ignored --nocapture`.
#[test]
#[ignore]
fn hook_cost_on_a_busy_room() {
    let size = std::env::var("NEAR_COST").unwrap_or_else(|_| "5x100".into());
    let (n, runs) = size.split_once('x').map(|(a, b)| (a.parse().unwrap(), b.parse().unwrap())).unwrap();
    let mut env = Env::new(&format!("near-cost-{size}"));
    let w = env.work("busy");
    let sids: Vec<String> = (0..n).map(|k| format!("s{k:02}")).collect();
    let t = std::time::Instant::now();
    for sid in &sids {
        env.start_session(sid);
        let who = Caller { actor_id: Some("agent:builder".into()), ..session(sid) };
        env.as_(&who, |tx, ctx| {
            // One live run and one ended one through loom; the rest of its history as copies of the ended one.
            let input = |k: usize| loom::domain::input::RunStart {
                agent_id: Some(format!("ag-{sid}-{k:04}")),
                enforce: false,
                ..start(&w)
            };
            ops::run::start(tx, ctx, &input(0))?.unwrap();
            let done = ops::run::start(tx, ctx, &input(1))?.unwrap();
            let done = ops::run::stop(tx, ctx, &done.id, RunOutcome::Completed, None)?;
            for k in 2..runs {
                tx.insert_run(&Run {
                    id: format!("{}-{k}", done.id),
                    agent_id: Some(format!("ag-{sid}-{k:04}")),
                    ..done.clone()
                })?;
            }
            Ok(())
        });
    }
    for (k, sid) in sids.iter().enumerate() {
        for m in 0..25 {
            let peer = sids[(k + m % 5 + 1) % sids.len()].clone();
            post(
                &mut env,
                sid,
                Post { kind: Kind::Request, to: Some(peer), text: format!("q {k}-{m}"), ..Default::default() },
            );
        }
    }
    let setup = t.elapsed();
    let t = std::time::Instant::now();
    let worked = read(&mut env, |r, ctx| near::work_out(r, ctx));
    let reads = t.elapsed();
    let t = std::time::Instant::now();
    env.as_(&human(), |tx, ctx| near::settle_with(tx, ctx, worked));
    let write = t.elapsed();
    let t = std::time::Instant::now();
    read(&mut env, |r, ctx| near::layout(r, ctx));
    let layout = t.elapsed();
    let t = std::time::Instant::now();
    window(&mut env, "s00", 5);
    let hook = t.elapsed();
    env.advance(1);
    let t = std::time::Instant::now();
    env.as_(&human(), |tx, ctx| near::settle(tx, ctx));
    let whole = t.elapsed();
    println!(
        "room map at {size}: setup {setup:?}, settle reads {reads:?} (no lock), settle write {write:?} (the lock held), \
         the whole settle in one write {whole:?}, one layout read {layout:?}, one hook read {hook:?}"
    );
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

fn decision(env: &mut Env, who: &Caller, what: &str) -> Decision {
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: "yes or no".into(),
        unblocks: "the merge".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    env.as_(who, |tx, ctx| ops::decide::ask(tx, ctx, &ask))
}

fn needs_you(env: &mut Env, handle: &str) -> Option<usize> {
    let snap = read(env, near::view::snapshot);
    snap.room.members.iter().find(|m| m.handle == handle).unwrap().needs_you
}

/// One question counts once across a session and its subagents: a subagent asks D-1, the lead joins it and asks
/// D-2 of its own.
#[test]
fn needs_you_counts_a_joined_decision_once() {
    let mut env = room("near-needs-you-joined", 1);
    let w = env.work("sync");
    env.subagent("sa", "ag-aa11bb22", &w);
    let d1 = decision(&mut env, &agent("sa", "ag-aa11bb22"), "Ship the sync change?");
    env.emit(&session("sa"), Source::Cli, |ctx| ctx.event(ty::DECISION_JOINED).decision(&d1.id));
    decision(&mut env, &session("sa"), "Move the cache to disk?");
    assert_eq!(needs_you(&mut env, "ann"), Some(2));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d1.id, "yes"));
    assert_eq!(needs_you(&mut env, "ann"), Some(1), "an answered decision lowers the hand");
}

/// A request that says it is the same question as a decision (`--covered-by`) is that question.
#[test]
fn needs_you_counts_a_covered_request_with_its_decision() {
    let mut env = room("near-needs-you-covered", 1);
    let d = decision(&mut env, &session("sa"), "Ship the sync change?");
    let ask = Post {
        kind: Kind::Request,
        to: Some("owner".into()),
        text: "need the answer to go on".into(),
        covered_by: Some(d.id.clone()),
        ..Default::default()
    };
    post(&mut env, "sa", ask);
    assert_eq!(needs_you(&mut env, "ann"), Some(1));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "yes"));
    assert_eq!(needs_you(&mut env, "ann"), None, "the covered request is settled with its decision");
}

/// Unanswered stays unanswered: an old request to the owner and a decision from a subagent that has ended still
/// raise the lead's hand.
#[test]
fn needs_you_keeps_old_and_orphaned_questions() {
    let mut env = room("near-needs-you-old", 1);
    let w = env.work("sync");
    let run = env.subagent("sa", "ag-aa11bb22", &w);
    decision(&mut env, &agent("sa", "ag-aa11bb22"), "Ship the sync change?");
    env.as_(&session("sa"), |tx, ctx| ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None));
    let ask = Post { kind: Kind::Request, to: Some("owner".into()), text: "may I merge?".into(), ..Default::default() };
    post(&mut env, "sa", ask);
    env.advance(45);
    assert_eq!(needs_you(&mut env, "ann"), Some(2), "past the 30-minute window, and asked by an ended subagent");
}

/// A decision asked, joined or answered reaches the feed as a `needs_you` cue naming the session, never a count.
#[test]
fn feed_cues_a_needs_you_change() {
    let mut env = room("near-needs-you-feed", 1);
    let since = read(&mut env, |r, _| r.last_seq());
    let d = decision(&mut env, &session("sa"), "Ship the sync change?");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "yes"));
    let feed = read(&mut env, |r, ctx| near::view::events(r, ctx, since, 50));
    let cues: Vec<_> = feed.events.iter().filter(|e| e.kind == near::view::NEEDS_YOU).collect();
    assert_eq!(cues.len(), 2, "asked and answered: {:?}", feed.events);
    assert!(cues.iter().all(|e| e.who.as_deref() == Some("ann") && e.id.as_deref() == Some(d.id.as_str())));
    assert!(feed.events.iter().all(|e| !e.kind.starts_with("decision.")), "the raw decision events stay inside loom");
}
