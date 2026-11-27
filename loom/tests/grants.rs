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

    // Review PR #106 r5: another request on the scope's topic is not the one the owner answered: refused too.
    let near = ask(&mut env, "s1", DecisionKind::Approval, "Read-only kubectl on QA", "Please, read-only kubectl on QA?");
    let r = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer_with(tx, ctx, &near, "go", &how));
    assert_eq!(r.map(|_| ()).map_err(|e| e.exit), Err(3), "only the very request the owner answered");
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

/// Review PR #106 r1 A-S3: the owner's scoped answer travels to another question only where its scope covers that
/// question's asker: not by copying it to a twin (`--from`), not by a pop-up taking it as a re-ask.
#[test]
fn r1_a_s3_a_scoped_answer_is_not_copied_to_a_session_it_does_not_cover() {
    let mut env = Env::new("grants-twin");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Nami"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Hoshi"));
    let q = "May I: read-only kubectl on QA?";
    let granted = ask(&mut env, "s1", DecisionKind::Approval, "Read-only kubectl on QA", q);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &granted, "yes"));
    env.as_(&human(), |tx, ctx| grant_scope::set(tx, ctx, &granted, &["Nami".into()], "read-only kubectl on QA"));

    // Nami asking the very same request again takes the answer (review PR #106 r5: the same what and question).
    let mine = ask(&mut env, "s1", DecisionKind::Approval, "Read-only kubectl on QA", q);
    assert_eq!(mine, granted, "the same request by a session the scope names reuses the answer");
    // A pop-up from Hoshi asking the same is not answered from Nami's grant.
    let pop = ops::cockpit::Question { question: q.into(), header: None, options: vec![], multi: false };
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

/// Review PR #106 r2 S1: a re-ask is checked against the scope with its own words: the same question and options
/// under a header that asks for more is not answered from the scoped grant.
#[test]
fn r2_s1_the_incoming_header_is_checked_against_the_scope() {
    let mut env = Env::new("grants-header");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Nami"));
    let opts = vec![("Yes".to_string(), "go".to_string()), ("No".to_string(), "stop".to_string())];
    let pop = |header: &str| ops::cockpit::Question {
        question: "May I?".into(),
        header: Some(header.into()),
        options: opts.clone(),
        multi: false,
    };
    let first = env.as_(&session("s1"), |tx, ctx| ops::cockpit::ask(tx, ctx, &[pop("Read-only kubectl on QA")], Some("t1")));
    let Some(ops::cockpit::Asked::Opened { decision }) = first.first().cloned() else { panic!("{first:?}") };
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &decision, "Yes"));
    env.as_(&human(), |tx, ctx| grant_scope::set(tx, ctx, &decision, &["Nami".into()], "read-only kubectl on QA"));
    let same = env.as_(&session("s1"), |tx, ctx| ops::cockpit::ask(tx, ctx, &[pop("Read-only kubectl on QA")], Some("t3")));
    assert!(matches!(same.first(), Some(ops::cockpit::Asked::Answered { .. })), "the covered words take it: {same:?}");
    let again = env.as_(&session("s1"), |tx, ctx| ops::cockpit::ask(tx, ctx, &[pop("Delete namespace on QA")], Some("t2")));
    assert!(!matches!(again.first(), Some(ops::cockpit::Asked::Answered { .. })), "{again:?}");
}

/// Review PR #106 r5 A-S4: a scoped answer carries only to the very request the owner scoped (header and question,
/// compared after lower-casing, collapsing spaces and trimming end punctuation), for the sessions the scope names.
/// One word more, an added clause or another session is a new question for the owner.
#[test]
fn r5_a_s4_a_scoped_answer_carries_only_to_the_same_request() {
    let mut env = Env::new("grants-exact");
    env.start_session("s1");
    env.start_session("s2");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Nami"));
    env.as_(&session("s2"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "Hoshi"));
    let pop = |header: &str, question: &str| ops::cockpit::Question {
        question: question.into(),
        header: Some(header.into()),
        options: vec![("Yes".to_string(), "go".to_string()), ("No".to_string(), "stop".to_string())],
        multi: false,
    };
    let mut n = 0;
    let mut ask = |env: &mut Env, sid: &str, q: ops::cockpit::Question| {
        n += 1;
        let id = format!("t5-{n}");
        env.as_(&session(sid), |tx, ctx| ops::cockpit::ask(tx, ctx, std::slice::from_ref(&q), Some(&id)))
    };
    let answered = |a: &[ops::cockpit::Asked]| matches!(a.first(), Some(ops::cockpit::Asked::Answered { .. }));
    let scoped = |env: &mut Env, ask_out: Vec<ops::cockpit::Asked>, may: &str| {
        let Some(ops::cockpit::Asked::Opened { decision }) = ask_out.first().cloned() else { panic!("{ask_out:?}") };
        env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &decision, "Yes"));
        env.as_(&human(), |tx, ctx| grant_scope::set(tx, ctx, &decision, &["Nami".into()], may));
    };
    let first = ask(&mut env, "s1", pop("Read-only docker on qa", "May I?"));
    scoped(&mut env, first, "read-only docker on qa");
    // The same request by an allowed session first (a refused one opens a question of its own, which a later
    // repeat would join instead).
    let repeat = ask(&mut env, "s1", pop("  read-only DOCKER on qa ", "May I"));
    assert!(answered(&repeat), "the same request, normalised: {repeat:?}");
    for (h, q) in [
        ("Read-only docker on qa; yes > qa", "May I?"),
        ("Read-only docker on qa; docker run qa", "May I?"),
        ("Read-only docker on qa now", "May I?"),
    ] {
        let got = ask(&mut env, "s1", pop(h, q));
        assert!(!answered(&got), "{h} / {q}: {got:?}");
    }
    let other = ask(&mut env, "s2", pop("Read-only docker on qa", "May I?"));
    assert!(!answered(&other), "another session: {other:?}");

    let stage = ask(&mut env, "s1", pop("Read-only git on stage", "May I?"));
    scoped(&mut env, stage, "read-only git on stage");
    let got = ask(&mut env, "s1", pop("Read-only git on stage; stage it", "May I?"));
    assert!(!answered(&got), "{got:?}");
    let restart = ask(&mut env, "s1", pop("Restart qa once", "May I?"));
    scoped(&mut env, restart, "restart qa once");
    let got = ask(&mut env, "s1", pop("Restart qa once; restart qa", "May I?"));
    assert!(!answered(&got), "{got:?}");
}
