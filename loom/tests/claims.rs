//! CER-585: a report that says the tests pass is checked against the test runs loom recorded; without a passing one
//! after the run's last edit it is "claimed, not proven" on the item's card. A commit that weakens tests shows too.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;

fn fact(env: &mut Env, run: &Run, kind: &str, outcome: Option<&str>) {
    let (rid, sid, kind, outcome) =
        (run.id.clone(), run.session_id.clone().unwrap(), kind.to_string(), outcome.map(str::to_string));
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        let mut e = NewEvent::new(&kind, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&rid))
            .subject("src/billing.rs");
        if let Some(o) = outcome {
            e = e.outcome(o);
        }
        e
    });
}

fn card_flags(env: &mut Env, id: &str) -> (Option<String>, Option<String>) {
    let id = id.to_string();
    env.db.read(|r| ops::claim_check::flags(r, &id)).unwrap()
}

#[test]
fn tests_pass_without_a_recorded_passing_run_is_claimed_not_proven() {
    let mut env = Env::new("claims-unproven");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    fact(&mut env, &run, ty::FILE_CHANGED, None);
    let report = "Done: totals fixed. All tests pass.\n\nOwner needed: None";
    let rid = run.id.clone();
    let recorded = env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, report));
    assert_eq!(recorded, vec!["All tests pass".to_string()], "the passing run came before the last edit");
    assert_eq!(card_flags(&mut env, &w).0.as_deref(), Some("All tests pass"), "the card says claimed, not proven");

    // A passing test run after the edit proves it: the flag clears, and a new claim is accepted.
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    assert_eq!(card_flags(&mut env, &w).0, None);
    let again = env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, report));
    assert!(again.is_empty(), "proven by the run after the edit");
}

#[test]
fn a_commit_that_weakens_tests_is_on_the_items_card() {
    let mut env = Env::new("claims-weakened");
    let w = env.work("Invoice totals");
    let diff = "+++ b/tests/totals.rs\n-    assert_eq!(total, 12);\n+#[ignore]\n";
    let findings = ops::claim_check::weakened_tests(diff);
    let wid = w.clone();
    env.as_(&human(), |tx, ctx| ops::claim_check::record_weakened(tx, ctx, Some(&wid), Some("abc1234"), &findings));
    assert_eq!(card_flags(&mut env, &w).1.as_deref(), Some("tests/totals.rs: 1 assertion(s) removed"));
}
