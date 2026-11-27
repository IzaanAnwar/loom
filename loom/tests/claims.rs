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

/// Review PR #106 r1 A-S9: deleting a whole test file deletes its assertions: flagged too.
#[test]
fn r1_a_s9_deleting_a_test_file_is_flagged() {
    let diff = "diff --git a/tests/a.rs b/tests/a.rs\ndeleted file mode 100644\n--- a/tests/a.rs\n+++ /dev/null\n\
                @@ -1,3 +0,0 @@\n-#[test]\n-fn t() {\n-    assert_eq!(1, 1);\n";
    assert_eq!(ops::claim_check::weakened_tests(diff), vec!["tests/a.rs: 2 assertion(s) removed".to_string()]);
    // A deleted non-test file next to it is not read, and a later file's state starts fresh.
    let two = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ /dev/null\n-    assert!(x);\n\
               diff --git a/tests/b.rs b/tests/b.rs\n--- a/tests/b.rs\n+++ b/tests/b.rs\n+    assert!(y);\n";
    assert!(ops::claim_check::weakened_tests(two).is_empty());
}

/// Review PR #106 r1 A-S10: a failing run of the same tests after a pass means they don't pass now.
#[test]
fn r1_a_s10_a_later_failing_run_undoes_an_earlier_pass() {
    let mut env = Env::new("claims-later-fail");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    fact(&mut env, &run, ty::FILE_CHANGED, None);
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    fact(&mut env, &run, ty::TEST_RAN, Some("fail"));
    let rid = run.id.clone();
    let report = "Done. All tests pass.";
    let recorded = env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, report));
    assert_eq!(recorded, vec!["All tests pass".to_string()], "the newest run failed");
    assert_eq!(card_flags(&mut env, &w).0.as_deref(), Some("All tests pass"));
    fact(&mut env, &run, ty::TEST_RAN, Some("ok"));
    assert_eq!(card_flags(&mut env, &w).0, None, "passing again proves it");
}

/// A command's test run on the run, with its command as the subject.
fn ran(env: &mut Env, run: &Run, cmd: &str, ok: bool) {
    let (rid, sid, cmd) = (run.id.clone(), run.session_id.clone().unwrap(), cmd.to_string());
    env.emit(&session(&sid), Source::Hook, move |ctx| {
        NewEvent::new(ty::TEST_RAN, &ctx.actor.id, Source::Hook)
            .session(Some(&sid))
            .run(Some(&rid))
            .subject(cmd)
            .outcome(if ok { "ok" } else { "fail" })
    });
}

/// Review PR #106 r2 A-S10: the card's flag and the report check read the same results since the last edit: a
/// failing `cargo test` before the claim isn't hidden by a later run of another command.
#[test]
fn r2_a_s10_the_card_and_the_report_check_agree() {
    let mut env = Env::new("claims-agree");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    let run = env.builder("s1", &w).unwrap();
    fact(&mut env, &run, ty::FILE_CHANGED, None);
    ran(&mut env, &run, "cargo test", true);
    ran(&mut env, &run, "cargo test", false);
    let rid = run.id.clone();
    let recorded =
        env.as_(&session("s1"), |tx, ctx| ops::claim_check::check_report(tx, ctx, &rid, "Done. All tests pass."));
    assert_eq!(recorded.len(), 1);
    ran(&mut env, &run, "cargo test --lib", true);
    let proven = env.db.read(|r| ops::claim_check::tests_proven(r, &rid)).unwrap();
    assert!(!proven, "cargo test still fails");
    assert_eq!(card_flags(&mut env, &w).0.as_deref(), Some("All tests pass"), "the card agrees");
    ran(&mut env, &run, "cargo test", true);
    assert_eq!(card_flags(&mut env, &w).0, None);
}

fn commit_on(env: &mut Env, work: &str, sha: &str) {
    let (w, sha) = (work.to_string(), sha.to_string());
    env.emit(&human(), Source::Hook, move |ctx| {
        NewEvent::new(ty::GIT_COMMIT, &ctx.actor.id, Source::Hook).work(Some(&w)).subject(sha).outcome("ok")
    });
}

/// Review PR #106 r1 A-S11, r2 S2/S3/S4: a weakening names its commit and clears only on a passing review of a
/// later commit on the item: not a failing review, not one of the weakening commit itself (a revision loom never saw
/// committed is refused as evidence).
#[test]
fn r1_a_s11_a_weakening_clears_only_on_a_passing_review_of_a_later_commit() {
    use loom::domain::input::EvidenceAdd;
    let mut env = Env::new("claims-weakened-clears");
    env.start_session("s1");
    let w = env.work("Invoice totals");
    commit_on(&mut env, &w, "abc1234");
    let weak = ops::claim_check::weakened_tests("+++ b/tests/totals.rs\n-    assert_eq!(total, 12);\n");
    let wid = w.clone();
    env.as_(&human(), |tx, ctx| ops::claim_check::record_weakened(tx, ctx, Some(&wid), Some("abc1234"), &weak));
    assert!(card_flags(&mut env, &w).1.is_some());
    let review = |ok: bool, rev: &str| EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(rev.into()),
        reference: None,
        body_md: "two reviewers".into(),
        ok,
        flags: vec![],
    };
    let same_head = review(true, "abc1234");
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &same_head));
    assert!(card_flags(&mut env, &w).1.is_some(), "a review of the weakening commit itself clears nothing");
    commit_on(&mut env, &w, "def5678");
    let failed = review(false, "def5678");
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &failed));
    assert!(card_flags(&mut env, &w).1.is_some(), "a failing review clears nothing");
    let passed = review(true, "def5678");
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &passed));
    assert_eq!(card_flags(&mut env, &w).1, None, "a passing review of a later commit clears it");
}
