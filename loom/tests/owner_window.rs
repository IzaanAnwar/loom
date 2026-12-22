//! The owner's unlock window: one proof lets ordinary owner acts through in every process until it ends, a critical
//! act asks every time, and loom logs each dialog it shows. One test in its own binary: the proof state is per process.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use loom::owner::{self, Act, Mode, testing, window};

static DIALOGS: AtomicUsize = AtomicUsize::new(0);
const HOUR: i64 = 3_600_000;
const ACCOUNT: &str = "/tmp/owner-window/loom.db#owner-unlock";

fn yes(_: &str) -> bool {
    DIALOGS.fetch_add(1, Ordering::SeqCst);
    true
}

/// One owner command in its own process, as the owner's day has them.
enum Step {
    /// `Ctx::prove_owner`: a card move, `sync jira`, the roadmap, a rule, capacity, a session rest.
    Plain,
    /// The owner's own terminal act with loom's words: a gate answer, a config key, who merges.
    Terminal(Act, &'static str),
    /// An agent's command the owner said yes to in chat: a gate, a look, a handover, a setting.
    Relayed(Act, &'static str),
}

/// A realistic day: 15 owner commands, two of them critical (a secret, a grant).
fn day() -> Vec<Step> {
    use Step::*;
    vec![
        Plain,
        Terminal(Act::Ordinary, "answer the merge gate D-2 for acme/app#5"),
        Relayed(Act::Ordinary, "approve the merge gate D-3 for acme/app#6 at 1a2b3c4"),
        Plain,
        Terminal(Act::Ordinary, "change loom's owner config: capacity.builders = 4"),
        Relayed(Act::Ordinary, "Let agents merge ready PRs in acme/app"),
        Plain,
        Plain,
        Relayed(Act::Ordinary, "Look at acme/app#7 before it merges"),
        Relayed(Act::Ordinary, "Let main (session 01AB) merge acme/app#8 when its checks pass"),
        Terminal(Act::Secret, "put the secret DEPLOY_KEY in loom's vault"),
        Plain,
        Relayed(Act::Ordinary, "approve the merge gate D-9 for acme/app#9 at 5d6e7f8"),
        Terminal(Act::Grant, "give agents full access for 12h"),
        Plain,
    ]
}

/// Runs the day with one proof unlocking ordinary acts for `unlock_for`: the dialogs it showed.
fn run_day(unlock_for: Duration, start: i64) -> usize {
    window::configure(ACCOUNT.into(), unlock_for);
    window::close();
    DIALOGS.store(0, Ordering::SeqCst);
    for (i, step) in day().into_iter().enumerate() {
        testing::new_process();
        testing::set_now(start + i as i64 * 20 * 60_000);
        match step {
            Step::Plain => owner::prove().unwrap(),
            Step::Terminal(act, words) => owner::prove_act(act, words).unwrap(),
            Step::Relayed(act, words) => owner::prove_fresh(act, words).unwrap(),
        }
    }
    DIALOGS.load(Ordering::SeqCst)
}

/// One proof unlocks ordinary acts for the window; critical acts ask every time.
#[test]
fn one_proof_unlocks_ordinary_acts_and_critical_acts_always_ask() {
    owner::set_mode(Mode::Required);
    testing::fake(yes);
    testing::set_terminal(true);
    let start = 1_800_000_000_000;

    // Before: each process asks once (an unlock of 0 is the old behaviour) and every act with words asks again.
    let before = run_day(Duration::ZERO, start);
    // After: the day's first ordinary act asks and unlocks 8h; only the two critical acts ask again.
    let after = run_day(Duration::from_secs(8 * 3600), start);
    println!("owner-proof dialogs over a day of 15 owner commands: before {before}, after {after}");
    assert_eq!((before, after), (15, 3));

    // Each dialog is logged for the `owner.proof` record; the ordinary one says what it unlocks.
    let logged = owner::take_proofs();
    let dialogs: Vec<_> = logged.iter().filter(|p| p.asked).collect();
    assert_eq!(dialogs.len(), 15 + 3);
    let opened = dialogs.iter().rev().find(|p| !p.critical).unwrap();
    assert!(opened.words.ends_with("(and unlock everyday owner acts on this Mac for 8h)"), "{}", opened.words);
    assert!(opened.unlocked_until.is_some());
    assert!(logged.iter().any(|p| !p.asked && p.unlocked_until.is_some()), "a pass on the window is logged");

    // A critical act asks even with the window open, and its yes doesn't open the window.
    window::close();
    testing::new_process();
    DIALOGS.store(0, Ordering::SeqCst);
    owner::prove_fresh(Act::Prod, "approve the prod gate D-20").unwrap();
    assert_eq!(owner::unlocked_until(), None, "a critical yes unlocks nothing else");
    testing::new_process();
    owner::prove().unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 2);

    // `loom owner lock` ends it early: the next ordinary act asks again.
    assert!(owner::lock());
    testing::new_process();
    owner::prove().unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 3);

    // It ends after `owner.unlock_for`.
    testing::set_now(start + 30 * HOUR);
    testing::new_process();
    owner::prove().unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 4);

    // A record loom didn't write by the rules doesn't hold: one ending past `owner.unlock_for`, or from another boot.
    let now = start + 40 * HOUR;
    testing::set_now(now);
    testing::plant(ACCOUNT, &format!("v1;until={};boot=1", now + 1000 * HOUR));
    testing::new_process();
    owner::prove().unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 5, "a far-off end is ignored");
    testing::set_boot(2);
    testing::new_process();
    owner::prove().unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 6, "a restart ends the window");

    // The window never stands in for the terminal: a process without one is refused before any dialog.
    testing::set_terminal(false);
    testing::new_process();
    assert!(owner::prove().is_err());
    assert!(owner::prove_act(Act::Ordinary, "answer the merge gate D-2").is_err());
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 6);
    // An agent's relayed ordinary act goes through on it (the owner is unlocked); a critical one asks.
    owner::prove_fresh(Act::Ordinary, "approve the merge gate D-3").unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 6);
    owner::prove_fresh(Act::Grant, "give agents full access for 12h").unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 7);
}
