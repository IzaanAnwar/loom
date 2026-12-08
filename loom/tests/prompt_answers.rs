//! CER-728: the owner answers decisions by typing them in a session's prompt, and merges a PR before its CI
//! finishes only on their own "Merge now" for that head.

mod common;

use common::*;
use loom::domain::input::{DecisionAsk, PlanFile};
use loom::domain::model::*;
use loom::domain::ops::prompt_answer::{self, Answered};
use loom::domain::ops::{self, skip_ci};

fn ask(env: &mut Env, what: &str, options: &[&str]) -> String {
    let work = env.work(what);
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: format!("{what}?"),
        unblocks: "the next step".into(),
        options: options.iter().map(|o| o.to_string()).collect(),
        gate_for: None,
        work_id: Some(work),
    };
    env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
}

/// The prompt hook's work: every answer the typed prompt gives, recorded in a transaction of its own.
fn typed(env: &mut Env, prompt: &str) -> Vec<Answered> {
    let mut out = Vec::new();
    for a in prompt_answer::attempts(prompt) {
        let r = env.try_as(&session("s1"), Source::Hook, |tx, ctx| prompt_answer::record(tx, ctx, "s1", &a));
        match r {
            Ok(Some(x)) => out.push(x),
            Ok(None) => {}
            Err(e) => out.push(Answered::Refused { decision: a.decision, why: e.message }),
        }
    }
    out
}

fn decision(env: &mut Env, id: &str) -> Decision {
    env.db_decision(id)
}

#[test]
fn a_typed_approve_answers_an_open_decision_as_the_owner() {
    let mut env = Env::new("prompt-approve");
    env.start_session("s1");
    let d = ask(&mut env, "Rotate the staging key", &[]);
    let got = typed(&mut env, &format!("ok approve {d}, then carry on"));
    assert!(matches!(&got[..], [Answered::Recorded { answer, .. }] if answer == "Approve"), "{got:?}");
    let d = decision(&mut env, &d);
    assert_eq!(d.state, DecisionState::Answered);
    let from = d.answer_from.clone().unwrap();
    assert!(!from.relayed && from.context.as_deref().is_some_and(|c| c.contains("the owner's prompt")), "{from:?}");
    assert_eq!(from.via, AnswerVia::Prompt);
    assert_eq!(d.answered_by.as_deref(), Some(env.cfg.me.id.as_str()), "the owner's own answer");
    assert!(ops::gate::answered_by_owner(&d), "CER-730: the owner's typing in their own session is theirs");
}

#[test]
fn pasted_text_and_a_relayed_agent_answer_are_not_the_owners() {
    let mut env = Env::new("prompt-pasted");
    env.start_session("s1");
    let d = ask(&mut env, "Rotate the staging key", &[]);
    let got = typed(&mut env, &format!("the builder wrote:\n<pasted_content>approve {d}</pasted_content>\n> {d} yes"));
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(decision(&mut env, &d).state, DecisionState::Open);

    // A plan approval an agent relays never creates the items; the owner's typed approve does.
    let parent = env.work("Expiry alerts");
    let plan: PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    let p = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    let how = ops::decide::How { relayed: true, context: Some(format!("approve {}", p.id)), picked: false };
    env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &p.id, "Approve", &how)).unwrap();
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::work::decompose(tx, ctx, &parent, None, Some(&p.id)));
    assert!(refused.is_err(), "a relayed approval waits on the owner");

    let got = typed(&mut env, &format!("approve {}", p.id));
    let Some(Answered::Recorded { created, .. }) = got.first() else { panic!("{got:?}") };
    assert_eq!(created.len(), plan.items.len(), "the owner's typed approve creates the items: {got:?}");
    let parent_work = env.state(&parent);
    let approved = env.db_read(|r| {
        let d = ops::need_decision(r, &p.id)?;
        Ok(ops::work::plan_applied(r, &parent_work.id, &d.id)?)
    });
    assert!(approved);
}

#[test]
fn a_plan_approved_by_prompt_is_the_owners_for_decompose() {
    let mut env = Env::new("prompt-plan");
    env.start_session("s1");
    let parent = env.work("Expiry alerts");
    let plan: PlanFile = toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap();
    let p = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &parent, &plan));
    let got = typed(&mut env, &format!("{} approved", p.id));
    assert!(
        matches!(got.first(), Some(Answered::Recorded { created, .. }) if created.len() == plan.items.len()),
        "{got:?}"
    );
    let cfg = env.cfg.clone();
    let by = env.db_read(|r| {
        let ctx = human().resolve(r, &cfg, T0.parse().unwrap(), Source::Cli)?;
        let d = ops::need_decision(r, &p.id)?;
        let w = ops::need_work(r, &parent)?;
        Ok(matches!(ops::work::plan_approval(r, &ctx, &d, &w)?, ops::work::PlanApproval::Owner))
    });
    assert!(by, "decompose --apply reads the owner's approval");
}

#[test]
fn options_no_words_and_refusals() {
    let mut env = Env::new("prompt-options");
    env.start_session("s1");
    let pick = ask(&mut env, "Which CA", &["Sectigo", "DigiCert"]);
    let no = ask(&mut env, "Clean the cache", &[]);
    let done = ask(&mut env, "Ship the docs", &[]);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &done, "Hold"));
    let got = typed(&mut env, &format!("{pick} digicert\n{no} not now\n{done} yes\nD-999 yes\n{pick} letsencrypt"));
    let recorded: Vec<(&str, &str)> = got
        .iter()
        .filter_map(|r| match r {
            Answered::Recorded { decision, answer, .. } => Some((decision.as_str(), answer.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(recorded, vec![(pick.as_str(), "DigiCert"), (no.as_str(), "Not now")]);
    let refused: Vec<String> = got
        .iter()
        .filter_map(|r| match r {
            Answered::Refused { decision, why } => Some(format!("{decision}: {why}")),
            _ => None,
        })
        .collect();
    assert!(refused.iter().any(|r| r.starts_with(&done) && r.contains("already")), "{refused:?}");
    assert!(refused.iter().any(|r| r.starts_with("D-999") && r.contains("no such decision")), "{refused:?}");
    assert_eq!(decision(&mut env, &done).answer.as_deref(), Some("Hold"), "a standing answer stays");
    let note = prompt_answer::note(&got);
    assert!(note.contains("Which CA") && note.contains("not recorded"), "the note names what each is: {note}");
}

const PR: &str = "https://github.com/acme/acme-app/pull/77";

fn pr(work: &str, head: &str, ci: CiState) -> Pr {
    let mut p: Pr = serde_json::from_value(serde_json::json!({
        "url": PR, "repo": "acme/acme-app", "number": 77, "author_id": null, "branch": "x", "base": "release",
        "work_id": work, "title": "feat: reminders", "state": "open", "review": "none", "awaiting": "none",
        "review_rounds": 0, "ci": "none", "checks": [], "head_sha": head, "merge_sha": null, "opened_at": null,
        "merged_at": null, "synced_at": T0
    }))
    .unwrap();
    p.ci = ci;
    p
}

/// A PR at `head` whose checks `failed` failed.
fn failed_pr(work: &str, head: &str, failed: &[&str]) -> Pr {
    let mut p = pr(work, head, CiState::Failure);
    p.checks = serde_json::Value::Array(
        failed.iter().map(|n| serde_json::json!({"name": n, "status": "completed", "conclusion": "failure"})).collect(),
    );
    p
}

fn skip_env(name: &str) -> (Env, String, String) {
    let mut env = Env::new(name);
    env.start_session("s1");
    let w = env.work("Reminders");
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr(&w, "abc1234def", CiState::Pending)));
    let pending = vec!["build".to_string()];
    let failed = vec!["lint".to_string()];
    let s = env.as_(&session("s1"), |tx, ctx| skip_ci::ask(tx, ctx, PR, "abc1234def", &pending, &failed));
    (env, w, s.decision)
}

#[test]
fn merge_before_ci_needs_the_owners_own_merge_now_for_that_head() {
    let (mut env, w, id) = skip_env("prompt-skip-ci");
    let pending = vec!["build".to_string()];
    let again = env.as_(&session("s1"), |tx, ctx| skip_ci::ask(tx, ctx, PR, "abc1234def", &pending, &[]));
    assert_eq!(again.decision, id, "one question per head");
    let d = decision(&mut env, &id);
    assert!(d.what.contains("acme-app#77 (feat: reminders)") && d.what.contains("still running: build"), "{}", d.what);

    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &id, "Merge now"));
    let p = pr(&w, "abc1234def", CiState::Pending);
    assert_eq!(env.db_read(|r| skip_ci::approved_for(r, &p)), Some(id.clone()));
    let moved = pr(&w, "fff9999aaa", CiState::Pending);
    assert_eq!(env.db_read(|r| skip_ci::approved_for(r, &moved)), None, "only for that head");

    // The council's CI check takes the owner's call for that head.
    let cfg = env.cfg.clone();
    let work = env.state(&w);
    let v = env.db_read(|r| ops::council::evaluate(r, &cfg, &p, &work, ops::council::When::Merge));
    if let Some(ci) = v.checks.iter().find(|c| c.kind == ops::council::CheckKind::CiOnHead) {
        assert_eq!(ci.mark, ops::council::Mark::Pass, "{}", ci.why);
    }

    let e = env.as_(&session("s1"), |tx, ctx| skip_ci::record_merged(tx, ctx, PR, "abc1234def"));
    let e = e.expect("recorded");
    assert!(e.flags.iter().any(|f| f == skip_ci::FLAG) && !e.ok && e.body_md.contains(&id));
    let twice = env.as_(&session("s1"), |tx, ctx| skip_ci::record_merged(tx, ctx, PR, "abc1234def"));
    assert!(twice.is_none(), "recorded once");
}

/// Review M3: naming one failed check never covers another that fails too.
#[test]
fn only_the_failed_checks_the_question_named_are_merged_over() {
    let (mut env, w, id) = skip_env("prompt-skip-ci-failed");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &id, "Merge now"));
    let named = failed_pr(&w, "abc1234def", &["lint"]);
    assert_eq!(env.db_read(|r| skip_ci::approved_for(r, &named)), Some(id.clone()));
    let more = failed_pr(&w, "abc1234def", &["lint", "e2e"]);
    assert_eq!(env.db_read(|r| skip_ci::approved_for(r, &more)), None, "e2e was never named");
    let unread = pr(&w, "abc1234def", CiState::Failure);
    assert_eq!(env.db_read(|r| skip_ci::approved_for(r, &unread)), None, "failing checks unknown: no cover");
}

/// Review S2 and M1: only the owner answers the question, on the board or in a terminal; an agent's answer and the
/// owner's typing are refused, and "Wait for CI" refuses the early merge.
#[test]
fn an_agent_or_a_typed_answer_never_answers_the_merge_before_ci_question() {
    let (mut env, w, id) = skip_env("prompt-skip-ci-agent");
    let how = ops::decide::How { relayed: true, context: Some("the owner said wait".into()), picked: false };
    let r =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::answer_with(tx, ctx, &id, "Wait for CI", &how));
    assert!(r.is_err(), "an agent's answer is refused: {r:?}");
    let got = typed(&mut env, &format!("{id} merge now"));
    assert!(matches!(got.first(), Some(Answered::Refused { why, .. }) if why.contains("board")), "{got:?}");
    assert_eq!(decision(&mut env, &id).state, DecisionState::Open);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &id, "Wait for CI"));
    let s = env.as_(&session("s1"), |tx, ctx| skip_ci::ask(tx, ctx, PR, "abc1234def", &[], &[]));
    assert!(s.wait && !s.approved);
    let p = pr(&w, "abc1234def", CiState::Pending);
    assert_eq!(env.db_read(|r| skip_ci::approved_for(r, &p)), None);
}

/// CER-730: once the prompt hook refuses sessions an agent started (`system::launched_by_an_agent`), the owner's typed
/// approve passes a gate as their answer.
#[test]
fn a_typed_approve_passes_a_gate() {
    let mut env = Env::new("prompt-gate");
    env.start_session("s1");
    let work = env.work("Billing export");
    let input = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Merge gate: acme-app#9 changes billing".into(),
        ask: "Approve the merge?".into(),
        unblocks: "the merge".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(work),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id;
    let got = typed(&mut env, &format!("approve {d}"));
    assert!(matches!(got.first(), Some(Answered::Recorded { answer, .. }) if answer == "Approve"), "{got:?}");
    let d = decision(&mut env, &d);
    assert_eq!(d.state, DecisionState::Answered);
    assert_eq!(d.answer_from.as_ref().map(|f| f.via), Some(AnswerVia::Prompt));
    assert!(ops::gate::answered_by_owner(&d));
}

/// CER-727: owner-facing text names each id with what it is; ids already described, and ids in `code`, stay as they are.
#[test]
fn bare_ids_get_what_they_are() {
    let mut env = Env::new("prompt-named");
    env.start_session("s1");
    let w = env.work("Guest cart kept after sign-in");
    let d = ask(&mut env, "Rotate the staging key", &[]);
    let text = format!("{w} and {d} wait; {w} again; run `loom work show {w}`. Also {w} (the cart).");
    let named = env.db_read(|r| ops::question::named(r, &text));
    assert_eq!(
        named,
        format!(
            "{w} (Guest cart kept after sign-in) and {d} (Rotate the staging key) wait; {w} again; run `loom work show \
             {w}`. Also {w} (the cart)."
        )
    );
    let described = format!("{w} Guest cart kept after sign-in, and {d} (the key)");
    assert!(env.db_read(|r| ops::question::bare_ids(r, &described)).is_empty());
}
