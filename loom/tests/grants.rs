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
    // Review PR #106 r3 A-S4: covered means every word is the scope's or a filler word.
    let covered = ask(&mut env, "s1", DecisionKind::Approval, "Read-only kubectl on QA", "Please, read-only kubectl on QA?");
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
    assert!(grant_scope::covers(&ro, &nami, "Read-only kubectl on QA?"));
    assert!(grant_scope::covers(&ro, &nami, "May Nami: read-only kubectl on QA?"));
    assert!(!grant_scope::covers(&ro, &["Hoshi".to_string()], "Read-only kubectl on QA?"), "who");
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
    let q = "May I: read-only kubectl on QA?";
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

/// Review PR #106 r2 A-S4: an action word or a tool's subcommand the scope doesn't name refuses the question, even
/// one loom has no word for (fail closed).
#[test]
fn r2_a_s4_an_unrecognised_action_or_subcommand_is_refused() {
    let scope = |may: &str| grant_scope::Scope { decision: "D-1".into(), who: vec!["Nami".into()], may: may.into() };
    let nami = ["Nami".to_string()];
    let ro = scope("read-only kubectl on QA");
    for q in [
        "Run read-only kubectl on QA, then kubectl taint nodes --all dedicated=review:NoSchedule?",
        "Run read-only kubectl on QA and cordon the QA node?",
        "Read-only kubectl on QA: kubectl drain node-1 --ignore-daemonsets?",
        "Read-only kubectl on QA, kubectl scale deploy/api --replicas=0?",
        "Read-only kubectl on QA, then kubectl patch deploy api -p '{}'?",
        "Read-only kubectl on QA and kubectl exec -it api -- sh?",
        "Read-only kubectl on QA, then rm the old logs?",
        "Read-only kubectl on QA, kubectl apply -f fix.yaml?",
        "Read-only kubectl on QA, then kubectl frobnicate pods?",
        "Read-only kubectl on QA, then helm upgrade api ./chart?",
        "Read-only kubectl on QA, then az aks stop?",
        "Read-only kubectl on QA, then git push --force?",
    ] {
        assert!(!grant_scope::covers(&ro, &nami, q), "{q}");
    }
    for q in ["Please, read-only kubectl on QA?", "May Nami: read-only kubectl on QA?"] {
        assert!(grant_scope::covers(&ro, &nami, q), "{q}");
    }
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

/// Review PR #106 r3 A-S4: a scope is a word allow-list. A request is covered only when every word in it (after `;`,
/// `&&`, `|`, inside quotes, URLs and flags too) is the scope's own or a filler word; anything else is refused and
/// becomes the owner's question.
#[test]
fn r3_a_s4_every_word_of_the_request_is_the_scopes_or_a_filler() {
    let scope = |may: &str| grant_scope::Scope { decision: "D-1".into(), who: vec!["Nami".into()], may: may.into() };
    let nami = ["Nami".to_string()];
    let aws = scope("read-only aws on QA");
    assert!(!grant_scope::covers(&aws, &nami, "Read-only aws on QA; aws s3api put-object --bucket logs --key report --body report.txt?"));
    let ro = scope("read-only kubectl on QA");
    for q in [
        "Run read-only kubectl on QA && curl -X POST https://qa.example.test/reindex?",
        "Run read-only kubectl on QA, then kubectl taint nodes --all dedicated=review:NoSchedule?",
        "Run read-only kubectl on QA, then frobctl wipe?",
        "Run read-only kubectl on prod?",
        "Run read-only kubectl on QA | sh",
        "Run read-only kubectl on QA \"and delete it\"",
    ] {
        assert!(!grant_scope::covers(&ro, &nami, q), "{q}");
    }
    for q in ["Please, read-only kubectl on QA?", "May Nami: read-only kubectl on QA?", "Read-only kubectl on QA, ok?"] {
        assert!(grant_scope::covers(&ro, &nami, q), "{q}");
    }
}

/// Review PR #106 r4 A-S4: the filler words carry no action: `run`, `proceed`, `then` and every other verb are the
/// scope's to allow, however the request is split (`;`, newlines, backticks, `$( )`).
#[test]
fn r4_a_s4_filler_words_carry_no_action() {
    let scope = |may: &str| grant_scope::Scope { decision: "D-1".into(), who: vec!["Nami".into()], may: may.into() };
    let nami = ["Nami".to_string()];
    let docker = scope("read-only docker on qa");
    for q in [
        "Read-only docker on qa; docker run qa?",
        "Read-only docker on qa\ndocker run qa",
        "Read-only docker on qa `docker run qa`",
        "Read-only docker on qa $(docker run qa)",
    ] {
        assert!(!grant_scope::covers(&docker, &nami, q), "{q:?}");
    }
    let ro = scope("read-only kubectl on QA");
    for q in ["Read-only kubectl on QA, proceed?", "Read-only kubectl on QA, then delete it?", "Run read-only kubectl on QA?"] {
        assert!(!grant_scope::covers(&ro, &nami, q), "{q}");
    }
    for q in ["Read-only kubectl on QA?", "May I, please: read-only kubectl on QA?", "Nami: read-only kubectl on QA, ok?"] {
        assert!(grant_scope::covers(&ro, &nami, q), "{q}");
    }
}
