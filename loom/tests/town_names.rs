//! Town names: minted once per subagent, unique among the living, a cool-off before a given name returns, a full
//! name never twice, stable across a resume and a rebuild, and every old handle still an address.

mod common;

use std::collections::BTreeSet;

use common::*;
use loom::cli::app::Caller;
use loom::domain::model::*;
use loom::domain::ops::msg::{Member, To};
use loom::domain::ops::resident::{self, pool};
use loom::domain::ops::{self, Ctx};
use loom::error::Result;

fn helper(env: &mut Env, sid: &str, agent: &str) -> Run {
    let mut input = start("");
    input.work_id = None;
    input.kind = RunKind::Research;
    input.agent_id = Some(agent.to_string());
    input.enforce = false;
    input.session_id = Some(sid.to_string());
    let who = Caller { actor_id: Some("agent:research".into()), ..session(sid) };
    env.as_(&who, |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap()
}

fn mint(env: &mut Env, run: &Run) -> Resident {
    let run = run.clone();
    env.as_(&session(run.session_id.as_deref().unwrap()), |tx, ctx| resident::mint(tx, ctx, &run))
}

fn named(env: &mut Env, sid: &str, agent: &str) -> Resident {
    let run = helper(env, sid, agent);
    mint(env, &run)
}

fn end(env: &mut Env, run_of: &Resident) {
    let agent = run_of.agent_id.clone().unwrap();
    let sid = run_of.session_id.clone();
    env.as_(&session(&sid), |tx, ctx| {
        let run = tx.run_by_agent(&agent)?.unwrap();
        ops::run::stop(tx, ctx, &run.id, RunOutcome::Completed, None)
    });
}

/// An agent id whose first choice of given name is `given`.
fn agent_choosing(given: &str, tag: &str) -> String {
    let p = pool::pool();
    (0..200_000)
        .map(|i| format!("ag-{tag}-{i}"))
        .find(|a| p.given[(pool::hash(a) % p.given.len() as u64) as usize].eq_ignore_ascii_case(given))
        .expect("an agent id that starts on that name")
}

fn parse(env: &mut Env, spec: &str) -> Result<To> {
    let spec = spec.to_string();
    env.try_as(&human(), Source::Cli, |tx, ctx: &Ctx| To::parse(&*tx, ctx, &spec))
}

#[test]
fn given_names_are_unique_among_the_living() {
    let mut env = Env::new("town-names-unique");
    env.start_session("sa");
    let mut seen = BTreeSet::new();
    for i in 0..300 {
        let res = named(&mut env, "sa", &format!("ag-live-{i}"));
        assert!(seen.insert(res.name.to_lowercase()), "{} handed out twice among the living", res.name);
        assert!(res.full_name.starts_with(&format!("{} ", res.name)));
    }
}

#[test]
fn a_parked_helpers_name_is_still_held() {
    let mut env = Env::new("town-names-parked");
    env.start_session("sa");
    let first = named(&mut env, "sa", "ag-first");
    end(&mut env, &first);
    env.advance(60);
    let second = named(&mut env, "sa", &agent_choosing(&first.name, "p"));
    assert_ne!(second.name, first.name, "an ended helper whose session lives is parked, and keeps its name");
}

#[test]
fn a_given_name_returns_only_after_the_cool_off() {
    let mut env = Env::new("town-names-cool-off");
    env.start_session("sa");
    let first = named(&mut env, "sa", "ag-first");
    end(&mut env, &first);
    // Parked for 24 h, then 72 h of cool-off.
    env.advance(24 * 60 + 71 * 60);
    let early = named(&mut env, "sa", &agent_choosing(&first.name, "early"));
    assert_ne!(early.name, first.name, "inside the cool-off");
    env.advance(2 * 60);
    let late = named(&mut env, "sa", &agent_choosing(&first.name, "late"));
    assert_eq!(late.name, first.name, "the given name returns after the cool-off");
    assert_ne!(late.full_name, first.full_name, "a full name is never used twice");
}

#[test]
fn a_full_name_is_never_used_twice() {
    let mut env = Env::new("town-names-full");
    env.start_session("sa");
    let mut full = BTreeSet::new();
    for i in 0..1500 {
        let res = named(&mut env, "sa", &format!("ag-cycle-{i}"));
        assert!(full.insert(res.full_name.to_lowercase()), "{} reused", res.full_name);
        end(&mut env, &res);
        // Every helper retires well before the next: each given name comes back again and again.
        env.advance(100 * 60);
    }
}

#[test]
fn a_name_is_minted_once_and_survives_a_resume_and_a_rebuild() {
    let mut env = Env::new("town-names-stable");
    env.start_session("sa");
    let run = helper(&mut env, "sa", "ag-stable");
    let first = mint(&mut env, &run);
    assert_eq!(mint(&mut env, &run), first, "a re-fired start names nobody again");
    let n = env
        .db_read(|r| r.events(&loom::store::EventQuery { kinds: vec!["resident.named".into()], ..Default::default() }));
    assert_eq!(n.len(), 1);
    env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    let again = env.db_read(|r| r.resident_by_agent("ag-stable")).unwrap();
    assert_eq!(again, first, "rebuild replays the name, never mints a new one");
}

#[test]
fn every_address_reaches_the_same_helper() {
    let mut env = Env::new("town-names-addresses");
    env.start_session("sa");
    env.as_(&session("sa"), |tx, ctx| ops::claim::name_session(tx, ctx, Some("sa"), "Haru"));
    let res = named(&mut env, "sa", "ag-addr");
    let want = To::Agent(Member { session: "sa".into(), agent: Some("ag-addr".into()) });
    let legacy = res.handle.clone();
    assert_eq!(legacy, "Haru/research-1", "the handle it had before its name");
    for spec in [res.name.clone(), format!("Haru/{}", res.name), legacy, res.full_name.clone()] {
        assert_eq!(parse(&mut env, &spec).unwrap(), want, "{spec}");
    }
    let handle = env.db_read(|r| ops::msg::handle(r, &Member { session: "sa".into(), agent: Some("ag-addr".into()) }));
    assert_eq!(handle, format!("Haru/{}", res.name), "the room shows the name");
}

#[test]
fn a_retired_helper_is_reached_by_its_full_name_only() {
    let mut env = Env::new("town-names-retired");
    env.start_session("sa");
    let res = named(&mut env, "sa", "ag-old");
    end(&mut env, &res);
    env.advance(25 * 60);
    let bare = parse(&mut env, &res.name).unwrap();
    assert!(!matches!(bare, To::Agent(_)), "a bare given name reaches the living only: {bare:?}");
    let full = parse(&mut env, &res.full_name).unwrap();
    assert_eq!(full, To::Agent(Member { session: "sa".into(), agent: Some("ag-old".into()) }));
}

#[test]
fn a_live_sessions_name_is_never_a_helpers() {
    let mut env = Env::new("town-names-session");
    env.start_session("sa");
    let probe = agent_choosing(pool::pool().given[0], "s");
    env.as_(&session("sa"), |tx, ctx| ops::claim::name_session(tx, ctx, Some("sa"), pool::pool().given[0]));
    let res = named(&mut env, "sa", &probe);
    assert!(!res.name.eq_ignore_ascii_case(pool::pool().given[0]), "{} is the session's", res.name);
}

/// A living helper's given name is its address: a session can't take it, and may once the helper retired.
#[test]
fn a_session_never_takes_a_living_helpers_name() {
    let mut env = Env::new("town-names-shadow");
    env.start_session("sa");
    env.start_session("sb");
    let res = named(&mut env, "sa", "ag-shadow-1");
    let name = res.name.clone();
    let taken = env.try_as(&session("sb"), Source::Cli, |tx, ctx| ops::claim::name_session(tx, ctx, Some("sb"), &name));
    assert!(taken.unwrap_err().message.contains("a helper living in the room"));
    end(&mut env, &res);
    env.advance(25 * 60);
    let name = res.name.clone();
    env.as_(&session("sb"), |tx, ctx| ops::claim::name_session(tx, ctx, Some("sb"), &name));
}
