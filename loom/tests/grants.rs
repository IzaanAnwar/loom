//! CER-588: an owner answer can say who may do what; a relay citing it is checked against that scope instead of
//! trusted, and loom proposes standing rules from approvals the owner always gives.

mod common;

use common::*;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::{self, grant_scope};

fn ask(env: &mut Env, sid: &str, kind: DecisionKind, what: &str, q: &str) -> String {
    let input = DecisionAsk {
        kind,
        what: what.into(),
        ask: q.into(),
        unblocks: "the work".into(),
        options: vec![],
        gate_for: None,
        work_id: None,
    };
    env.as_(&session(sid), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
}

#[test]
fn a_relay_citing_an_answer_whose_scope_does_not_cover_the_question_is_refused_with_the_scope() {
    let mut env = Env::new("grants-scope");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Nami"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Hoshi"));
    let granted = ask(
        &mut env,
        "s1",
        DecisionKind::Approval,
        "Read-only access for Nami",
        "May Nami run read-only kubectl on QA?",
    );
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &granted, "yes"));
    env.as_(&human(), |tx, ctx| grant_scope::set(tx, ctx, &granted, &["Nami".into()], "read-only kubectl on QA"));

    let other = ask(&mut env, "s2", DecisionKind::Approval, "Restart the QA pods", "Restart the QA pods with kubectl?");
    let how = ops::decide::How { relayed: true, context: Some(format!("the owner said go in {granted}")) };
    let err = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer_with(tx, ctx, &other, "go", &how))
        .unwrap_err();
    assert_eq!(err.exit, 3);
    assert!(err.message.contains("lets Nami do \"read-only kubectl on QA\""), "the scope is shown: {}", err.message);
    assert_eq!(env.db_decision(&other).state, DecisionState::Open);

    // A question the scope covers takes the relay.
    let covered = ask(&mut env, "s1", DecisionKind::Approval, "Pods on QA", "Run read-only kubectl get pods on QA?");
    let r = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer_with(tx, ctx, &covered, "go", &how));
    assert!(r.is_ok(), "{r:?}");
}

#[test]
fn approvals_the_owner_always_gives_are_proposed_as_a_standing_rule() {
    let mut env = Env::new("grants-suggest");
    env.start_session("s1");
    for n in 0..5 {
        let d = ask(
            &mut env,
            "s1",
            DecisionKind::Approval,
            &format!("Merge gate acme-app #{n} copy change {n}"),
            &format!("Merge copy change number {n}?"),
        );
        env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "Approve"));
    }
    let refused = ask(&mut env, "s1", DecisionKind::Approval, "Prod restart of billing", "Restart billing in prod?");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &refused, "No"));
    let found = env.db_read(|r| grant_scope::proposals(r, 5));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].pattern, "merge gate acme");
    assert_eq!(found[0].times, 5);
}

/// Review PR #106 r1 A-S4: a scope covers a question only when every action and environment the question names is
/// one the scope names (fail closed); naming the scope's words is not enough.
#[test]
fn r1_a_s4_a_scope_refuses_a_question_that_asks_for_more() {
    let scope = |may: &str| grant_scope::Scope { decision: "D-1".into(), who: vec!["Nami".into()], may: may.into() };
    let nami = ["Nami".to_string()];
    let ro = scope("read-only kubectl on QA");
    for q in [
        "Run read-only kubectl on QA and delete the production namespace?",
        "Run read-only kubectl on prod?",
        "Restart the pods with kubectl on QA, read-only first?",
        "Run read-only kubectl on QA, then deploy acme-app?",
        "Read-only kubectl on QA and staging?",
    ] {
        assert!(!grant_scope::covers(&ro, &nami, q), "{q}");
    }
    assert!(grant_scope::covers(&ro, &nami, "Run read-only kubectl get pods on QA?"));
    assert!(grant_scope::covers(&ro, &nami, "May Nami run read-only kubectl on QA?"));
    assert!(!grant_scope::covers(&ro, &["Hoshi".to_string()], "Run read-only kubectl get pods on QA?"), "who");
    let deploy = scope("deploy acme-app to staging");
    assert!(grant_scope::covers(&deploy, &nami, "Deploy acme-app to staging?"));
    assert!(!grant_scope::covers(&deploy, &nami, "Deploy acme-app to staging and production?"));
    assert!(!grant_scope::covers(&deploy, &nami, "Deploy acme-app to staging and drop the old table?"));
    // A scope that names no environment covers no question that names one.
    assert!(!grant_scope::covers(&scope("restart acme-app"), &nami, "Restart acme-app in prod?"));
}

/// Review PR #106 r1 A-S3: the owner's scoped answer travels to another question only where its scope covers that
/// question's asker: not by copying it to a twin (`--from`), not by a pop-up taking it as a re-ask.
#[test]
fn r1_a_s3_a_scoped_answer_is_not_copied_to_a_session_it_does_not_cover() {
    let mut env = Env::new("grants-twin");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Nami"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Hoshi"));
    let q = "May I run read-only kubectl on QA?";
    let granted = ask(&mut env, "s1", DecisionKind::Approval, "Read-only kubectl on QA", q);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &granted, "yes"));
    env.as_(&human(), |tx, ctx| grant_scope::set(tx, ctx, &granted, &["Nami".into()], "read-only kubectl on QA"));

    // A pop-up from Hoshi asking the same is not answered from Nami's grant.
    let pop = ops::cockpit::Question { question: q.into(), header: None, options: vec![], multi: false };
    // Nami's own pop-up takes it.
    let mine = env.as_(&session("s1"), |tx, ctx| ops::cockpit::ask(tx, ctx, std::slice::from_ref(&pop), Some("toolu_y")));
    assert!(matches!(mine.first(), Some(ops::cockpit::Asked::Answered { .. })), "{mine:?}");
    let asked = env.as_(&session("s2"), |tx, ctx| ops::cockpit::ask(tx, ctx, std::slice::from_ref(&pop), Some("toolu_x")));
    let Some(ops::cockpit::Asked::Opened { decision: twin }) = asked.first().cloned() else {
        panic!("Hoshi's pop-up is a new question for the owner, not Nami's scoped answer: {asked:?}")
    };

    // Hoshi's own twin question can't copy it either.
    let how = ops::decide::How::default();
    let copied = env.try_as(&session("s2"), Source::Cli, |tx, ctx| ops::decide::answer_from_twin(tx, ctx, &twin, &granted, &how));
    let err = copied.expect_err("a scoped answer is not copied to a session it does not cover");
    assert!(err.message.contains("Nami"), "the scope is named: {}", err.message);
    assert_eq!(env.db_decision(&twin).state, DecisionState::Open);

}
