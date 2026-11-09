mod common;

use common::*;
use loom::domain::model::*;
use loom::domain::ops::cockpit::{Asked, Question};
use loom::domain::ops::{self, cockpit, rule, settings};
use loom::store::{EventQuery, Reader, Store};
use serde_json::json;

fn question(text: &str, opts: &[&str]) -> Question {
    Question {
        question: text.into(),
        header: Some("Disk".into()),
        options: opts.iter().map(|o| (o.to_string(), format!("{o}, explained"))).collect(),
        multi: false,
    }
}

fn read<T>(env: &mut Env, f: impl FnOnce(&dyn Reader, &ops::Ctx) -> loom::error::Result<T>) -> T {
    let (now, cfg) = (env.now(), env.cfg.clone());
    env.db.read(|r| f(r, &human().resolve(r, &cfg, now, Source::Cli)?)).unwrap()
}

fn ask(env: &mut Env, sid: &str, q: &Question, tool: &str) -> Asked {
    env.as_(&session(sid), |tx, ctx| cockpit::ask(tx, ctx, std::slice::from_ref(q), Some(tool))).remove(0)
}

#[test]
fn the_same_question_from_two_sessions_is_one_decision_and_its_answer_reaches_both() {
    let mut env = Env::new("cockpit-merge");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Free disk is 9 GB. Clean the Go cache?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    env.advance(2);
    let same = question("free disk is 9 GB -- clean the go cache", &["Leave it", "Clean it"]);
    assert_eq!(ask(&mut env, "s2", &same, "tu-2"), Asked::Joined { decision: decision.clone() });
    let d = read(&mut env, |r, _| ops::need_decision(r, &decision));
    assert_eq!(d.options, vec!["Clean it", "Leave it"]);
    assert_eq!(d.asked_by_session.as_deref(), Some("s1"));

    // The owner answers in s1's pop-up: recorded as the owner's, through the terminal, and s2 hears it.
    let response = json!({"questions": [{"question": q.question}], "answers": {q.question.clone(): "Clean it"}});
    let done = env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &response));
    assert_eq!(done, vec![decision.clone()]);
    let d = read(&mut env, |r, _| ops::need_decision(r, &decision));
    assert_eq!(d.answer.as_deref(), Some("Clean it"));
    assert_eq!(d.answered_by.as_deref(), Some(env.cfg.me.id.as_str()));
    assert_eq!(d.answer_from.as_ref().map(|f| f.via), Some(AnswerVia::Terminal));
    let s2 = read(&mut env, |r, _| r.events(&EventQuery { inbox_for: Some("s2".into()), ..Default::default() }));
    assert!(s2.iter().any(|e| e.kind == "decision.shared" && e.data["answer"] == "Clean it"), "{s2:?}");

    // A third session asking it inside the window gets the answer without a pop-up.
    env.start_session("s3");
    env.advance(1);
    match ask(&mut env, "s3", &q, "tu-3") {
        Asked::Answered { decision: d3, answer, .. } => {
            assert_eq!((d3, answer.as_str()), (decision.clone(), "Clean it"))
        }
        other => panic!("{other:?}"),
    }
    // Past the window it is a new question.
    env.advance(30);
    assert!(matches!(ask(&mut env, "s3", &q, "tu-4"), Asked::Opened { .. }));
}

#[test]
fn a_terminal_answer_only_answers_what_that_call_asked() {
    let mut env = Env::new("cockpit-forge");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Merge it?", &["Merge", "Wait"]);
    let Asked::Opened { decision } = ask(&mut env, "s1", &q, "tu-1") else { panic!() };
    let response = json!({"answers": {"Merge it?": "Merge"}});
    // Another session, or another call, can't answer it as the owner.
    assert!(env.as_(&session("s2"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &response)).is_empty());
    assert!(env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-9", &response)).is_empty());
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &decision)).state, DecisionState::Open);
    // A pop-up closed without an answer drops what it opened.
    env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &serde_json::Value::Null));
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &decision)).state, DecisionState::Dropped);
}

#[test]
fn a_rule_answers_the_questions_it_covers_and_says_so() {
    let mut env = Env::new("cockpit-rule");
    let seeded = rule::from_memory("- [Merge freely](a.md) — merge reviewed PRs myself\n");
    let seeded = env.as_(&human(), |tx, ctx| rule::add(tx, ctx, &seeded[0]));
    assert_eq!(
        seeded.status,
        RuleStatus::Proposed,
        "a seed from memory waits for the owner even when the owner runs it"
    );
    env.start_session("s1");
    let n = rule::NewRule {
        text: "Merge reviewed, green PRs without asking".into(),
        source: "they keep asking me before merging prs, you do not need to ask me again".into(),
        scope: "all".into(),
        when_words: vec!["merge".into()],
        answer: Some("merge".into()),
        gate: None,
        proposed: false,
    };
    // An agent's rule is only proposed: it answers nothing until the owner confirms it.
    let r = env.as_(&session("s1"), |tx, ctx| rule::add(tx, ctx, &n));
    assert_eq!(r.status, RuleStatus::Proposed);
    let q = question("CI is green and review passed. Merge app#526?", &["Merge now", "Hold"]);
    assert!(matches!(ask(&mut env, "s1", &q, "tu-1"), Asked::Opened { .. }));
    assert!(env.try_as(&session("s1"), Source::Cli, |tx, ctx| rule::confirm(tx, ctx, &r.id)).is_err());
    env.as_(&human(), |tx, ctx| rule::confirm(tx, ctx, &r.id));
    env.advance(20);
    let q2 = question("Review passed on the head. Merge cm#90?", &["Merge now", "Hold"]);
    match ask(&mut env, "s1", &q2, "tu-2") {
        Asked::Answered { decision, answer, by } => {
            assert_eq!(answer, "Merge now");
            assert_eq!(by, format!("rule {}", r.id));
            let d = read(&mut env, |r, _| ops::need_decision(r, &decision));
            assert_eq!(d.answer_from.as_ref().map(|f| f.via), Some(AnswerVia::Rule));
            assert_ne!(d.answered_by.as_deref(), Some(env.cfg.me.id.as_str()), "a rule never answers as the owner");
        }
        other => panic!("{other:?}"),
    }
    // A question without its words still reaches the owner.
    assert!(matches!(
        ask(&mut env, "s1", &question("Delete the QA DB?", &["Yes", "No"]), "tu-3"),
        Asked::Opened { .. }
    ));
    let dup = env.try_as(&human(), Source::Cli, |tx, ctx| rule::add(tx, ctx, &n));
    assert!(dup.is_err(), "the same rule twice is refused");
}

#[test]
fn the_owner_is_away_after_a_quiet_spell_or_by_saying_so() {
    let mut env = Env::new("cockpit-away");
    assert!(!read(&mut env, |r, ctx| cockpit::owner_away(r, ctx)), "no prompt seen yet: not away");
    let now = env.now();
    env.as_(&human(), |tx, _| cockpit::saw_owner_prompt(tx, now));
    env.advance(19);
    assert!(!read(&mut env, |r, ctx| cockpit::owner_away(r, ctx)));
    env.advance(2);
    assert!(read(&mut env, |r, ctx| cockpit::owner_away(r, ctx)));
    env.as_(&human(), |tx, ctx| settings::set(tx, ctx, "cockpit.away_after", Some("1h"), Some("I read slowly")));
    assert!(!read(&mut env, |r, ctx| cockpit::owner_away(r, ctx)), "a setting is in force at the next read");
    let until = env.now().plus(std::time::Duration::from_secs(3600));
    env.as_(&human(), |tx, ctx| cockpit::set_away(tx, ctx, Some(until)));
    assert!(read(&mut env, |r, ctx| cockpit::owner_away(r, ctx)));
    assert!(
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| cockpit::set_away(tx, ctx, None)).is_err(),
        "only the owner"
    );
    let s = read(&mut env, |r, ctx| settings::list(r, ctx.cfg));
    let away = s.iter().find(|x| x.key == "cockpit.away_after").unwrap();
    assert_eq!((away.value.as_str(), away.from.as_str(), away.why.as_deref()), ("1h", "set", Some("I read slowly")));
}

#[test]
fn a_gate_rule_passes_a_gate_only_when_nothing_fails_and_never_an_owner_check() {
    let mut env = Env::new("cockpit-gate-rule");
    let r = rule::NewRule {
        text: "loom PRs merge without my approval".into(),
        source: "again its your tool so decide".into(),
        scope: "repo:engineering".into(),
        gate: Some(GateFor::Merge),
        ..Default::default()
    };
    let r = env.as_(&human(), |tx, ctx| rule::add(tx, ctx, &r));
    let cfg = env.cfg.clone();
    assert!(read(&mut env, |rd, _| rule::passing_gate(rd, &cfg, GateFor::Merge, Some("engineering"))).is_some());
    assert!(read(&mut env, |rd, _| rule::passing_gate(rd, &cfg, GateFor::Merge, Some("app"))).is_none());
    env.as_(&human(), |tx, ctx| rule::retire(tx, ctx, &r.id, "the owner reviews loom again"));
    assert!(read(&mut env, |rd, _| rule::passing_gate(rd, &cfg, GateFor::Merge, Some("engineering"))).is_none());
}

mod delivery {
    use super::*;
    use loom::domain::ops::msg::{Kind, Post};
    use loom::domain::ops::{claim, msg, room, session};

    fn say(env: &mut Env, from: &str, to: &str, kind: Kind, text: &str) -> msg::Sent {
        let p = Post { kind, to: Some(to.into()), text: text.into(), ..Default::default() };
        env.as_(&common::session(from), |tx, ctx| msg::post(tx, ctx, &p))
    }

    fn unread(env: &mut Env, sid: &str) -> Vec<String> {
        let now = env.now();
        env.db.read(|r| msg::list(r, now, sid, false)).unwrap().into_iter().map(|m| m.text).collect()
    }

    #[test]
    fn mail_to_a_name_nobody_has_yet_waits_for_the_session_that_takes_it() {
        let mut env = Env::new("delivery-mailbox");
        env.start_session("s1");
        let sent = say(&mut env, "s1", "Hikari", Kind::Fyi, "the QA route moved to /v2");
        assert!(sent.recipients.is_empty());
        assert!(sent.note.as_deref().is_some_and(|n| n.contains("Hikari's mailbox")), "{:?}", sent.note);
        env.start_session("s2");
        assert!(unread(&mut env, "s2").is_empty());
        env.as_(&common::session("s2"), |tx, ctx| claim::name_session(tx, ctx, None, "hikari"));
        assert_eq!(unread(&mut env, "s2"), vec!["the QA route moved to /v2"]);
        // To the orchestrator role before anyone holds it: delivered when one claims it.
        say(&mut env, "s1", "orchestrator", Kind::Fyi, "train is ready");
        env.as_(&common::session("s2"), |tx, ctx| session::claim_orchestrator(tx, ctx, "s2"));
        assert!(unread(&mut env, "s2").contains(&"train is ready".to_string()));
    }

    #[test]
    fn a_resting_session_holds_broadcasts_and_wakes_for_direct_mail_and_new_work() {
        let mut env = Env::new("delivery-rest");
        env.start_session("s1");
        env.start_session("s2");
        env.as_(&common::session("s2"), |tx, ctx| claim::name_session(tx, ctx, None, "Sora"));
        assert!(
            env.try_as(&common::session("s2"), Source::Cli, |tx, ctx| session::rest(tx, ctx, "s2")).is_err(),
            "never by an agent"
        );
        env.as_(&human(), |tx, ctx| session::rest(tx, ctx, "s2"));
        say(&mut env, "s1", "all", Kind::Fyi, "landing v0.1.35 is on QA");
        assert!(unread(&mut env, "s2").is_empty(), "a broadcast doesn't reach a resting session");
        say(&mut env, "s1", "Sora", Kind::Request, "can you look at CER-9?");
        assert_eq!(unread(&mut env, "s2"), vec!["can you look at CER-9?"], "direct mail still arrives");
        assert!(env.db.read(|r| r.session("s2")).unwrap().unwrap().rest_since.is_some(), "and it keeps resting");
        let w = env.work("New work");
        env.as_(&human(), |tx, ctx| claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Explicit, Some("s2")));
        let s2 = env.db.read(|r| r.session("s2")).unwrap().unwrap();
        assert!(s2.rest_since.is_none(), "new work wakes it");
        assert!(unread(&mut env, "s2").contains(&"landing v0.1.35 is on QA".to_string()), "the held digest arrives");
    }

    #[test]
    fn an_ack_is_only_for_a_handoff_and_an_unanswered_ask_escalates_once() {
        let mut env = Env::new("delivery-escalate");
        env.start_session("s1");
        env.start_session("s2");
        env.as_(&common::session("s2"), |tx, ctx| claim::name_session(tx, ctx, None, "Yuki"));
        let fyi = say(&mut env, "s1", "Yuki", Kind::Fyi, "deployed");
        let acked = env.try_as(&common::session("s2"), Source::Cli, |tx, ctx| room::ack(tx, ctx, &fyi.id, None));
        assert!(acked.unwrap_err().message.contains("receipt"));
        let ask = say(&mut env, "s1", "Yuki", Kind::Request, "which head did QA run?");
        env.advance(10);
        assert_eq!(env.as_(&human(), |tx, ctx| room::escalate(tx, ctx)), 0, "not yet due");
        env.advance(25);
        assert_eq!(env.as_(&human(), |tx, ctx| room::escalate(tx, ctx)), 1);
        assert_eq!(env.as_(&human(), |tx, ctx| room::escalate(tx, ctx)), 0, "once");
        let now = env.now();
        let owner = env.db.read(|r| msg::for_owner(r, now)).unwrap();
        assert!(owner.iter().any(|m| m.text.contains(&ask.id)), "with no orchestrator it reaches the owner");
    }
}

#[test]
fn another_agents_answer_never_stands_in_for_the_owners() {
    let mut env = Env::new("cockpit-agent-answer");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Ship landing v0.1.36 to prod?", &["Ship it", "Hold"]);
    let Asked::Opened { decision } = ask(&mut env, "s1", &q, "tu-1") else { panic!() };
    env.as_(&session("s2"), |tx, ctx| ops::decide::answer(tx, ctx, &decision, "Ship it"));
    let qs = vec![q.clone()];
    let opened = vec![Asked::Opened { decision: decision.clone() }];
    assert!(read(&mut env, |r, _| cockpit::answers_for(r, &qs, &opened)).is_none(), "the pop-up still asks the owner");
    env.advance(1);
    assert!(
        matches!(ask(&mut env, "s1", &q, "tu-2"), Asked::Joined { .. } | Asked::Opened { .. }),
        "not answered for the owner"
    );
}

/// CER-273, on 2026-11-09's real copies: D-176/D-177/D-179/D-182 were one question in four wordings, D-178/D-180
/// one, D-194/D-195 one. A reworded copy with the same options joins the open decision; a different question
/// with the same options doesn't; one answer reaches every asker.
#[test]
fn a_reworded_copy_of_an_open_question_joins_it() {
    let mut env = Env::new("cockpit-reworded");
    for s in ["yuki", "sora", "hikari"] {
        env.start_session(s);
    }
    let rise = ["Never without a person (Recommended)", "Keep as recorded"];
    let d176 = question(
        "CER-212 round 4: today a rejected supplier rise ends as soon as the supplier quotes any different amount. So \
         reject .aa at $10.50, supplier quotes $10.60 once, back to $10.50, all inside the 7 days: $10.50 is judged \
         new and can be written automatically. Should a rejected or held price ever be written without a person?",
        &rise,
    );
    let Asked::Opened { decision } = ask(&mut env, "yuki", &d176, "tu-176") else { panic!("opened") };
    env.advance(6);
    let d177 = question(
        &format!(
            "{decision} (Yuki, CER-212 price-rise safety): today a rejected supplier price rise ends as soon as the \
             supplier quotes any different amount. Example: reject .aa at $10.50, supplier quotes $10.60 once, back \
             to $10.50 within the 7 days, so $10.50 counts as new and is written automatically."
        ),
        &rise,
    );
    assert_eq!(ask(&mut env, "sora", &d177, "tu-177"), Asked::Joined { decision: decision.clone() }, "it names it");
    env.advance(21);
    let d182 = question(
        "Supplier price rises (CER-212): if a person REJECTED a supplier's price rise for an ending, or the system \
         HELD it as suspicious, and within the next 7 days the supplier's price wobbles ($10.50 rejected, $10.60, \
         back to $10.50), should the new price be applied without a person?",
        &["Keep as recorded", "Never without a person (Recommended)"],
    );
    // Review round 2: D-176 says "round 4" and D-182 doesn't, and differing numbers make two questions, so the
    // fourth wording is its own decision now (the rule stays strict; a number is often the whole question).
    assert!(
        matches!(ask(&mut env, "sora", &d182, "tu-182"), Asked::Opened { .. }),
        "D-182 names numbers D-176 doesn't"
    );

    let customer = ["Yes, QA test customer (Recommended)", "No, I'll run them"];
    let other = question(
        "Should the release notes for the landing site mention the new pricing page?",
        &["Never without a person (Recommended)", "Keep as recorded"],
    );
    assert!(matches!(ask(&mut env, "hikari", &other, "tu-x"), Asked::Opened { .. }), "same options, another question");
    let d178 = question(
        "My QA proofs for CER-251/254/255/256 need a QA test customer login (the QA super admin has no organisation, \
         so checkout and TLD-rule pages refuse it). Yesterday's proofs used the QA E2E customer from the repo's \
         settings; may my agent use it?",
        &customer,
    );
    let Asked::Opened { decision: qa } = ask(&mut env, "sora", &d178, "tu-178") else { panic!("opened") };
    let d180 = question(
        &format!(
            "{qa} (Sora, CER-251/254/255/256), which also blocks my CER-252 proof: QA proofs need a QA test customer \
             login. The QA super admin has no organisation, so checkout and the TLD-rule pages refuse it."
        ),
        &customer,
    );
    assert_eq!(ask(&mut env, "hikari", &d180, "tu-180"), Asked::Joined { decision: qa.clone() });

    // One answer in Yuki's pop-up reaches Sora, who asked twice in other words.
    let response = json!({"questions": [{"question": d176.question}], "answers": {d176.question.clone(): "Never without a person (Recommended)"}});
    env.as_(&session("yuki"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-176", &response));
    let sora = read(&mut env, |r, _| r.events(&EventQuery { inbox_for: Some("sora".into()), ..Default::default() }));
    assert!(
        sora.iter().any(|e| e.kind == "decision.shared" && e.decision_id.as_deref() == Some(decision.as_str())),
        "{sora:?}"
    );
}

/// CER-273: the Stop check asks a session to present only the owner items it asked or joined, or whose askers are
/// all gone.
#[test]
fn a_session_presents_only_its_own_owner_items() {
    let mut env = Env::new("cockpit-present");
    for s in ["s1", "s2"] {
        env.start_session(s);
    }
    let Asked::Opened { decision: d1 } = ask(&mut env, "s1", &question("Clean the Go cache?", &["Yes", "No"]), "tu-1")
    else {
        panic!()
    };
    let Asked::Opened { decision: d2 } =
        ask(&mut env, "s2", &question("Ship landing v0.1.40 now?", &["Ship", "Wait"]), "tu-2")
    else {
        panic!()
    };
    let open = |env: &mut Env| read(env, |r, _| ops::decide::list(r, &Default::default()));
    let present = |env: &mut Env, s: &str| {
        let all = open(env);
        let now = env.now();
        let ids: Vec<String> =
            env.db.read(|r| cockpit::to_present(r, now, s, all)).unwrap().into_iter().map(|d| d.id).collect();
        ids
    };
    assert_eq!(present(&mut env, "s1"), std::slice::from_ref(&d1));
    assert_eq!(present(&mut env, "s2"), std::slice::from_ref(&d2));
    env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None));
    assert_eq!(present(&mut env, "s1"), [d1, d2], "an item whose asker is gone falls to whoever is here");
}

/// CER-273 review: alike wording about another item or environment is another question, and a near match never
/// reuses an answer; only the same question does.
#[test]
fn a_near_match_never_answers_and_other_items_or_environments_are_other_questions() {
    let mut env = Env::new("cockpit-near");
    for s in ["yuki", "sora"] {
        env.start_session(s);
    }
    let yes = ["Yes (Recommended)", "No"];
    let pairs = [
        ("Approve merge of CER-12?", "Approve merge of CER-13?"),
        ("Deploy the fix to QA now?", "Deploy the fix to prod now?"),
        ("Ship v1.2.3 of the agent?", "Ship v1.2.4 of the agent?"),
        ("Raise the limit from 4 to 6?", "Raise the limit from 4 to 8?"),
        ("Charge $5 for the add-on?", "Charge $9 for the add-on?"),
        ("Roll out the patch?", "Roll out the patch to staging?"),
        ("Approve the merge?", "Approve merge of CER-14?"),
    ];
    for (i, (a, b)) in pairs.iter().enumerate() {
        let Asked::Opened { .. } = ask(&mut env, "yuki", &question(a, &yes), &format!("tu-a{i}")) else {
            panic!("{a}")
        };
        env.advance(1);
        assert!(matches!(ask(&mut env, "sora", &question(b, &yes), &format!("tu-b{i}")), Asked::Opened { .. }), "{b}");
    }

    let first = question("Free disk is 9 GB on the laptop: clean the build caches now?", &yes);
    let Asked::Opened { decision } = ask(&mut env, "yuki", &first, "tu-disk") else { panic!("opened") };
    let response =
        json!({"questions": [{"question": first.question}], "answers": {first.question.clone(): "Yes (Recommended)"}});
    env.as_(&session("yuki"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-disk", &response));
    env.advance(1);
    let reworded = question("Free disk is 9 GB on this laptop: should the build caches be cleaned now?", &yes);
    match ask(&mut env, "sora", &reworded, "tu-disk-2") {
        Asked::Opened { decision: d } => assert_ne!(d, decision),
        other => panic!("a reworded copy of an answered question must reach the owner, got {other:?}"),
    }
    assert!(
        matches!(ask(&mut env, "sora", &first, "tu-disk-3"), Asked::Answered { .. }),
        "the same question inside the window reuses the answer"
    );
}
