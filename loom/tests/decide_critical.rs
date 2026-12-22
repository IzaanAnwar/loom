//! An agent's question says whether it is critical; a routine one whose words name nothing critical is answered with
//! its first option, and any other waits for the owner.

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
        routine: Some("an internal naming choice inside the cache".into()),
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

/// A routine ask is answered and listed in the digest; a critical or marked one waits.
#[test]
fn an_agents_routine_ask_is_decided_at_once_and_a_critical_one_waits() {
    let mut env = Env::new("decide-critical-only");
    env.start_session("s1");
    critical_only(&mut env, true);
    let start = env.now();

    let plain = ask("the cache index", "Index the cache by item id or by label?", &["By item id", "By label"]);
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

    // Critical: its words name prod, money, secrets, deletes, grants or what leaves loom, whatever --routine says; or
    // the asker says why.
    let prod = ask("the rollout", "Turn the cache on in prod tonight?", &["Tonight", "Tomorrow"]);
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &prod, &context(2)));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "a prod ask waits");
    let marked = ask("the eviction rule", "Evict by age or by size?", &["By age", "By size"]);
    let critical =
        AskContext { critical: Some("the owner set this rule himself last week".into()), routine: None, ..context(2) };
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &marked, &critical));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "marked critical: it waits");

    // Neither word: refused, naming both.
    let unsorted = AskContext { routine: None, ..context(2) };
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &marked, &unsorted));
    let err = refused.err().expect("refused");
    assert_eq!(err.code, ErrorCode::Usage);
    assert!(err.message.contains("--critical") && err.message.contains("--routine"), "{}", err.message);

    // A body file naming something critical makes a routine ask wait.
    let in_body = AskContext { body: Some("This also drops the old cache rows.".into()), ..context(2) };
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &other_ask(), &in_body));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "its body names a drop");

    // A routine question with no option to record is the agent's own to decide: nothing is left open.
    let before = open(&mut env);
    let bare = ask("the log level", "What log level should the cache use while warming up?", &[]);
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &bare, &context(0)));
    let err = refused.err().expect("refused");
    assert!(err.code == ErrorCode::Refused && err.message.contains("decide it yourself"), "{}", err.message);
    assert_eq!(open(&mut env), before);

    // The owner turns it off: every ask waits again.
    critical_only(&mut env, false);
    let other = ask("the fill order", "Fill the cache in order or at random?", &["In order", "At random"]);
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &other, &context(2)));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "off: it waits");
}

fn other_ask() -> DecisionAsk {
    ask("the warm-up", "Warm the cache at start or lazily?", &["At start", "Lazily"])
}

/// Every risky phrasing is critical even when its asker calls it routine; everyday coding asks stay routine.
#[test]
fn risky_phrasings_are_critical_and_everyday_asks_stay_routine() {
    use ops::decide::critical_why;
    let routine = AskContext { routine: Some("looks small".into()), ..Default::default() };
    assert!(critical_why(&ask("names", "Call it cache or store?", &["cache", "store"]), &routine).is_none());
    let probes = [
        "Remove the users table?",
        "Force-push the rewritten history to main?",
        "Rotate the API keys?",
        "Spend $200 a month on a bigger CI runner?",
        "Send the weekly update to the team Slack channel?",
        "Run the migration on the live database now?",
        "Deploy the hotfix to live?",
        "Give the contractor admin on the repo?",
        "Erase the old backups?",
        "Truncate the events table?",
        "Should the deleted rows be restored?",
        "Rotate the passwords?",
        "Upload the users' data to the vendor?",
        "Make the repo visible to everyone?",
        "Ship v2 to users tonight?",
        "Wire the funds to the supplier?",
        "Rewrite the git log of the shared branch?",
        "Charge the card again?",
        "Invite the freelancer to the org?",
        "Tweet the launch?",
    ];
    for q in probes {
        assert!(critical_why(&ask("x", q, &["Yes", "No"]), &routine).is_some(), "{q}");
    }
    let routine_asks = [
        "Key the cache by item id or by label?",
        "Show the dropdown list of products sorted by name?",
        "Rename parse_payload to decode_body?",
        "Split the main loop into two functions?",
        "Show token counts in the footer?",
        "Raise the Postgres pool size to 20?",
        "Tag the test as slow?",
        "Keep live-reloading on in dev?",
        "Add a history view to the item page?",
        "Move the admin section of the docs?",
        "Remove the unused import?",
        "Force-unwrap the optional here?",
    ];
    for q in routine_asks {
        assert_eq!(critical_why(&ask("x", q, &["Yes", "No"]), &routine), None, "{q}");
    }
    let in_option = ask("x", "Which way?", &["Keep it", "Wipe it"]);
    assert!(critical_why(&in_option, &routine).is_some(), "an option names it");
    let does = AskContext { does: vec!["pushes to prod".into()], ..routine.clone() };
    assert!(critical_why(&ask("x", "Which way?", &["A", "B"]), &does).is_some(), "a --does names it");
    let unsaid = AskContext::default();
    assert!(critical_why(&ask("names", "Call it cache or store?", &["cache", "store"]), &unsaid).is_some());
    let gate = DecisionAsk { gate_for: Some(GateFor::Release), ..ask("x", "Release?", &["Approve"]) };
    assert!(critical_why(&gate, &routine).is_some());
    let chore = DecisionAsk { kind: DecisionKind::Command, ..ask("x", "Run the login", &[]) };
    assert!(critical_why(&chore, &routine).is_some(), "a chore only the owner can do waits");
}
