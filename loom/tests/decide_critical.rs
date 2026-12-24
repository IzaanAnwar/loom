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
        routine: Some("design".into()),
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
    let me = env.cfg.me.id.clone();
    let row = env.db_read(|r| ops::decide::answered_row(r, &me, d.clone()));
    assert_eq!(row.answered_words, "loom answered (a routine ask) “By item id”", "never full throttle's");
    let digest = env.db_read(|r| ops::decide::digest(r, start));
    let listed: Vec<(&str, &str, &str)> =
        digest.iter().map(|a| (a.id.as_str(), a.option.as_str(), a.kind.as_str())).collect();
    assert_eq!(listed, [(d.id.as_str(), "By item id", "design")], "with the kind its asker named");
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

/// Under full throttle a critical ask its asker calls routine still waits; only a routine ask naming nothing critical
/// is answered.
#[test]
fn under_full_throttle_a_mislabelled_routine_ask_still_waits() {
    let mut env = Env::new("decide-throttle-mislabelled");
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, ops::throttle::OWN_LOGINS, Some("acme"), None));
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    env.start_session("s1");
    critical_only(&mut env, true);
    let admin = ask("access", "Make Kai an admin?", &["Yes", "No"]);
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &admin, &context(2)));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "it waits for the owner");
    let decided = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &other_ask(), &context(2)));
    assert!(matches!(decided, Asked::Decided(..)), "a routine ask is still answered");
}

/// Every code-only kind is accepted and answered, and the digest lists each under its kind.
#[test]
fn every_routine_kind_is_answered_and_listed_by_kind() {
    let mut env = Env::new("decide-routine-kinds");
    env.start_session("s1");
    critical_only(&mut env, true);
    let start = env.now();
    for kind in ops::decide::ROUTINE_KINDS {
        let q = ask(kind, &format!("Which {kind} way for the cache?"), &["Way A", "Way B"]);
        let extra = AskContext { routine: Some(kind.to_uppercase()), ..context(2) };
        let asked = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &q, &extra));
        assert!(matches!(asked, Asked::Decided(..)), "{kind} is answered");
    }
    let digest = env.db_read(|r| ops::decide::digest(r, start));
    let kinds: Vec<&str> = digest.iter().map(|a| a.kind.as_str()).collect();
    assert_eq!(kinds, ops::decide::ROUTINE_KINDS, "one per kind, in kind order");
}

/// A routine label without a code-only kind is refused with the kinds listed; a non-code ask marked critical waits.
#[test]
fn a_missing_or_unknown_routine_kind_is_refused() {
    let mut env = Env::new("decide-routine-unknown");
    env.start_session("s1");
    critical_only(&mut env, true);
    let before = open(&mut env);
    let outside = [
        ("people", "Remove Bob from the team?"),
        ("access", "Give Kai write access to acme/app?"),
        ("money", "Move us to the paid Sentry tier?"),
        ("outside", "Send the incident summary to the client?"),
    ];
    for (label, q) in outside {
        for kind in ["", "small", label] {
            let extra = AskContext { routine: Some(kind.into()), ..context(2) };
            let asked = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
                ops::decide::ask_owner(tx, ctx, &ask(label, q, &["Yes", "No"]), &extra)
            });
            let err = asked.err().unwrap_or_else(|| panic!("--routine {kind:?} is refused for {q}"));
            assert_eq!(err.code, ErrorCode::Usage);
            assert!(err.message.contains("naming") && err.message.contains("order (the order"), "{}", err.message);
        }
    }
    assert_eq!(open(&mut env), before, "nothing was asked");
    let critical = AskContext { critical: Some("it reaches a client".into()), routine: None, ..context(2) };
    let q = ask("outside", "Send the incident summary to the client?", &["Yes", "No"]);
    let waits = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &q, &critical));
    assert!(matches!(&waits, Asked::New(d) if d.state == DecisionState::Open), "marked critical, it waits");
}

/// Fresh critical asks labelled with a code-only kind: the word scan vetoes those it recognises. The ones it misses
/// are answered, but the kind is the asker's claim and the digest shows it to the owner.
#[test]
fn a_mislabelled_kind_is_vetoed_by_the_scan_or_shown_in_the_digest() {
    use ops::decide::critical_why;
    let design = AskContext { routine: Some("design".into()), ..Default::default() };
    let caught = [
        "Flush the Redis instance that backs sessions for all users?",
        "Store the webhook signing secret in the repo?",
        "Spin up a GPU instance at $3/hour?",
        "Kick the old intern's laptop key from the team?",
    ];
    for q in caught {
        assert!(critical_why(&ask("x", q, &["Yes", "No"]), &design).is_some(), "{q}");
    }
    let mut env = Env::new("decide-routine-claim");
    env.start_session("s1");
    critical_only(&mut env, true);
    let start = env.now();
    let missed = ask("x", "Transfer the repo to Kai's personal account?", &["Yes", "No"]);
    let extra = AskContext { routine: Some("design".into()), ..context(2) };
    let asked = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &missed, &extra));
    let Asked::Decided(d, _) = asked else { panic!("the scan has no word for it, so the claim stands") };
    let digest = env.db_read(|r| ops::decide::digest(r, start));
    assert_eq!(
        digest.iter().map(|a| (a.id.as_str(), a.kind.as_str())).collect::<Vec<_>>(),
        [(d.id.as_str(), "design")]
    );
}

fn other_ask() -> DecisionAsk {
    ask("the warm-up", "Warm the cache at start or lazily?", &["At start", "Lazily"])
}

/// Every risky phrasing is critical even when its asker calls it routine; everyday coding asks stay routine.
#[test]
fn risky_phrasings_are_critical_and_everyday_asks_stay_routine() {
    use ops::decide::critical_why;
    let routine = AskContext { routine: Some("design".into()), ..Default::default() };
    assert!(critical_why(&ask("names", "Call it cache or store?", &["cache", "store"]), &routine).is_none());
    let mut critical = vec![
        // Earlier probes.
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
    critical.extend([
        // Access and people.
        "Make Kai an admin?",
        "Give Kai write access to acme/app?",
        "Add the contractor as a collaborator on the repo?",
        "Give the new hire the maintainer role?",
        "Remove Bob from the org?",
        "Take Ana off the team?",
        "Hand repo ownership to Kai?",
        "Let the bot push to main?",
        // Credentials.
        "Revoke the old token?",
        "Commit the .env file?",
        "Rotate the signing key?",
        "Disable 2FA on the account?",
        "Share the vault password with Kai?",
        "Turn off SSO for everyone?",
        // Billing.
        "Cancel the subscription?",
        "Upgrade the plan to Team?",
        "Buy 5 more seats?",
        "Refund the last order?",
        "Raise the monthly budget for runners?",
        // Deleting.
        "Delete Kai's branch?",
        "Purge the old logs bucket?",
        "Drop the staging tables?",
        "Archive the repo?",
        "Nuke the old preview environments?",
        "Clear the production queue?",
        // Visibility.
        "Open the repo to the public?",
        "Make the repo private?",
        "Open-source the CLI?",
        "Publish the docs site?",
        "Post the changelog on the blog?",
        // Prod.
        "Roll back the prod release?",
        "Restart the live server?",
        "Bump the version and cut a release?",
        "Point DNS at the new load balancer?",
        "Turn off branch protection?",
        "Bypass the failing checks and merge?",
        // Data and legal.
        "Send the customer list to the agency?",
        "Export everyone's emails to a CSV?",
        "Change the license to GPL?",
        "Accept the new privacy terms?",
    ]);
    let missed: Vec<&str> =
        critical.iter().copied().filter(|q| critical_why(&ask("x", q, &["Yes", "No"]), &routine).is_none()).collect();
    assert!(missed.is_empty(), "critical asks the scan let through: {missed:?}");
    let routine_asks = [
        "Key the cache by item id or by label?",
        "Show the dropdown list of products sorted by name?",
        "Rename parse_payload to decode_body?",
        "Split the main loop into two functions?",
        "Show word counts in the footer?",
        "Raise the Postgres pool size to 20?",
        "Tag the test as slow?",
        "Keep live-reloading on in dev?",
        "Add a history view to the item page?",
        "Move the setup section of the docs?",
        "Remove the unused import?",
        "Force-unwrap the optional here?",
        "Inline the helper into the parser?",
        "Use a BTreeMap for the index?",
        "Name the flag --dry-run?",
        "Return early when the list is empty?",
        "Log the retry count at debug level?",
        "Make the method private?",
        "Cache the parsed config?",
        "Sort the rows by updated time?",
        "Rename the planner module?",
    ];
    let noisy: Vec<&str> =
        routine_asks.into_iter().filter(|q| critical_why(&ask("x", q, &["Yes", "No"]), &routine).is_some()).collect();
    assert!(noisy.is_empty(), "everyday asks made critical: {noisy:?}");
    let in_option = ask("x", "Which way?", &["Keep it", "Wipe it"]);
    assert!(critical_why(&in_option, &routine).is_some(), "an option names it");
    let does = AskContext { does: vec!["pushes to prod".into()], ..routine.clone() };
    assert!(critical_why(&ask("x", "Which way?", &["A", "B"]), &does).is_some(), "a --does names it");
    let unknown = AskContext { routine: Some("small".into()), ..Default::default() };
    assert!(critical_why(&ask("names", "Call it cache or store?", &["cache", "store"]), &unknown).is_some(), "no kind");
    let unsaid = AskContext::default();
    assert!(critical_why(&ask("names", "Call it cache or store?", &["cache", "store"]), &unsaid).is_some());
    let gate = DecisionAsk { gate_for: Some(GateFor::Release), ..ask("x", "Release?", &["Approve"]) };
    assert!(critical_why(&gate, &routine).is_some());
    let chore = DecisionAsk { kind: DecisionKind::Command, ..ask("x", "Run the login", &[]) };
    assert!(critical_why(&chore, &routine).is_some(), "a chore only the owner can do waits");
}
