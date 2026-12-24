//! The town feed: a page that applies every delta holds exactly the core's town, a stale cursor resyncs, the
//! owner's count is loom's on every read, letters reach each kind of recipient once, laws refuse what may never
//! be one, and the yard keeps to its caps.

mod common;

use std::time::Instant;

use common::*;
use loom::cli::app::Caller;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::msg::{Kind, Member, Post};
use loom::domain::ops::{self, law, msg, resident, yard};
use loom::domain::town::view::{Cursor, LetterState, Op, Snapshot, State};
use loom::domain::town::{self, Town, diff};
use loom::store::{Reader, Store};

const NAMES: [(&str, &str); 4] = [("sa", "ann"), ("sb", "ben"), ("sc", "cal"), ("sd", "dee")];

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn town(name: &str, n: usize) -> (Env, Town) {
    let mut env = Env::new(name);
    for (sid, handle) in &NAMES[..n] {
        env.start_session(sid);
        env.as_(&session(sid), |tx, ctx| ops::claim::name_session(tx, ctx, None, handle));
    }
    let now = env.now();
    let t = env.db.read(|r| Town::new(r, now)).unwrap();
    (env, t)
}

fn snapshot(env: &mut Env, t: &mut Town) -> Snapshot {
    read(env, |r, ctx| t.snapshot(r, ctx, None))
}

/// A named helper of session `sid`, as SubagentStart makes it.
fn helper(env: &mut Env, sid: &str, agent: &str) -> Resident {
    let w = env.work(&format!("work of {agent}"));
    let run = env.subagent(sid, agent, &w);
    env.as_(&session(sid), |tx, ctx| resident::mint(tx, ctx, &run))
}

fn end(env: &mut Env, sid: &str, agent: &str) {
    env.as_(&session(sid), |tx, ctx| {
        let run = tx.run_by_agent(agent)?.unwrap();
        ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None)
    });
}

/// The page's town after it applies the next delta, checked against the core's.
fn follow(env: &mut Env, t: &mut Town, page: &mut State, cursor: &mut Cursor) -> Vec<Op> {
    let delta = read(env, |r, ctx| t.next(r, ctx, cursor, None));
    match delta.resync {
        Some(snap) => *page = snap.state(),
        None => diff::apply(page, &delta.ops),
    }
    *cursor = delta.cursor;
    assert_eq!(diff::comparable(page, t.state()), *t.state(), "the page holds the core's town");
    delta.ops
}

fn ask_owner(env: &mut Env, who: &Caller, what: &str) -> Decision {
    let ask = DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: "yes or no".into(),
        unblocks: "the change".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    env.as_(who, |tx, ctx| ops::decide::ask(tx, ctx, &ask))
}

#[test]
fn a_page_that_applies_every_delta_holds_the_cores_town() {
    let (mut env, mut t) = town("town-feed-follow", 2);
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(snap.summary.homes, 2);
    let (mut page, mut cursor) = (snap.state(), snap.cursor.clone());

    let mika = helper(&mut env, "sa", "ag-feed-1");
    let ops = follow(&mut env, &mut t, &mut page, &mut cursor);
    assert!(ops.iter().any(|o| matches!(o, Op::ResAdd { r } if r.id == mika.id && r.name == mika.name)));

    env.as_(&session("sb"), |tx, ctx| {
        msg::post(
            tx,
            ctx,
            &Post { kind: Kind::Fyi, to: Some("ann".into()), text: "hello".into(), ..Default::default() },
        )
    });
    let ops = follow(&mut env, &mut t, &mut page, &mut cursor);
    assert!(ops.iter().any(|o| matches!(o, Op::Cue { .. })), "a fresh letter is a talk cue: {ops:?}");

    end(&mut env, "sa", "ag-feed-1");
    follow(&mut env, &mut t, &mut page, &mut cursor);
    assert_eq!(page.residents[&mika.id].status, loom::domain::town::view::Status::Parked, "an ended helper parks");

    let none = follow(&mut env, &mut t, &mut page, &mut cursor);
    assert!(none.is_empty(), "nothing changed, nothing sent: {none:?}");
}

#[test]
fn missed_ticks_come_merged_in_one_answer() {
    let (mut env, mut t) = town("town-feed-merged", 2);
    let snap = snapshot(&mut env, &mut t);
    let (mut page, cursor) = (snap.state(), snap.cursor.clone());
    helper(&mut env, "sa", "ag-merged-1");
    snapshot(&mut env, &mut t);
    helper(&mut env, "sb", "ag-merged-2");
    snapshot(&mut env, &mut t);
    let delta = read(&mut env, |r, ctx| t.next(r, ctx, &cursor, None));
    assert!(delta.resync.is_none());
    diff::apply(&mut page, &delta.ops);
    assert_eq!(diff::comparable(&page, t.state()), *t.state(), "two ticks' ops, applied in one go");
}

#[test]
fn a_stale_cursor_gets_the_whole_town() {
    let (mut env, mut t) = town("town-feed-stale", 1);
    let snap = snapshot(&mut env, &mut t);
    let other = Cursor { epoch: "another core".into(), ..snap.cursor.clone() };
    assert!(read(&mut env, |r, ctx| t.next(r, ctx, &other, None)).resync.is_some(), "another core's cursor");
    let old = Cursor { v: 0, ..snap.cursor.clone() };
    assert!(read(&mut env, |r, ctx| t.next(r, ctx, &old, None)).resync.is_some(), "another wire version");
    let ahead = Cursor { tick: snap.cursor.tick + 10, ..snap.cursor.clone() };
    assert!(read(&mut env, |r, ctx| t.next(r, ctx, &ahead, None)).resync.is_some(), "a tick the core never had");
    let fine = read(&mut env, |r, ctx| t.next(r, ctx, &snap.cursor, None));
    assert!(fine.resync.is_none() && fine.ops.is_empty());
}

/// The owner's count is loom's own, read again on every pull: a question raises it, its answer lowers it.
#[test]
fn needs_you_is_loom_count_on_every_read() {
    let (mut env, mut t) = town("town-feed-needs-you", 2);
    helper(&mut env, "sa", "ag-ask-1");
    let d1 = ask_owner(&mut env, &agent("sa", "ag-ask-1"), "Ship the sync change?");
    let d2 = ask_owner(&mut env, &session("sb"), "Move the cache?");
    let snap = snapshot(&mut env, &mut t);
    let of = |s: &Snapshot, sid: &str| s.residents.iter().find(|r| r.id == format!("s_{sid}")).unwrap().needs_you;
    assert_eq!(of(&snap, "sa"), Some(1), "a helper's question raises its lead's hand");
    assert_eq!(of(&snap, "sb"), Some(1));
    assert_eq!(snap.summary.need_you, 2);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d1.id, "yes"));
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(of(&snap, "sa"), None, "an answer lowers the hand at once");
    assert_eq!(snap.summary.need_you, 1);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d2.id, "no"));
    assert_eq!(snapshot(&mut env, &mut t).summary.need_you, 0, "the count goes down to nothing");
}

/// Each kind of recipient: a live helper is offered its letter once, an ended helper's goes through its parent, and
/// the letter of a session that ended before reading it comes back.
#[test]
fn a_letter_reaches_each_kind_of_recipient_once() {
    let (mut env, mut t) = town("town-feed-letters", 3);
    let live = helper(&mut env, "sa", "ag-letter-live");
    let gone = helper(&mut env, "sa", "ag-letter-gone");
    end(&mut env, "sa", "ag-letter-gone");
    let say = |env: &mut Env, to: &str| {
        let to = to.to_string();
        env.as_(&human(), |tx, ctx| {
            msg::post(tx, ctx, &Post { kind: Kind::Fyi, to: Some(to), text: "a letter".into(), ..Default::default() })
        })
        .id
    };
    let to_live = say(&mut env, &live.full_name);
    let to_gone = say(&mut env, &gone.full_name);
    // cal ends before it reads its letter.
    let to_ended = say(&mut env, "cal");
    env.as_(&session("sc"), |tx, ctx| ops::session::end(tx, ctx, "sc", "exit", None));
    let state_of =
        |s: &Snapshot, id: &str| s.letters.iter().filter(|l| l.id == id).map(|l| l.state).collect::<Vec<_>>();

    let snap = snapshot(&mut env, &mut t);
    assert_eq!(state_of(&snap, &to_live), vec![LetterState::Queued]);
    assert_eq!(state_of(&snap, &to_gone), vec![LetterState::Parked], "an ended helper's letter waits for its session");
    assert!(snap.letters.iter().any(|l| l.id == to_gone && l.to == gone.id), "still the helper's letter");
    assert_eq!(state_of(&snap, &to_ended), vec![LetterState::Returned], "an ended session's letter comes back");

    let member = Member { session: "sa".into(), agent: Some("ag-letter-live".into()) };
    let first = env.as_(&human(), |tx, ctx| msg::mark_seen(tx, ctx, &member, &[]));
    let again = env.as_(&human(), |tx, ctx| msg::mark_seen(tx, ctx, &member, &[]));
    assert!(first.contains(&to_live) && again.is_empty(), "delivered once, never twice");
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(state_of(&snap, &to_live), vec![LetterState::Offered]);

    let parent = Member::main("sa");
    let read_by_parent = env.as_(&human(), |tx, ctx| msg::mark_seen(tx, ctx, &parent, &[]));
    assert!(read_by_parent.contains(&to_gone), "the parent reads an ended helper's letter: {read_by_parent:?}");
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(state_of(&snap, &to_gone), vec![LetterState::Proxied]);
    let plan = read(&mut env, |r, ctx| town::letters::route(r, ctx, &gone.id));
    assert_eq!(plan.path.first(), Some(&LetterState::Parked), "the cost shown before sending: {plan:?}");
}

/// Town reads write nothing: no inbox item, no wake, no event.
#[test]
fn reading_the_town_writes_nothing() {
    let (mut env, mut t) = town("town-feed-quiet", 2);
    helper(&mut env, "sa", "ag-quiet-1");
    let before = env.db_read(|r| r.last_seq());
    for _ in 0..3 {
        snapshot(&mut env, &mut t);
    }
    assert_eq!(env.db_read(|r| r.last_seq()), before, "a read of the town is a read");
}

/// Two hundred residents: the first snapshot is the cold start.
#[test]
fn cold_start_at_two_hundred_residents() {
    let mut env = Env::new("town-feed-cold");
    // The SubagentStart write before (the run alone) and after (the run and its name), per helper.
    let (mut before, mut after) = (Vec::new(), Vec::new());
    for s in 0..20 {
        let sid = format!("s{s:02}");
        env.start_session(&sid);
        for a in 0..9 {
            let w = env.work(&format!("w{s}-{a}"));
            let at = Instant::now();
            let run = env.subagent(&sid, &format!("ag-cold-{s}-{a}"), &w);
            let ran = at.elapsed();
            env.as_(&session(&sid), |tx, ctx| resident::mint(tx, ctx, &run));
            before.push(ran);
            after.push(at.elapsed());
        }
    }
    let p95 = |v: &mut Vec<std::time::Duration>| {
        v.sort();
        v[v.len() * 95 / 100]
    };
    println!(
        "SubagentStart write p95: {:?} before names, {:?} with the name minted",
        p95(&mut before),
        p95(&mut after)
    );
    let now = env.now();
    let mut t = env.db.read(|r| Town::new(r, now)).unwrap();
    let at = Instant::now();
    let snap = snapshot(&mut env, &mut t);
    let cold = at.elapsed();
    let at = Instant::now();
    let delta = read(&mut env, |r, ctx| t.next(r, ctx, &snap.cursor, None));
    let warm = at.elapsed();
    let bytes = serde_json::to_vec(&snap).unwrap().len();
    println!(
        "town cold start: {} residents in {cold:?} ({bytes} bytes); an empty pull in {warm:?}",
        snap.residents.len()
    );
    assert_eq!(snap.residents.len(), 200);
    assert!(delta.ops.is_empty());
    // Debug builds are several times slower; the bar is a release build's.
    let bar = if cfg!(debug_assertions) { 3000 } else { 300 };
    assert!(cold.as_millis() < bar, "cold start {cold:?} over {bar} ms");
}

/// What can never be a law is refused in core, one class at a time, before any proof is asked.
#[test]
fn the_never_a_law_classes_are_refused() {
    let mut env = Env::new("town-laws-never");
    for kind in [
        "gate:prod",
        "gate:release",
        "config:billing.plan",
        "secret:vault",
        "config:hub.token",
        "delete:search",
        "config:legal.terms",
        "config:merge.agent_repos",
    ] {
        let err = env.try_as(&human(), Source::Ui, |tx, ctx| law::make(tx, ctx, kind, &[])).unwrap_err();
        assert!(err.message.contains("can't be a law"), "{kind}: {}", err.message);
    }
    assert!(env.try_as(&human(), Source::Ui, |tx, ctx| law::make(tx, ctx, "add a repo line", &[])).is_err());
    assert!(env.db_read(law::all).is_empty());
}

/// A law answers the open asks of its kind, is listed with its receipts, and once revoked covers nothing.
#[test]
fn a_law_covers_its_kind_until_revoked() {
    let mut env = Env::new("town-laws-made");
    env.start_session("sa");
    let ask = DecisionAsk {
        kind: DecisionKind::Command,
        what: "Config change to gh.repos.weft (owner keys)".into(),
        ask: "add the repo line".into(),
        unblocks: "the agent's config change".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    let d = env.as_(&session("sa"), |tx, ctx| {
        ops::decide::ask_with(
            tx,
            ctx,
            &ask,
            serde_json::json!({"command": "loom config set …", "law_kind": "config:gh.repos"}),
        )
    });
    let agent_err = env.try_as(&session("sa"), Source::Cli, |tx, ctx| law::make(tx, ctx, "config:gh.repos", &[]));
    assert!(agent_err.is_err(), "only the owner makes a law");
    let made = env.as_(&human(), |tx, ctx| law::make(tx, ctx, "config:gh.repos", std::slice::from_ref(&d.id)));
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Answered, "the law answers the ask it came from");
    assert!(env.db_read(|r| law::covering(r, &["gh.repos.weft"])).is_some());
    assert!(env.db_read(|r| law::covering(r, &["gh.owner"])).is_none(), "another kind is not covered");
    let inbox_before =
        env.db_read(|r| r.events(&loom::store::EventQuery { undelivered: true, ..Default::default() })).len();
    env.as_(&session("sa"), |tx, ctx| law::used(tx, ctx, &made, "gh.repos.weft = \"acme/weft\""));
    let laws = env.db_read(law::all);
    assert_eq!(laws[0].uses, 1, "each use leaves a receipt");
    let inbox_after =
        env.db_read(|r| r.events(&loom::store::EventQuery { undelivered: true, ..Default::default() })).len();
    assert_eq!(inbox_after, inbox_before, "a receipt is no inbox item");
    env.as_(&human(), |tx, ctx| law::revoke(tx, ctx, &made.id));
    assert!(env.db_read(|r| law::covering(r, &["gh.repos.weft"])).is_none(), "a revoked law covers nothing");
}

/// The yard holds one builder at a time and 5% of the day's run time, names branches after the agent, and a plot
/// closes on its own at 72h.
#[test]
fn the_yard_keeps_its_caps() {
    let mut env = Env::new("town-yard");
    env.start_session("sa");
    let mika = helper(&mut env, "sa", "ag-yard-1");
    helper(&mut env, "sa", "ag-yard-2");
    let as_agent =
        |a: &str| Caller { actor_id: Some("agent:builder".into()), agent_id: Some(a.into()), ..session("sa") };
    let open = |env: &mut Env, a: &str, slug: &str| {
        let (a, slug) = (as_agent(a), slug.to_string());
        env.try_as(&a, Source::Cli, |tx, ctx| yard::open(tx, ctx, "acme-app", &slug, "an idea"))
    };
    let refused = env.try_as(&session("sa"), Source::Cli, |tx, ctx| yard::open(tx, ctx, "acme-app", "x", "an idea"));
    assert!(refused.is_err(), "the yard is for subagents");
    let plot = open(&mut env, "ag-yard-1", "faster-replay").unwrap();
    assert_eq!(plot.branch, format!("yard/{}/faster-replay", mika.name.to_lowercase()));
    let second = open(&mut env, "ag-yard-2", "y").unwrap_err();
    assert!(second.message.contains("1 builder at a time"), "{}", second.message);

    end(&mut env, "sa", "ag-yard-1");
    env.advance(73 * 60);
    let now = env.now();
    let plots = env.db_read(|r| yard::plots(r, now));
    assert_eq!(plots[&plot.id].state, yard::PlotState::Archived, "a plot is archived after 72h");
    let reopened = open(&mut env, "ag-yard-2", "y").unwrap();
    assert_eq!(reopened.state, yard::PlotState::Open, "the slot is free again");

    // ag-yard-2 ran all day: half the day's run time is the yard's now.
    let id = reopened.id.clone();
    env.as_(&as_agent("ag-yard-2"), |tx, ctx| yard::close(tx, ctx, &id));
    let spent = env.db_read(|r| yard::spent_pct(r, now));
    assert!(spent > yard::BUDGET_PCT, "{spent}");
    let over = open(&mut env, "ag-yard-2", "z").unwrap_err();
    assert!(over.message.contains("run time"), "{}", over.message);
}
