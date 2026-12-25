//! The owner's unlock window: one proof lets ordinary owner acts through in every process until it ends, a critical
//! act asks every time, and loom logs each dialog it shows. One test in its own binary: the proof state is per process.
//! Not on plain Linux: polkit can't show an act's words, so loom refuses every act there before any window counts.
#![cfg(not(target_os = "linux"))]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use loom::domain::ops::proven::Proven;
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
    /// An agent's command that needs the owner's yes in a dialog: a gate approval, a look.
    Confirmed(Act, &'static str),
    /// An agent's relayed config change, which may pass on the window when every key is harmless.
    Relayed(&'static [&'static str], &'static str),
}

/// A realistic day: 15 owner commands, four of them critical (who merges twice, a secret, a grant).
fn day() -> Vec<Step> {
    use Step::*;
    vec![
        Plain,
        Terminal(Act::Ordinary, "answer the done gate D-2 for acme/app#5"),
        Confirmed(Act::Ordinary, "approve the done gate D-3 for acme/app#6 at 1a2b3c4"),
        Plain,
        Terminal(Act::Ordinary, "change loom's owner config: capacity.builders = 4"),
        Terminal(Act::Merge, "Let agents merge ready PRs in acme/app"),
        Plain,
        Plain,
        Confirmed(Act::Ordinary, "It looks good: acme/app#7 may merge once its checks pass"),
        Confirmed(Act::Merge, "Let main (session 01AB) merge acme/app#8 when its checks pass"),
        Terminal(Act::Secret, "put the secret DEPLOY_KEY in loom's vault"),
        Plain,
        Relayed(&["today.utc_offset_minutes"], "change loom's owner config: today.utc_offset_minutes = 60"),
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
            Step::Confirmed(act, words) => owner::prove_fresh(act, words).unwrap(),
            Step::Relayed(keys, words) => {
                owner::prove_relayed_keys(keys, words).unwrap();
            }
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

    // With no window every command asks; with 8h the first ordinary act, the dialogs and the critical acts do.
    let before = run_day(Duration::ZERO, start);
    let after = run_day(Duration::from_secs(8 * 3600), start);
    println!("owner-proof dialogs over a day of 15 owner commands: no window {before}, 8h window {after}");
    assert_eq!((before, after), (15, 7));

    // Each dialog is logged for the `owner.proof` record; the ordinary one says what it unlocks.
    let logged = owner::take_proofs();
    let dialogs: Vec<_> = logged.iter().filter(|p| p.asked).collect();
    assert_eq!(dialogs.len(), 15 + 7);
    let opened = dialogs.iter().rev().find(|p| !p.critical).unwrap();
    assert!(opened.words.ends_with("(and unlock everyday owner acts on this Mac for 8h)"), "{}", opened.words);
    assert!(opened.unlocked_until.is_some());
    assert!(logged.iter().any(|p| !p.asked && p.unlocked_until.is_some()), "a pass on the window is logged");

    // With the window closed, a critical act's yes doesn't open it.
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
    testing::set_boot(10_000);
    testing::new_process();
    owner::prove().unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 6, "a restart ends the window");

    // The window never stands in for the terminal: a process without one is refused before any dialog.
    testing::set_terminal(false);
    testing::new_process();
    assert!(owner::prove().is_err());
    assert!(owner::prove_act(Act::Ordinary, "answer the merge gate D-2").is_err());
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 6);
    // On the open window a harmless relayed config change passes; a handover still asks, since it decides who merges.
    let today = "change loom's owner config: today.utc_offset_minutes = 60";
    assert_eq!(owner::prove_relayed_keys(&["today.utc_offset_minutes"], today).unwrap(), owner::Pass::Window);
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 6);
    let handover = "Let main (session 01AB) merge acme/app#10 when its checks pass";
    assert!(!Proven::handover(handover.into()).unwrap().on_window());
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 7);
    owner::prove_fresh(Act::Ordinary, "approve the done gate D-3").unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 8);
    owner::prove_relayed(Act::Grant, "give agents full access for 12h").unwrap();
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 9);
    // One owner proof never lets an agent widen who merges: that asks every time.
    let widen = Act::of_key("merge.agent_repos");
    assert_eq!(
        owner::prove_relayed(widen, "Let agents merge ready PRs in acme/app, other/pay").unwrap(),
        owner::Pass::Shown
    );
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 10);
    // Nor change which files the checks look at.
    let paths = "change loom's owner config: domain.schema.paths = []";
    assert_eq!(owner::prove_relayed_keys(&["domain.schema.paths"], paths).unwrap(), owner::Pass::Shown);
    assert_eq!(DIALOGS.load(Ordering::SeqCst), 11);
    // Only display keys pass on the window: every other relayed key asks.
    let others = ["review.high.model", "store.path", "gh.owner", "qa.e2e.app.workflow", "capacity.builders"];
    for (n, key) in others.into_iter().enumerate() {
        let words = format!("change loom's owner config: {key}");
        assert_eq!(owner::prove_relayed_keys(&[key], &words).unwrap(), owner::Pass::Shown, "{key}");
        assert_eq!(DIALOGS.load(Ordering::SeqCst), 12 + n);
    }
}
