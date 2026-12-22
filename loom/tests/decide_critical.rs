//! An agent's question waits for the owner only when it is critical; any other is answered with its first option.

mod common;

use common::*;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::decide::{AskContext, Asked, CRITICAL_ONLY};
use loom::domain::ops::{self, settings};
use loom::error::ErrorCode;
use loom::store::{DecisionQuery, Reader, Store};

fn ask(what: &str, question: &str, options: &[&str]) -> DecisionAsk {
    DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From Nami, building the item cache: {what}"),
        ask: question.into(),
        unblocks: "Nami's next step on the cache".into(),
        options: options.iter().map(|o| o.to_string()).collect(),
        gate_for: None,
        work_id: None,
    }
}

fn context(options: usize) -> AskContext {
    AskContext {
        situation: Some("The cache layer is half built and both ways pass the tests".into()),
        does: (0..options).map(|i| format!("takes way {i}")).collect(),
        ..Default::default()
    }
}

fn critical_only(env: &mut Env, on: bool) {
    let value = if on { "on" } else { "off" };
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, CRITICAL_ONLY, Some(value), None));
}

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn open(env: &mut Env) -> usize {
    let q = DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
    env.db_read(|r| ops::decide::list(r, &q)).len()
}

/// A non-critical ask is answered and listed in the digest; a critical or marked one waits.
#[test]
fn an_agents_non_critical_ask_is_decided_at_once_and_a_critical_one_waits() {
    let mut env = Env::new("decide-critical-only");
    env.start_session("s1");
    critical_only(&mut env, true);
    let start = env.now();

    let plain = ask("the key format", "Key the cache by item id or by label?", &["By item id", "By label"]);
    let decided = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &plain, &context(2)));
    let Asked::Decided(d, line) = decided else { panic!("a non-critical ask is decided, not left open") };
    assert_eq!((d.state, d.answer.as_deref()), (DecisionState::Answered, Some("By item id")), "the recommended option");
    assert!(d.answered_by.as_deref().is_some_and(|by| by.starts_with("service:")), "as loom: {:?}", d.answered_by);
    assert!(line.contains("loom decide digest"), "{line}");
    let digest = env.db_read(|r| ops::decide::digest(r, start));
    let listed: Vec<(&str, &str)> = digest.iter().map(|a| (a.id.as_str(), a.option.as_str())).collect();
    assert_eq!(listed, [(d.id.as_str(), "By item id")]);
    let board = read(&mut env, |r, ctx| ops::digest::digest(r, ctx));
    assert_eq!(
        board.decided_for_you.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
        [d.id.as_str()],
        "on the board"
    );

    // Critical: its words name prod, money, secrets, deletes, grants or what leaves loom; or the asker says why.
    let prod = ask("the rollout", "Turn the cache on in prod tonight?", &["Tonight", "Tomorrow"]);
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &prod, &context(2)));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "a prod ask waits");
    let marked = ask("the eviction rule", "Evict by age or by size?", &["By age", "By size"]);
    let critical = AskContext { critical: Some("the owner set this rule himself last week".into()), ..context(2) };
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &marked, &critical));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "marked critical: it waits");

    // A non-critical question with no option to record is the agent's own to decide: nothing is left open.
    let before = open(&mut env);
    let bare = ask("the log level", "What log level should the cache use while warming up?", &[]);
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &bare, &context(0)));
    let err = refused.err().expect("refused");
    assert!(err.code == ErrorCode::Refused && err.message.contains("decide it yourself"), "{}", err.message);
    assert_eq!(open(&mut env), before);

    // The owner turns it off: every ask waits again.
    critical_only(&mut env, false);
    let other = ask("the warm-up", "Warm the cache at start or lazily?", &["At start", "Lazily"]);
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &other, &context(2)));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "off: it waits");
}

/// Prod, secrets, outside messages, money, gates and owner chores are critical; naming is not.
#[test]
fn only_the_listed_matters_are_critical() {
    use ops::decide::critical_why;
    let none = AskContext::default();
    assert!(critical_why(&ask("names", "Call it cache or store?", &["cache", "store"]), &none).is_none());
    for q in ["Drop the old table?", "Rotate the API token?", "Send the customer email?", "Change the pricing page?"] {
        assert!(critical_why(&ask("x", q, &["Yes", "No"]), &none).is_some(), "{q}");
    }
    let gate = DecisionAsk { gate_for: Some(GateFor::Release), ..ask("x", "Release?", &["Approve"]) };
    assert!(critical_why(&gate, &none).is_some());
    let chore = DecisionAsk { kind: DecisionKind::Command, ..ask("x", "Run the login", &[]) };
    assert!(critical_why(&chore, &none).is_some(), "a chore only the owner can do waits");
}
