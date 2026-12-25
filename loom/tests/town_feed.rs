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

/// The agent's run is seen now, as its own tool call records it.
fn work(env: &mut Env, sid: &str, agent: &str) {
    env.as_(&session(sid), |tx, ctx| {
        let run = tx.run_by_agent(agent)?.unwrap();
        ops::run::heartbeat(tx, ctx, &run.id)
    });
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
    assert_eq!(*page, *t.state(), "the page holds exactly the core's town");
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
    use loom::domain::town::view::Status;
    assert_eq!(page.residents[&mika.id].status, Status::Busy, "a running helper is busy");
    let as_mika =
        Caller { actor_id: Some("agent:builder".into()), agent_id: Some("ag-feed-1".into()), ..session("sa") };
    let asked = ask_owner(&mut env, &as_mika, "Go ahead with the cache?");
    follow(&mut env, &mut t, &mut page, &mut cursor);
    assert_eq!(page.residents[&mika.id].status, Status::Waiting, "a helper waiting on the owner waits");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &asked.id, "yes"));
    follow(&mut env, &mut t, &mut page, &mut cursor);
    assert_eq!(page.residents[&mika.id].status, Status::Busy, "answered, it works again");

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
    assert_eq!(page, *t.state(), "two ticks' ops, applied in one go");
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

/// The town's "need you" is Needs you's own count (`needs_you.get`), an ended helper's question included.
#[test]
fn the_towns_count_is_needs_yous_count() {
    let (mut env, mut t) = town("town-feed-needs-you-count", 2);
    helper(&mut env, "sa", "ag-count-1");
    helper(&mut env, "sb", "ag-count-2");
    ask_owner(&mut env, &agent("sa", "ag-count-1"), "Ship the sync change?");
    ask_owner(&mut env, &session("sb"), "Move the cache?");
    ask_owner(&mut env, &agent("sb", "ag-count-2"), "Drop the old index?");
    end(&mut env, "sb", "ag-count-2");
    let (cfg, now) = (env.cfg.clone(), env.now());
    let needs = env.db_read(|r| ops::needs_you::list(r, &cfg, now)).count;
    assert_eq!(needs, 3, "every open question, the ended helper's too");
    assert_eq!(snapshot(&mut env, &mut t).summary.need_you as usize, needs);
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
    end(&mut env, "sa", "ag-letter-live");
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(state_of(&snap, &to_live), vec![LetterState::Offered], "its helper read it, though it ended since");
    assert!(snap.letters.iter().any(|l| l.id == to_live && l.via.as_deref() == Some("after its next tool call")));

    // Sent while its helper lived, unread when it ended: it waits for the session, which reads it for it.
    let late = helper(&mut env, "sa", "ag-letter-late");
    let to_late = say(&mut env, &late.full_name);
    end(&mut env, "sa", "ag-letter-late");
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(state_of(&snap, &to_late), vec![LetterState::Parked], "its helper ended before reading it");

    let parent = Member::main("sa");
    let read_by_parent = env.as_(&human(), |tx, ctx| msg::mark_seen(tx, ctx, &parent, &[]));
    assert!(read_by_parent.contains(&to_gone), "the parent reads an ended helper's letter: {read_by_parent:?}");
    assert!(read_by_parent.contains(&to_late), "and the one its helper left unread: {read_by_parent:?}");
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(state_of(&snap, &to_gone), vec![LetterState::Proxied]);
    assert_eq!(state_of(&snap, &to_late), vec![LetterState::Proxied], "read by its session, for it");
    let via = snap.letters.iter().find(|l| l.id == to_late).and_then(|l| l.via.clone()).unwrap_or_default();
    assert!(via.ends_with("read it for it"), "{via}");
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

/// Two hundred residents: the first snapshot is the cold start. A timing probe, run on purpose
/// (`--ignored --nocapture`, a release build for the real numbers): it prints, it never fails on the clock.
#[test]
#[ignore]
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

    // A busy day's 480 letters, then the page's idle pulls at the app's cadence (a wake every 350 ms): every pull
    // with nothing new is skipped, and the minute's turn reads the town again.
    let handles: Vec<String> =
        (0..20).map(|s| env.db_read(|r| msg::handle(r, &Member::main(&format!("s{s:02}"))))).collect();
    for n in 0..480 {
        let post = Post {
            kind: Kind::Fyi,
            to: Some(handles[(n + 1) % 20].clone()),
            text: format!("note {n}"),
            ..Default::default()
        };
        env.as_(&session(&format!("s{:02}", n % 20)), |tx, ctx| msg::post(tx, ctx, &post));
    }
    let now = env.now();
    let mut t = env.db.read(|r| Town::new(r, now)).unwrap();
    let at = Instant::now();
    let snap = snapshot(&mut env, &mut t);
    let cold = at.elapsed();
    let mut cursor = snap.cursor.clone();
    let mut pull = |env: &mut Env, t: &mut Town| {
        let at = Instant::now();
        let d = read(env, |r, ctx| t.next(r, ctx, &cursor, None));
        cursor = d.cursor.clone();
        at.elapsed()
    };
    pull(&mut env, &mut t);
    let skipped: std::time::Duration = (0..1000).map(|_| pull(&mut env, &mut t)).sum::<std::time::Duration>() / 1000;
    let mut turns = Vec::new();
    for _ in 0..10 {
        env.advance(1);
        turns.push(pull(&mut env, &mut t));
    }
    let turn = turns.iter().sum::<std::time::Duration>() / turns.len() as u32;
    let per_minute = turn + skipped * (60_000 / 350 - 1);
    println!(
        "with {} letters: cold start {cold:?}; an idle pull {skipped:?}; the minute's rebuild {turn:?}; idle cost \
         {:.3}% of a core at a pull per 350 ms",
        snap.letters.len(),
        per_minute.as_secs_f64() / 60.0 * 100.0
    );
}

/// What can never be a law is refused in core, one class at a time, before any proof is asked: only the listed
/// kinds can be one.
#[test]
fn the_never_a_law_classes_are_refused() {
    let mut env = Env::new("town-laws-never");
    for kind in [
        "gate:prod",
        "gate:release",
        "gate:done",
        "config:billing.plan",
        "secret:vault",
        "config:hub.token",
        "delete:search",
        "config:legal.terms",
        "config:merge.agent_repos",
        "config:gh",
        "config:gh.owner",
        "config:team.share",
        "config:decide.critical_only",
        "setting:decide.critical_only",
        "config:gh.repos",
        "add a repo line",
    ] {
        let err = env.try_as(&human(), Source::Ui, |tx, ctx| law::make(tx, ctx, kind, &[])).unwrap_err();
        assert!(err.message.contains("can't be a law"), "{kind}: {}", err.message);
    }
    assert!(env.db_read(law::all).is_empty());
}

fn repo_line(key: &str, owner: &str) -> law::Touch {
    law::Touch { key: format!("gh.repos.{key}"), added: true, repo_owner: Some(owner.into()), number: None }
}

/// A repo law is one GitHub owner's, adds only, answers the open asks of its kind, is listed with its receipts,
/// and once revoked covers nothing.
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
    let kind = "config:gh.repos@weftco";
    let d = env.as_(&session("sa"), |tx, ctx| {
        ops::decide::ask_with(tx, ctx, &ask, serde_json::json!({"command": "loom config set …", "law_kind": kind}))
    });
    let agent_err = env.try_as(&session("sa"), Source::Cli, |tx, ctx| law::make(tx, ctx, kind, &[]));
    assert!(agent_err.is_err(), "only the owner makes a law");
    let made = env.as_(&human(), |tx, ctx| law::make(tx, ctx, kind, std::slice::from_ref(&d.id)));
    assert_eq!(env.db_decision(&d.id).state, DecisionState::Answered, "the law answers the ask it came from");
    let cfg = env.cfg.clone();
    let covers = |env: &mut Env, t: Vec<law::Touch>| env.db_read(|r| law::covering(r, &cfg, &t)).is_some();
    assert!(covers(&mut env, vec![repo_line("weft", "WeftCo")]));
    assert!(!covers(&mut env, vec![repo_line("other", "otherco")]), "a law for one owner doesn't cover another");
    assert!(!covers(&mut env, vec![law::Touch { added: false, ..repo_line("weft", "weftco") }]), "add-only");
    let owner = law::Touch { key: "gh.owner".into(), ..Default::default() };
    assert!(!covers(&mut env, vec![owner]), "another kind is not covered");
    let inbox_before =
        env.db_read(|r| r.events(&loom::store::EventQuery { undelivered: true, ..Default::default() })).len();
    env.as_(&session("sa"), |tx, ctx| law::used(tx, ctx, &made, "gh.repos.weft = \"weftco/weft\""));
    let laws = env.db_read(law::all);
    assert_eq!(laws[0].uses, 1, "each use leaves a receipt");
    let inbox_after =
        env.db_read(|r| r.events(&loom::store::EventQuery { undelivered: true, ..Default::default() })).len();
    assert_eq!(inbox_after, inbox_before, "a receipt is no inbox item");
    let token = "ghp_a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8";
    env.as_(&session("sa"), |tx, ctx| law::used(tx, ctx, &made, &format!("gh.token = \"{token}\"")));
    let receipts = env.db_read(|r| town::receipts(r, &made.id));
    assert!(receipts.iter().all(|(_, what)| !what.contains(token)), "a receipt never carries a secret: {receipts:?}");
    env.as_(&human(), |tx, ctx| law::revoke(tx, ctx, &made.id));
    assert!(!covers(&mut env, vec![repo_line("weft", "weftco")]), "a revoked law covers nothing");
}

/// An ask of a kind a law may cover offers "Make it a law" on its roadblock, with the owner's proof; another ask
/// offers only its answer.
#[test]
fn an_ask_of_a_law_kind_offers_the_law() {
    let (mut env, mut t) = town("town-ask-law", 2);
    let ask = DecisionAsk {
        kind: DecisionKind::Command,
        what: "Config change to gh.repos.weft (owner keys)".into(),
        ask: "add the repo line".into(),
        unblocks: "the agent's config change".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    let kind = "config:gh.repos@weftco";
    let lawful = env.as_(&session("sa"), |tx, ctx| {
        ops::decide::ask_with(tx, ctx, &ask, serde_json::json!({"command": "loom config set …", "law_kind": kind}))
    });
    let plain = ask_owner(&mut env, &session("sb"), "Ship the cache?");
    let page = snapshot(&mut env, &mut t).state();
    let clears = |id: &str| page.blocks[&format!("ask:{id}")].clears.clone();
    let law = clears(&lawful.id).into_iter().find(|c| c.op == "town.law.make").expect("the ask offers its law");
    assert_eq!(law.args, serde_json::json!({"kind": kind, "from": [lawful.id]}));
    assert!(law.proof && law.act == "grant", "making a law is the owner's critical act: {law:?}");
    assert!(clears(&plain.id).iter().all(|c| c.op != "town.law.make"), "an ask with no law kind offers no law");
}

/// While agents merge every repo, a repo they add would be theirs to merge too: a repo law is neither made nor
/// honoured then.
#[test]
fn a_repo_law_never_hands_agents_merges() {
    let mut env = Env::new("town-laws-merges");
    let made = env.as_(&human(), |tx, ctx| law::make(tx, ctx, "config:gh.repos@weftco", &[]));
    // The owner's grant as loom stores it, set through his proof in real use.
    env.as_(&human(), |tx, _| tx.set_meta("settings", r#"{"merge.agent_repos":"*"}"#));
    let cfg = env.cfg.clone();
    assert!(env.db_read(|r| law::covering(r, &cfg, &[repo_line("weft", "weftco")])).is_none());
    env.as_(&human(), |tx, ctx| law::revoke(tx, ctx, &made.id));
    let err = env.try_as(&human(), Source::Ui, |tx, ctx| law::make(tx, ctx, "config:gh.repos@weftco", &[]));
    assert!(err.unwrap_err().message.contains("merge every repo"));
}

/// The yard holds one working builder at a time and 72 builder-minutes a day, names branches after the agent, lets
/// only its agent or the owner close a plot, and a plot closes on its own at 72h.
#[test]
fn the_yard_keeps_its_caps() {
    let mut env = Env::new("town-yard");
    env.start_session("sa");
    let mika = helper(&mut env, "sa", "ag-yard-1");
    helper(&mut env, "sa", "ag-yard-2");
    helper(&mut env, "sa", "ag-yard-3");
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
    assert!(second.message.contains("1 working builder at a time"), "{}", second.message);

    // Its builder works ten minutes and rests: after two hours the plot no longer holds the slot.
    env.advance(10);
    work(&mut env, "sa", "ag-yard-1");
    end(&mut env, "sa", "ag-yard-1");
    let first_drop = env.now().plus(std::time::Duration::from_secs(24 * 3600));
    env.advance(121);
    let other = open(&mut env, "ag-yard-2", "y").unwrap();
    let id = other.id.clone();
    let stranger = env.try_as(&as_agent("ag-yard-3"), Source::Cli, |tx, ctx| yard::close(tx, ctx, &id));
    let stranger = stranger.unwrap_err().message;
    assert!(stranger.contains("(its agent) or the owner closes"), "another agent never closes it: {stranger}");

    // ag-yard-2 works ten hours in its plot: the yard's minutes for the day are spent.
    env.advance(600);
    work(&mut env, "sa", "ag-yard-2");
    let now = env.now();
    let spend = env.db_read(|r| yard::spent(r, now));
    assert!(spend.over() && spend.minutes == 610, "both plots' runs count: {spend:?}");
    assert_eq!(spend.next_drop_at, Some(first_drop), "the earliest run drops first");
    assert!(env.db_read(|r| Ok(yard::within_budget(r, now).is_err())), "a heavy run on a yard branch waits");
    env.as_(&human(), |tx, ctx| yard::close(tx, ctx, &id));
    let over = open(&mut env, "ag-yard-3", "z").unwrap_err();
    assert!(over.message.contains("builder-minutes"), "{}", over.message);

    // The spend counts until a day after the run was last seen, then drops whole.
    env.advance(24 * 60 - 1);
    let now = env.now();
    assert!(env.db_read(|r| yard::spent(r, now)).over(), "still within the day");
    env.advance(1);
    let now = env.now();
    assert_eq!(env.db_read(|r| yard::spent(r, now)), yard::Spend::default(), "no plot ran in the last day");

    env.advance(73 * 60);
    let now = env.now();
    let plots = env.db_read(|r| yard::plots(r, now));
    assert_eq!(plots[&plot.id].state, yard::PlotState::Archived, "a plot is archived after 72h");
    assert_eq!(open(&mut env, "ag-yard-3", "z").unwrap().state, yard::PlotState::Open);
}

/// The hall carries the yard's spend as facts: over 26 quiet hours with a plot open, it moves only when the plot's
/// agent runs and when that run leaves the day.
#[test]
fn a_quiet_yard_moves_the_hall_only_at_spends_and_drops() {
    let (mut env, mut t) = town("town-feed-quiet-yard", 2);
    helper(&mut env, "sa", "ag-quiet-1");
    let me = Caller { actor_id: Some("agent:builder".into()), agent_id: Some("ag-quiet-1".into()), ..session("sa") };
    env.try_as(&me, Source::Cli, |tx, ctx| yard::open(tx, ctx, "acme-app", "an-idea", "an idea")).unwrap();
    env.advance(30);
    work(&mut env, "sa", "ag-quiet-1");
    let snap = snapshot(&mut env, &mut t);
    assert_eq!((snap.hall.yard.spent, snap.hall.yard.budget), (30, yard::BUDGET_MINUTES));
    assert!(snap.hall.yard.next_drop_at.is_some());
    let (mut page, mut cursor) = (snap.state(), snap.cursor.clone());
    let mut moved = Vec::new();
    for minute in 1..=26 * 60 {
        env.advance(1);
        if minute == 60 {
            work(&mut env, "sa", "ag-quiet-1");
        }
        let ops = follow(&mut env, &mut t, &mut page, &mut cursor);
        if ops.iter().any(|o| matches!(o, Op::Hall { .. })) {
            moved.push((minute, page.hall.yard.spent));
        }
    }
    assert_eq!(moved, vec![(60, 90), (60 + 24 * 60, 0)], "a spend at minute 60, its drop a day later");
}

/// What the core drops leaves the page too: a settled letter after its quarter hour, a busy day past the window.
/// A letter still waiting stays in both, however many letters came after it.
#[test]
fn a_page_drops_what_the_core_drops() {
    let (mut env, mut t) = town("town-feed-drops", 4);
    let snap = snapshot(&mut env, &mut t);
    let (mut page, mut cursor) = (snap.state(), snap.cursor.clone());
    let gone = helper(&mut env, "sa", "ag-drops-1");
    end(&mut env, "sa", "ag-drops-1");
    let say = |env: &mut Env, to: &str, text: &str| {
        let post = Post { kind: Kind::Fyi, to: Some(to.into()), text: text.into(), ..Default::default() };
        env.as_(&session("sb"), |tx, ctx| msg::post(tx, ctx, &post)).id
    };
    let waiting = say(&mut env, &gone.full_name, "for when you're back");
    let read_one = say(&mut env, "cal", "read me");
    follow(&mut env, &mut t, &mut page, &mut cursor);
    env.as_(&human(), |tx, ctx| msg::mark_seen(tx, ctx, &Member::main("sc"), &[]));
    follow(&mut env, &mut t, &mut page, &mut cursor);
    assert!(page.letters.keys().any(|(id, _)| *id == read_one));
    // A busy day: 525 letters after those two, more than the day's window holds.
    for n in 0..175 {
        say(&mut env, "all", &format!("note {n}"));
    }
    // ann (sa) leaves hers unread, so her helper's letter still waits.
    for sid in ["sc", "sd"] {
        env.as_(&human(), |tx, ctx| msg::mark_seen(tx, ctx, &Member::main(sid), &[]));
    }
    let ops = follow(&mut env, &mut t, &mut page, &mut cursor);
    assert!(ops.iter().any(|o| matches!(o, Op::MailDel { id, .. } if *id == read_one)), "read, then out of the day");
    assert!(page.letters.keys().any(|(id, _)| *id == waiting), "a waiting letter never leaves unread");
    env.advance(25 * 60);
    follow(&mut env, &mut t, &mut page, &mut cursor);
    assert!(page.letters.keys().any(|(id, _)| *id == waiting), "a day later it still waits on the doorstep");
}

/// A small deterministic generator for the property test.
struct Rng(u64);

impl Rng {
    fn next(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// For random days of loom (helpers born and ending, letters sent and read, questions asked and answered, hours and
/// days passing, the core restarting), a page that applies every answer holds exactly the core's town.
#[test]
fn every_delta_applied_gives_exactly_the_snapshot() {
    for seed in [7u64, 1234, 98765] {
        let (mut env, mut t) = town(&format!("town-feed-prop-{seed}"), 4);
        let mut rng = Rng(seed);
        let snap = snapshot(&mut env, &mut t);
        let (mut page, mut cursor) = (snap.state(), snap.cursor.clone());
        let (mut helpers, mut live, mut asks): (u32, Vec<(String, String)>, Vec<String>) = (0, Vec::new(), Vec::new());
        for _ in 0..90 {
            let sid = NAMES[rng.next(4) as usize].0.to_string();
            match rng.next(9) {
                0 | 1 => {
                    helpers += 1;
                    let agent = format!("ag-prop-{seed}-{helpers}");
                    helper(&mut env, &sid, &agent);
                    live.push((sid, agent));
                }
                2 if !live.is_empty() => {
                    let (s, a) = live.remove(rng.next(live.len() as u64) as usize);
                    end(&mut env, &s, &a);
                }
                3 | 4 => {
                    let to = match rng.next(3) {
                        0 => "all".to_string(),
                        1 => NAMES[rng.next(4) as usize].1.to_string(),
                        _ => live.first().map_or("ann".into(), |(_, a)| format!("{sid}/{a}")),
                    };
                    let post = Post { kind: Kind::Fyi, to: Some(to), text: "a note".into(), ..Default::default() };
                    let _ = env.try_as(&session(&sid), Source::Cli, |tx, ctx| msg::post(tx, ctx, &post));
                }
                5 => {
                    env.as_(&human(), |tx, ctx| msg::mark_seen(tx, ctx, &Member::main(&sid), &[]));
                }
                6 => match asks.pop() {
                    Some(d) => {
                        env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "yes"));
                    }
                    None => asks.push(ask_owner(&mut env, &session(&sid), "Go ahead?").id),
                },
                7 => env.advance([1, 16, 130, 25 * 60][rng.next(4) as usize]),
                _ => {
                    // The core restarts: the page's cursor is another epoch's, so it gets the whole town.
                    let now = env.now();
                    t = env.db.read(|r| Town::new(r, now)).unwrap();
                }
            }
            follow(&mut env, &mut t, &mut page, &mut cursor);
        }
    }
}

/// The disk block dates from when free disk fell under the floor, not from each read, so its age grows and a
/// quiet minute sends nothing.
#[test]
fn the_disk_block_dates_from_when_disk_fell_low() {
    let (mut env, mut t) = town("town-feed-disk", 1);
    let low = loom::domain::health::Facts { disk_free_bytes: Some(1_000_000_000), ..Default::default() };
    let since = |s: &Snapshot| s.blocks.iter().find(|b| b.id == "disk").map(|b| b.since);
    let first = read(&mut env, |r, ctx| t.snapshot(r, ctx, Some(&low)));
    let began = since(&first).expect("a disk block");
    env.advance(30);
    let later = read(&mut env, |r, ctx| t.snapshot(r, ctx, Some(&low)));
    assert_eq!(since(&later), Some(began), "the same block, as old as the low disk");
    let quiet = read(&mut env, |r, ctx| t.next(r, ctx, &later.cursor, Some(&low)));
    assert!(quiet.ops.is_empty(), "nothing moved: {:?}", quiet.ops);
    let fine = loom::domain::health::Facts { disk_free_bytes: Some(900_000_000_000), ..Default::default() };
    assert_eq!(since(&read(&mut env, |r, ctx| t.snapshot(r, ctx, Some(&fine)))), None, "cleared");
}

/// Time alone moves the town: with nothing written, an ended helper retires from the plaza after its day.
#[test]
fn a_quiet_day_still_moves_the_town() {
    let (mut env, mut t) = town("town-feed-clock", 1);
    let snap = snapshot(&mut env, &mut t);
    let (mut page, mut cursor) = (snap.state(), snap.cursor.clone());
    let mika = helper(&mut env, "sa", "ag-clock-1");
    end(&mut env, "sa", "ag-clock-1");
    follow(&mut env, &mut t, &mut page, &mut cursor);
    assert_eq!(page.residents[&mika.id].status, loom::domain::town::view::Status::Parked);
    let last = env.db_read(|r| r.last_seq());
    env.advance(25 * 60);
    let ops = follow(&mut env, &mut t, &mut page, &mut cursor);
    assert_eq!(env.db_read(|r| r.last_seq()), last, "nothing was written");
    assert!(!ops.is_empty(), "the day passing alone changes the town");
    assert!(page.residents.get(&mika.id).is_none_or(|r| r.status != loom::domain::town::view::Status::Parked));
}

/// The core sends facts and the page writes time: with nothing written, every pull across minute turns is empty,
/// though a resident's last action and a block's loss age on the page.
#[test]
fn a_quiet_town_sends_nothing_as_minutes_pass() {
    let (mut env, mut t) = town("town-feed-still", 2);
    env.emit(&session("sa"), Source::Hook, |ctx| {
        ctx.event(loom::domain::event::ty::TOOL_BASH).subject("cargo test").outcome("ok")
    });
    helper(&mut env, "sb", "ag-still-1");
    ask_owner(&mut env, &session("sa"), "Ship the cache?");
    let snap = snapshot(&mut env, &mut t);
    let (mut page, mut cursor) = (snap.state(), snap.cursor.clone());
    let sa = &page.residents["s_sa"];
    assert!(sa.action.as_deref().is_some_and(|a| !a.contains("ago")), "no age in the words: {:?}", sa.action);
    assert!(sa.action_at.is_some(), "the action's time is a fact the page ages");
    let ask = page.blocks.values().find(|b| b.id.starts_with("ask:")).expect("an ask block").blast;
    assert!(ask.stopped > 0 && ask.since > 0, "{ask:?}");
    for minute in 1..=5 {
        env.advance(1);
        let ops = follow(&mut env, &mut t, &mut page, &mut cursor);
        assert!(ops.is_empty(), "minute {minute}: nothing was written, nothing is sent: {ops:?}");
    }
    assert!(ask.resident_minutes(env.now()) >= 5, "the loss still grows, counted where it is shown");
}

/// The light follows the owner's local hour at each instant, offset included, and is sent when it changes.
#[test]
fn the_light_follows_the_owners_hour() {
    use loom::domain::town::view::Light;
    let (mut env, mut t) = town("town-feed-light", 1);
    env.cfg.today.utc_offset_minutes = Some(0);
    let minute_of_day = |env: &Env| env.now().unix_ms().div_euclid(60_000).rem_euclid(1440) as u64;
    env.advance((4 * 60 + 59 + 1440 - minute_of_day(&env)) % 1440);
    let snap = snapshot(&mut env, &mut t);
    assert_eq!(snap.summary.light, Light::Night, "04:59");
    let (mut page, mut cursor) = (snap.state(), snap.cursor.clone());
    let sent = |ops: &[Op]| ops.iter().any(|o| matches!(o, Op::Sum { s } if s.contains_key("light")));
    for (minutes, light, at) in [
        (1, Light::Dawn, "05:00"),
        (180, Light::Day, "08:00"),
        (540, Light::Dusk, "17:00"),
        (180, Light::Night, "20:00"),
    ] {
        env.advance(minutes - 1);
        assert!(!sent(&follow(&mut env, &mut t, &mut page, &mut cursor)), "nothing yet before {at}");
        env.advance(1);
        let ops = follow(&mut env, &mut t, &mut page, &mut cursor);
        assert!(sent(&ops) && page.summary.light == light, "{at}: {:?}", page.summary.light);
    }
    // The town is read again at the next minute: 21:00 UTC is 02:30 at +5:30, still night, and 16:00 at -5:00, day.
    env.advance(60);
    env.cfg.today.utc_offset_minutes = Some(330);
    env.advance(1);
    assert!(!sent(&follow(&mut env, &mut t, &mut page, &mut cursor)));
    env.cfg.today.utc_offset_minutes = Some(-300);
    env.advance(1);
    assert!(sent(&follow(&mut env, &mut t, &mut page, &mut cursor)) && page.summary.light == Light::Day);
}
