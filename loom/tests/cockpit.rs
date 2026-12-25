mod common;

use common::*;
use loom::domain::input::DecisionAsk;
use loom::domain::model::*;
use loom::domain::ops::cockpit::{Asked, Question};
use loom::domain::ops::reask::{self, NewAsk};
use loom::domain::ops::{self, cockpit, rule, settings};
use loom::store::{Reader, Store};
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

/// The same words with other options to pick from are another question: it is asked.
#[test]
fn the_same_words_with_other_options_are_asked() {
    let mut env = Env::new("cockpit-other-options");
    env.start_session("s1");
    env.start_session("s2");
    let words = "Free disk is 9 GB. What should happen to the Go cache?";
    let first = ask(&mut env, "s1", &question(words, &["Clean it", "Leave it"]), "tu-1");
    let Asked::Opened { decision, .. } = first else { panic!("opened") };
    match ask(&mut env, "s2", &question(words, &["Move it to the big disk", "Halve its limit"]), "tu-2") {
        Asked::Opened { decision: d, .. } => assert_ne!(d, decision),
        other => panic!("{other:?}"),
    }
}

/// Another session asking the same open question is refused (nothing new is created) and waits on it;
/// the owner's answer reaches it as a room message, and the same question asked later takes that answer.
#[test]
fn the_same_question_from_another_session_is_refused_and_its_answer_reaches_it() {
    let mut env = Env::new("cockpit-merge");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Free disk is 9 GB. Clean the Go cache?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    env.advance(2);
    let same = question("free disk is 9 GB -- clean the go cache", &["Leave it", "Clean it"]);
    match ask(&mut env, "s2", &same, "tu-2") {
        Asked::Refused { decision: d, reason, .. } => {
            assert_eq!(d, decision);
            assert!(reason.contains(&format!("loom decide wait {decision}")), "{reason}");
            assert!(reason.contains(&format!("loom decide reword {decision}")), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    let all = read(&mut env, |r, _| ops::decide::list(r, &Default::default()));
    assert_eq!(all.len(), 1, "nothing new");
    // The asker's own pop-up showing it again joins it.
    assert_eq!(ask(&mut env, "s1", &q, "tu-1b"), Asked::Joined { decision: decision.clone() });

    // The owner answers in s1's pop-up: recorded as the owner's, through the terminal, and s2 hears it as a message.
    let response = json!({"questions": [{"question": q.question}], "answers": {q.question.clone(): "Clean it"}});
    let done = env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &response));
    assert_eq!(done, vec![decision.clone()]);
    let d = read(&mut env, |r, _| ops::need_decision(r, &decision));
    assert_eq!(d.answer.as_deref(), Some("Clean it"));
    assert_eq!(d.answer_from.as_ref().map(|f| f.via), Some(AnswerVia::Terminal));
    let now = env.now();
    let mail = env.db.read(|r| ops::msg::list(r, now, "s2", false)).unwrap();
    assert!(mail.iter().any(|m| m.text.contains(&decision) && m.text.contains("Clean it")), "{mail:?}");
    assert!(env.db.read(|r| ops::msg::list(r, now, "s1", false)).unwrap().is_empty(), "the asker hears in its inbox");

    // A third session asking it within the recent window gets the answer without a pop-up.
    env.start_session("s3");
    env.advance(60);
    match ask(&mut env, "s3", &q, "tu-3") {
        Asked::Answered { decision: d3, answer, .. } => {
            assert_eq!((d3, answer.as_str()), (decision.clone(), "Clean it"))
        }
        other => panic!("{other:?}"),
    }
    // Past the window it is a new question.
    env.advance(25 * 60);
    assert!(matches!(ask(&mut env, "s3", &q, "tu-4"), Asked::Opened { .. }));
}

#[test]
fn a_terminal_answer_only_answers_what_that_call_asked() {
    let mut env = Env::new("cockpit-forge");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Merge it?", &["Merge", "Wait"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!() };
    let response = json!({"answers": {"Merge it?": "Merge"}});
    // Another session, or another call, can't answer it as the owner.
    assert!(env.as_(&session("s2"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &response)).is_empty());
    assert!(env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-9", &response)).is_empty());
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &decision)).state, DecisionState::Open);
    // A pop-up closed without an answer drops what it opened.
    env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &serde_json::Value::Null));
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &decision)).state, DecisionState::Dropped);
}

/// D-622's recorded answer was the owner's question back ("what is item 469?"). A question back leaves the
/// decision open, from the pop-up or from `decide answer`.
#[test]
fn a_question_back_is_never_recorded_as_the_answer() {
    let mut env = Env::new("cockpit-question-back");
    env.start_session("s1");
    let q = question("Tag prod now with ITEM-426 and ITEM-469?", &["Tag now", "Wait"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!() };
    let response = json!({"answers": {q.question.clone(): "what is item 469?"}});
    let done = env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &response));
    assert!(done.is_empty(), "{done:?}");
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &decision)).state, DecisionState::Open);
    let now = env.now();
    let told = env.db.read(|r| ops::msg::list(r, now, "s1", false)).unwrap();
    assert!(told.iter().any(|m| m.text.contains("asked back") && m.text.contains(&decision)), "the asker is told: {told:?}");
    let how = ops::decide::How::default();
    let typed = env.as_(&human(), |tx, ctx| ops::decide::answer_with(tx, ctx, &decision, "which tag?", &how));
    assert_eq!(typed.unwrap_err().code, loom::error::ErrorCode::Refused);
    let real = env.as_(&human(), |tx, ctx| {
        ops::decide::answer(tx, ctx, &decision, "Tag now, it is ready. Any objection?")
    });
    assert_eq!(real.answer.as_deref(), Some("Tag now, it is ready. Any objection?"), "a choice, then a question");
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
        say(&mut env, "s1", "Sora", Kind::Request, "can you look at ITEM-9?");
        assert_eq!(unread(&mut env, "s2"), vec!["can you look at ITEM-9?"], "direct mail still arrives");
        assert!(env.db.read(|r| r.session("s2")).unwrap().unwrap().rest_since.is_some(), "and it keeps resting");
        let w = env.work("New work");
        env.as_(&human(), |tx, ctx| claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Explicit, Some("s2")));
        let s2 = env.db.read(|r| r.session("s2")).unwrap().unwrap();
        assert!(s2.rest_since.is_none(), "new work wakes it");
        assert!(unread(&mut env, "s2").contains(&"landing v0.1.35 is on QA".to_string()), "the held digest arrives");
    }

    /// An unanswered ask is sent again once past its reply-by (waking the recipient through its inbox),
    /// then escalates once, and Home and Now name who isn't answering.
    #[test]
    fn an_ack_is_only_for_a_handoff_and_an_unanswered_ask_is_chased_then_escalates_once() {
        let mut env = Env::new("delivery-escalate");
        env.start_session("s1");
        env.start_session("s2");
        env.as_(&common::session("s2"), |tx, ctx| claim::name_session(tx, ctx, None, "Yuki"));
        let fyi = say(&mut env, "s1", "Yuki", Kind::Fyi, "deployed");
        let acked = env.try_as(&common::session("s2"), Source::Cli, |tx, ctx| room::ack(tx, ctx, &fyi.id, None));
        assert!(acked.unwrap_err().message.contains("receipt"));
        let ask = say(&mut env, "s1", "Yuki", Kind::Request, "which head did QA run?");
        // The asker stays live (its module polls), or nobody waits on the reply.
        let chase = |env: &mut Env| {
            env.as_(&common::session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
            env.as_(&human(), |tx, ctx| room::chase(tx, ctx))
        };
        env.advance(9);
        assert_eq!(chase(&mut env), room::Chased::default(), "not yet due");
        env.advance(2);
        assert_eq!(chase(&mut env).resent, 1);
        let inbox = env.as_(&common::session("s2"), |tx, ctx| ops::inbox::list(tx, ctx, "s2"));
        let chased: Vec<_> = inbox.iter().filter(|i| i.kind == "msg.chased").collect();
        assert_eq!(chased.len(), 1, "{inbox:?}");
        assert!(chased[0].text.contains(&ask.id) && chased[0].text.contains("loom room reply"), "{}", chased[0].text);
        assert_eq!(chase(&mut env), room::Chased::default(), "sent again once");
        env.advance(8);
        assert_eq!(chase(&mut env).escalated, 0, "escalates only escalate_after past the chase");
        env.advance(2);
        assert_eq!(chase(&mut env).escalated, 1);
        assert_eq!(chase(&mut env), room::Chased::default(), "once");
        let now = env.now();
        let owner = env.db.read(|r| msg::for_owner(r, now)).unwrap();
        assert!(
            owner.iter().any(|m| m.text.contains(&ask.id)),
            "with no supervisor or orchestrator it reaches the owner"
        );
        let shown = read(&mut env, |r, ctx| ops::cockpit::now(r, ctx)).reach.not_answering;
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!((shown[0].name.as_str(), shown[0].request.as_str()), ("Yuki", ask.id.as_str()));
        assert!(!shown[0].why.is_empty());
        say_reply(&mut env, "s2", &ask.id);
        assert!(read(&mut env, |r, ctx| ops::home::home(r, ctx)).reach.not_answering.is_empty(), "answered");
    }

    /// After a long sleep one sweep sends the ask again; the escalation still waits
    /// `escalate_after` from that resend, not from the original reply-by.
    #[test]
    fn after_a_sleep_the_escalation_waits_from_the_chase() {
        let mut env = Env::new("delivery-sleep");
        env.start_session("s1");
        env.start_session("s2");
        env.as_(&common::session("s2"), |tx, ctx| claim::name_session(tx, ctx, None, "Yuki"));
        say(&mut env, "s1", "Yuki", Kind::Request, "which head did QA run?");
        let chase = |env: &mut Env| {
            env.as_(&common::session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
            env.as_(&human(), |tx, ctx| room::chase(tx, ctx))
        };
        env.advance(60);
        assert_eq!(chase(&mut env).resent, 1);
        env.advance(1);
        assert_eq!(chase(&mut env).escalated, 0, "a minute after the resend is too soon");
        env.advance(9);
        assert_eq!(chase(&mut env).escalated, 1);
    }

    fn say_reply(env: &mut Env, from: &str, to: &str) {
        let p = Post { kind: Kind::Fyi, reply_to: Some(to.into()), text: "abc123".into(), ..Default::default() };
        env.as_(&common::session(from), |tx, ctx| msg::post(tx, ctx, &p));
    }
}

#[test]
fn another_agents_answer_never_stands_in_for_the_owners() {
    let mut env = Env::new("cockpit-agent-answer");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Ship landing v0.1.36 to prod?", &["Ship it", "Hold"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!() };
    let how = ops::decide::How { relayed: false, context: None, head: None };
    let refused = env
        .try_as(&session("s2"), Source::Cli, |tx, ctx| ops::decide::answer_with(tx, ctx, &decision, "Ship it", &how));
    assert!(refused.is_err(), "a session doesn't answer another session's question");
    let how = ops::decide::How { relayed: true, context: Some("the owner said so in s2".into()), head: None };
    env.as_(&session("s2"), |tx, ctx| ops::decide::answer_with(tx, ctx, &decision, "Ship it", &how)).unwrap();
    let qs = vec![q.clone()];
    let opened = vec![Asked::Opened { decision: decision.clone(), note: None }];
    assert!(read(&mut env, |r, _| cockpit::answers_for(r, &qs, &opened)).is_none(), "the pop-up still asks the owner");
    env.advance(1);
    assert!(
        matches!(ask(&mut env, "s1", &q, "tu-2"), Asked::Refused { .. }),
        "not answered for the owner: a relayed answer is shown, not taken"
    );
}

/// LOOM-273, on 2026-11-09's real copies: D-176/D-177/D-179/D-182 were one question in four wordings, D-178/D-180
/// one, D-194/D-195 one. A copy from another session is refused naming the open decision; a different
/// question with the same options isn't; one answer reaches every session that waited.
#[test]
fn a_reworded_copy_of_an_open_question_is_refused_naming_it() {
    let mut env = Env::new("cockpit-reworded");
    for s in ["yuki", "sora", "hikari"] {
        env.start_session(s);
    }
    let rise = ["Never without a person (Recommended)", "Keep as recorded"];
    let d176 = question(
        "ITEM-212 round 4: today a rejected supplier rise ends as soon as the supplier quotes any different amount. So \
         reject .aa at $10.50, supplier quotes $10.60 once, back to $10.50, all inside the 7 days: $10.50 is judged \
         new and can be written automatically. Should a rejected or held price ever be written without a person?",
        &rise,
    );
    let Asked::Opened { decision, .. } = ask(&mut env, "yuki", &d176, "tu-176") else { panic!("opened") };
    env.advance(6);
    let d177 = question(
        &format!(
            "{decision} (Yuki, ITEM-212 price-rise safety): today a rejected supplier price rise ends as soon as the \
             supplier quotes any different amount. Example: reject .aa at $10.50, supplier quotes $10.60 once, back \
             to $10.50 within the 7 days, so $10.50 counts as new and is written automatically."
        ),
        &rise,
    );
    assert!(
        matches!(ask(&mut env, "sora", &d177, "tu-177"), Asked::Refused { decision: d, .. } if d == decision),
        "it names it"
    );
    env.advance(21);
    let d182 = question(
        "Supplier price rises (ITEM-212): if a person REJECTED a supplier's price rise for an ending, or the system \
         HELD it as suspicious, and within the next 7 days the supplier's price wobbles ($10.50 rejected, $10.60, \
         back to $10.50), should the new price be applied without a person?",
        &["Keep as recorded", "Never without a person (Recommended)"],
    );
    // D-182 names the same item with the same options, so it is the same need though it drops "round 4".
    assert!(
        matches!(ask(&mut env, "sora", &d182, "tu-182"), Asked::Refused { decision: d, .. } if d == decision),
        "the same item and options"
    );

    let customer = ["Yes, QA test customer (Recommended)", "No, I'll run them"];
    let other = question(
        "Should the release notes for the landing site mention the new pricing page?",
        &["Never without a person (Recommended)", "Keep as recorded"],
    );
    assert!(matches!(ask(&mut env, "hikari", &other, "tu-x"), Asked::Opened { .. }), "same options, another question");
    let d178 = question(
        "My QA proofs for ITEM-251/254/255/256 need a QA test customer login (the QA super admin has no organisation, \
         so checkout and TLD-rule pages refuse it). Yesterday's proofs used the QA E2E customer from the repo's \
         settings; may my agent use it?",
        &customer,
    );
    let Asked::Opened { decision: qa, .. } = ask(&mut env, "sora", &d178, "tu-178") else { panic!("opened") };
    let d180 = question(
        &format!(
            "{qa} (Sora, ITEM-251/254/255/256), which also blocks my ITEM-252 proof: QA proofs need a QA test customer \
             login. The QA super admin has no organisation, so checkout and the TLD-rule pages refuse it."
        ),
        &customer,
    );
    // Naming a decision in other words is a new question linked to it, not a refusal.
    match ask(&mut env, "hikari", &d180, "tu-180") {
        Asked::Opened { decision: d, note: Some(note) } => assert!(d != qa && note.contains(&qa), "{note}"),
        other => panic!("linked to {qa}: {other:?}"),
    }

    // One answer in Yuki's pop-up reaches Sora, who was refused twice and waits, as a message.
    let response = json!({"questions": [{"question": d176.question}], "answers": {d176.question.clone(): "Never without a person (Recommended)"}});
    env.as_(&session("yuki"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-176", &response));
    let now = env.now();
    let sora = env.db.read(|r| ops::msg::list(r, now, "sora", false)).unwrap();
    assert!(sora.iter().any(|m| m.text.starts_with(&format!("{decision} is answered"))), "{sora:?}");
}

/// The Stop check asks a session to present only the owner items it asked or joined; one whose
/// askers are all gone goes to the orchestrator only.
#[test]
fn a_session_presents_only_its_own_owner_items() {
    let mut env = Env::new("cockpit-present");
    for s in ["s1", "s2"] {
        env.start_session(s);
    }
    let Asked::Opened { decision: d1, .. } = ask(&mut env, "s1", &question("Clean the Go cache?", &["Yes", "No"]), "tu-1")
    else {
        panic!()
    };
    let Asked::Opened { decision: d2, .. } =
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
    env.start_session("s3");
    env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None));
    assert!(present(&mut env, "s3").is_empty(), "another session's question never");
    env.as_(&session("s3"), |tx, ctx| ops::session::claim_orchestrator(tx, ctx, "s3"));
    assert_eq!(present(&mut env, "s3"), std::slice::from_ref(&d2), "one whose asker is gone: the orchestrator alone");
    assert_eq!(present(&mut env, "s1"), std::slice::from_ref(&d1));
}

/// LOOM-273 review (the F1 pairs): alike wording about another item or environment is another question, and a near
/// match never reuses an answer; only the same question does (it is refused, showing the answer).
#[test]
fn a_near_match_never_answers_and_other_items_or_environments_are_other_questions() {
    let mut env = Env::new("cockpit-near");
    for s in ["yuki", "sora"] {
        env.start_session(s);
    }
    let yes = ["Yes (Recommended)", "No"];
    let pairs = [
        ("Approve merge of ITEM-12?", "Approve merge of ITEM-13?"),
        ("Deploy the fix to QA now?", "Deploy the fix to prod now?"),
        ("Ship v1.2.3 of the agent?", "Ship v1.2.4 of the agent?"),
        ("Raise the limit from 4 to 6?", "Raise the limit from 4 to 8?"),
        ("Charge $5 for the add-on?", "Charge $9 for the add-on?"),
        ("Roll out the patch?", "Roll out the patch to staging?"),
        ("Approve the merge?", "Approve merge of ITEM-14?"),
    ];
    for (i, (a, b)) in pairs.iter().enumerate() {
        let got = ask(&mut env, "yuki", &question(a, &yes), &format!("tu-a{i}"));
        assert!(matches!(got, Asked::Opened { .. }), "{a}: {got:?}");
        env.advance(1);
        assert!(matches!(ask(&mut env, "sora", &question(b, &yes), &format!("tu-b{i}")), Asked::Opened { .. }), "{b}");
    }

    let first = question("Free disk is 9 GB on the laptop: clean the build caches now?", &yes);
    let Asked::Opened { decision, .. } = ask(&mut env, "yuki", &first, "tu-disk") else { panic!("opened") };
    let response =
        json!({"questions": [{"question": first.question}], "answers": {first.question.clone(): "Yes (Recommended)"}});
    env.as_(&session("yuki"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-disk", &response));
    env.advance(1);
    let reworded = question("Free disk is 9 GB on this laptop: should the build caches be cleaned now?", &yes);
    // Only alike, it is asked, linked to the answered one, whose answer it is shown, not given.
    match ask(&mut env, "sora", &reworded, "tu-disk-2") {
        Asked::Opened { decision: d, note: Some(note) } => {
            assert_ne!(d, decision);
            assert!(note.contains(&decision) && note.contains("Yes (Recommended)"), "{note}");
        }
        other => panic!("a reworded copy of an answered question is linked to it, got {other:?}"),
    }
    assert!(
        matches!(ask(&mut env, "sora", &first, "tu-disk-3"), Asked::Answered { .. }),
        "the same question inside the window reuses the answer"
    );
}

/// LOOM-306, on 2026-11-09's real copies (ids, names and times as they were; company names neutral): replayed in
/// order with the owner's answers at their times, the questions that were different still open. LOOM-851 (D-1644):
/// a copy that names or only looks like an earlier decision is asked and linked to it (`~`); only a true repeat, the
/// same question or the same item with the same options, is refused (`->`).
#[test]
fn todays_copies_are_linked_and_different_questions_still_open() {
    use loom::domain::input::DecisionAsk;
    use loom::domain::ops::reask::{self, NewAsk};

    #[derive(serde::Deserialize)]
    struct Rec {
        id: String,
        kind: DecisionKind,
        gate: Option<GateFor>,
        session: Option<String>,
        asker: String,
        work: Option<String>,
        what: String,
        ask: String,
        unblocks: String,
        options: Vec<String>,
        descriptions: Vec<String>,
        pop_up: bool,
        opened_at: String,
        answered_at: Option<String>,
        answer: Option<String>,
    }
    let recs: Vec<Rec> = serde_json::from_str(include_str!("../fixtures/cockpit/copies-2026-11-09.json")).unwrap();
    // The first of each need, the questions that were different, and the one follow-up this rule lets through.
    let first = ["D-163", "D-181", "D-205", "D-220", "D-228", "D-229", "D-232", "D-249", "D-250"];
    // D-243 is a follow-up; D-183 names gate D-181 but cites another item (ITEM-264 against the gate's ITEM-263), and
    // a scope conflict always wins over a name.
    // D-225 and D-253 ask D-220's and D-250's questions with every option in other words ("After current
    // prod steps" for "Go now", "Just api + acme.com" for "Without subdomains"). Two questions whose answers are not
    // alike are two questions to loom now: the reported distinct pairs scored 61 to 83 on their words, above these
    // copies' own scores, so words alone can't tell them apart and blocking distinct questions cost every session
    // turns. Both are asked; D-225's own copy D-226 is refused against it.
    let let_through = ["D-243", "D-183", "D-225", "D-253"];

    let mut env = Env::new("cockpit-replay");
    for _ in 0..10 {
        env.work("an item");
    }
    let mut sessions: Vec<&str> = recs.iter().filter_map(|r| r.session.as_deref()).collect();
    sessions.sort();
    sessions.dedup();
    for s in &sessions {
        env.start_session(s);
        env.as_(&session(s), |tx, ctx| ops::claim::name_session(tx, ctx, None, s));
    }
    let t0: loom::clock::Ts = recs[0].opened_at.parse().unwrap();
    let base = env.now();
    let at = |t: &str| {
        base.plus(std::time::Duration::from_secs(t.parse::<loom::clock::Ts>().unwrap().secs_since(t0) as u64))
    };
    let mut steps: Vec<(loom::clock::Ts, bool, usize)> = Vec::new();
    for (i, r) in recs.iter().enumerate() {
        steps.push((at(&r.opened_at), false, i));
        if let Some(a) = &r.answered_at {
            steps.push((at(a), true, i));
        }
    }
    steps.sort_by_key(|(t, answer, i)| (*t, *answer, *i));
    let mut ids: std::collections::BTreeMap<String, String> = Default::default();
    let mut outcome: Vec<String> = Vec::new();
    for (t, answering, i) in steps {
        let r = &recs[i];
        let now = env.now();
        if t > now {
            env.clock.advance(std::time::Duration::from_secs(t.secs_since(now) as u64));
        }
        let who = match (&r.session, r.asker.starts_with("service:")) {
            (Some(s), _) => session(s),
            (None, _) => loom::cli::app::Caller { actor_id: Some(r.asker.clone()), ..Default::default() },
        };
        if answering {
            if let (Some(id), Some(a)) = (ids.get(&r.id), &r.answer) {
                let d = read(&mut env, |rd, _| ops::need_decision(rd, id));
                if d.state == DecisionState::Open {
                    // The owner's words as recorded; one that is a question back stays open, as loom keeps it.
                    let _ = env.try_as(&human(), Source::Cli, |tx, ctx| ops::decide::answer(tx, ctx, id, a));
                }
            }
            continue;
        }
        // The texts name the real ids; the replay's decisions get new ones, so each named id is mapped.
        let local = |t: &str| {
            let mut t = t.to_string();
            for (real, mine) in &ids {
                t = t.replace(&format!("{real}/"), &format!("{mine}/")).replace(real.as_str(), mine);
            }
            t
        };
        let (what, text) = (local(&r.what), local(&r.ask));
        if first.contains(&r.id.as_str()) || let_through.contains(&r.id.as_str()) {
            let new = NewAsk {
                question: text.clone(),
                text: format!("{what}\n{text}"),
                options: r.options.clone(),
                work: r.work.clone(),
                distinct_from: vec![],
                follows: vec![],
            };
            let found = env.try_as(&who, Source::Hook, |tx, ctx| reask::find(&*tx, ctx, &new)).unwrap();
            assert!(
                found.is_none(),
                "{} is its own question, matched {:?}",
                r.id,
                found.map(|m| (m.decision.id, m.how))
            );
            let input = DecisionAsk {
                kind: r.kind,
                what,
                ask: text,
                unblocks: r.unblocks.clone(),
                options: r.options.clone(),
                // Merges ask nobody now: that day's merge gate replays as a release gate, still a gate.
                gate_for: r.gate.map(|g| if g == GateFor::Merge { GateFor::Release } else { g }),
                work_id: r.work.clone(),
            };
            let extra = json!({"via": if r.pop_up { "ask_tool" } else { "cli" }, "descriptions": r.descriptions});
            let d = env.as_(&who, |tx, ctx| ops::decide::ask_with(tx, ctx, &input, extra));
            ids.insert(r.id.clone(), d.id);
            continue;
        }
        let new = NewAsk {
            question: text.clone(),
            text: format!("{what}\n{text}"),
            options: r.options.clone(),
            work: r.work.clone(),
            distinct_from: vec![],
            follows: vec![],
        };
        let verdict = env
            .try_as(&who, Source::Hook, |tx, ctx| {
                Ok(match reask::find(&*tx, ctx, &new)? {
                    Some(m) => match cockpit::verdict(&*tx, ctx, &m, r.pop_up, (what.as_str(), text.as_str()))? {
                        cockpit::Verdict::Refuse(why) => Some((m.decision.id.clone(), Some(why))),
                        cockpit::Verdict::Link(_) => Some((m.decision.id.clone(), None)),
                        _ => None,
                    },
                    None => None,
                })
            })
            .unwrap();
        let Some((repeats, why)) = verdict else { panic!("{} ({:?}) matched nothing", r.id, r.session) };
        let real = ids.iter().find(|(_, mine)| **mine == repeats).map(|(real, _)| real.clone()).unwrap();
        match why {
            Some(why) => {
                assert!(why.contains(&repeats), "{why}");
                outcome.push(format!("{}->{real}", r.id));
            }
            // A copy that only names or looks like the earlier one is asked, linked to it.
            None => {
                let input = DecisionAsk {
                    kind: r.kind,
                    what,
                    ask: text,
                    unblocks: r.unblocks.clone(),
                    options: r.options.clone(),
                    gate_for: r.gate,
                    work_id: r.work.clone(),
                };
                let d = env.as_(&who, |tx, ctx| ops::decide::ask_with(tx, ctx, &input, json!({"links": [repeats]})));
                ids.insert(r.id.clone(), d.id);
                outcome.push(format!("{}~{real}", r.id));
            }
        }
    }
    assert_eq!(
        outcome,
        [
            "D-164~D-163",
            "D-166~D-163",
            "D-168~D-164",
            "D-206~D-205",
            "D-221~D-220",
            "D-222~D-220",
            "D-223~D-220",
            "D-226~D-225",
            "D-230~D-229",
            "D-231~D-228",
            "D-233->D-232",
            "D-234~D-228",
            "D-237~D-234",
            "D-240~D-234",
            "D-244~D-237",
            "D-251~D-249",
            "D-252~D-250",
        ]
    );
}

/// The same item with Approve/Hold asked for QA and then for prod is two questions, and the QA answer
/// never answers prod; the same generic words on two items are two questions too.
#[test]
fn another_scope_is_another_question_and_never_takes_its_answer() {
    use loom::domain::input::DecisionAsk;
    use loom::domain::ops::reask::{self, NewAsk};
    let mut env = Env::new("cockpit-scope");
    env.start_session("s1");
    env.start_session("s2");
    let w12 = env.work("Billing fix");
    let w13 = env.work("Search fix");
    let qa = question(
        &format!("From Kaze, {w12}: the billing fix is reviewed and green. Deploy it to QA now?"),
        &["Approve", "Hold"],
    );
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &qa, "tu-qa") else { panic!("opened") };
    let response = json!({"answers": {qa.question.clone(): "Approve"}});
    env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-qa", &response));
    env.advance(1);
    let prod = question(
        &format!("From Kaze, {w12}: the billing fix is reviewed and green. Deploy it to prod now?"),
        &["Approve", "Hold"],
    );
    match ask(&mut env, "s2", &prod, "tu-prod") {
        Asked::Opened { decision: d, .. } => assert_ne!(d, decision),
        other => panic!("prod is another question than QA, got {other:?}"),
    }

    let generic = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "Merge".into(),
        ask: "Approve the merge?".into(),
        unblocks: "the merge".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: None,
        work_id: Some(w12.clone()),
    };
    let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &generic));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Approve"));
    let on_13 = NewAsk {
        question: "Approve the merge?".into(),
        text: "Merge\nApprove the merge?".into(),
        options: vec!["Approve".into(), "Hold".into()],
        work: Some(w13.clone()),
        distinct_from: vec![],
        follows: vec![],
    };
    let found = env.try_as(&session("s2"), Source::Hook, |tx, ctx| reask::find(&*tx, ctx, &on_13)).unwrap();
    assert!(found.is_none(), "the same words on {w13} are not {w12}'s question: {:?}", found.map(|m| m.decision.id));
}

/// A true repeat outranks a link. A question that names one decision but asks another's item with its
/// options is that other decision again, whichever is compared first.
#[test]
fn a_true_repeat_outranks_a_named_reference() {
    use loom::domain::input::DecisionAsk;
    use loom::domain::ops::reask::{self, How, NewAsk};
    let mut env = Env::new("cockpit-repeat-over-named");
    env.start_session("s1");
    let w = env.work("Pricing table");
    let input = |what: &str, ask: &str, options: &[&str], work: Option<String>| DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: ask.into(),
        unblocks: "the run".into(),
        options: options.iter().map(|o| o.to_string()).collect(),
        gate_for: None,
        work_id: work,
    };
    let merge = input("Merge", "Approve the merge?", &["Approve", "Hold"], Some(w.clone()));
    let merge = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &merge));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &merge.id, "Approve"));
    let cache = input("Cache", "Clean the build cache tonight?", &["Clean", "Leave"], None);
    let cache = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &cache));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &cache.id, "Clean"));
    let again = NewAsk {
        question: "Should the merge go ahead?".into(),
        text: format!("Merge\nBesides {}, should the merge go ahead?", cache.id),
        options: vec!["Approve".into(), "Hold".into()],
        work: Some(w.clone()),
        distinct_from: vec![],
        follows: vec![],
    };
    let found = env.try_as(&session("s1"), Source::Hook, |tx, ctx| reask::find(&*tx, ctx, &again)).unwrap();
    let found = found.expect("a match");
    assert_eq!((found.decision.id.as_str(), found.how), (merge.id.as_str(), How::SameItem), "the repeat, not the link");
}

/// An item whose asker is gone has one presenter even with no orchestrator: the live session holding
/// its item, else the orchestrator, else the live session that started first.
#[test]
fn an_orphaned_item_has_one_live_presenter_without_an_orchestrator() {
    let mut env = Env::new("cockpit-orphan");
    env.start_session("s1");
    env.advance(1);
    env.start_session("s2");
    env.advance(1);
    env.start_session("s3");
    let Asked::Opened { decision, .. } =
        ask(&mut env, "s2", &question("From Sora: ship landing v0.1.40 now?", &["Ship", "Wait"]), "tu-1")
    else {
        panic!()
    };
    env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None));
    let present = |env: &mut Env, s: &str| {
        let all = read(env, |r, _| ops::decide::list(r, &Default::default()));
        let now = env.now();
        env.db.read(|r| cockpit::to_present(r, now, s, all)).unwrap().into_iter().map(|d| d.id).collect::<Vec<_>>()
    };
    assert_eq!(present(&mut env, "s1"), std::slice::from_ref(&decision), "the session that started first");
    assert!(present(&mut env, "s3").is_empty(), "and only it");
}

/// The candidates are loaded once and bounded: only the newest `reask::CANDIDATES` answered in the
/// window are compared, so the scan never grows with a busy day.
#[test]
fn the_answered_decisions_compared_are_bounded() {
    use loom::domain::input::DecisionAsk;
    use loom::domain::ops::reask::{self, NewAsk};
    let mut env = Env::new("cockpit-bounded");
    env.start_session("s1");
    let input = |n: usize| DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From Kaze: question {n}"),
        ask: format!("Question number {n} about the cache?"),
        unblocks: "the run".into(),
        options: vec!["Yes".into(), "No".into()],
        gate_for: None,
        work_id: None,
    };
    let first = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input(0)));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &first.id, "Yes"));
    for n in 1..=reask::CANDIDATES {
        let d = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input(n)));
        env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d.id, "Yes"));
    }
    let again = NewAsk {
        question: "Question number 0 about the cache?".into(),
        text: "From Kaze: question 0\nQuestion number 0 about the cache?".into(),
        options: vec!["Yes".into(), "No".into()],
        work: None,
        distinct_from: vec![],
        follows: vec![],
    };
    let found = env.try_as(&session("s1"), Source::Hook, |tx, ctx| reask::find(&*tx, ctx, &again)).unwrap();
    assert!(found.is_none(), "the oldest answer is past the bound");
}

/// A scope conflict always wins, even when the ask names the decision, and a named reference only ever
/// refuses: a prod question citing the session's own open QA decision never joins it (the prod answer would answer
/// QA), and the same words naming an answered decision never take its answer.
#[test]
fn a_named_decision_is_only_ever_refused_and_never_across_scopes() {
    let mut env = Env::new("cockpit-named-scope");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Billing fix");
    let qa = question(
        &format!("From Kaze, {w}: the billing fix is reviewed and green. Deploy it to QA now?"),
        &["Approve", "Hold"],
    );
    let Asked::Opened { decision: qa_id, .. } = ask(&mut env, "s1", &qa, "tu-qa") else { panic!("opened") };
    let prod = question(
        &format!(
            "From Kaze, {w}: {qa_id} was the QA deploy. The billing fix is reviewed and green. Deploy it to prod now?"
        ),
        &["Approve", "Hold"],
    );
    match ask(&mut env, "s1", &prod, "tu-prod") {
        Asked::Opened { decision, .. } => assert_ne!(decision, qa_id),
        other => panic!("prod citing the QA decision is another question, got {other:?}"),
    }

    let other =
        question(&format!("From Kaze, {w}: the cache is 9 GB. Clean the build cache now?"), &["Clean", "Leave"]);
    let Asked::Opened { decision: cache, .. } = ask(&mut env, "s1", &other, "tu-cache") else { panic!("opened") };
    let response = json!({"answers": {other.question.clone(): "Clean"}});
    env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-cache", &response));
    let named_same = question(&format!("{} (see {cache})", other.question), &["Clean", "Leave"]);
    match ask(&mut env, "s2", &named_same, "tu-named") {
        Asked::Refused { decision, .. } => assert_eq!(decision, cache),
        other => panic!("a named reference refuses, never takes the answer: {other:?}"),
    }
    let exact_named = question(
        &other.question.replace("Clean the build cache", &format!("{cache}: clean the build cache")),
        &["Clean", "Leave"],
    );
    assert!(
        matches!(ask(&mut env, "s1", &exact_named, "tu-own"), Asked::Refused { .. }),
        "not even its own asker joins by name"
    );
}

/// A pop-up's header is part of its context, and a rewording must leave a question that meets the
/// context rules on its own: "From Sora" plus 29 words passes; `--what Ship --ask "Ship?"` is refused.
#[test]
fn a_reworded_pop_up_meets_the_context_rules_on_its_own() {
    let mut env = Env::new("cockpit-reword-header");
    env.start_session("s1");
    env.start_session("s2");
    let words29 = "the landing site is reviewed and green and the release notes are written so the tag can go out today \
                   unless you want the pricing page held until monday";
    assert_eq!(words29.split_whitespace().count(), 29);
    let q = Question {
        question: words29.into(),
        header: Some("From Sora".into()),
        options: vec![("Ship".into(), "tags it now".into()), ("Wait".into(), "holds it until Monday".into())],
        multi: false,
    };
    assert!(ops::question::pop_up_gaps(&q).is_empty(), "it passes the pre-ask check");
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    let w = ops::question::Reword { what: Some("Ship".into()), ask: Some("Ship?".into()), ..Default::default() };
    let r = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::question::reword(tx, ctx, &decision, &w));
    assert!(r.is_err(), "a rewording that leaves no context is refused");
    let better = format!("{words29}, when the new prices go live?");
    let w = ops::question::Reword { ask: Some(better), ..Default::default() };
    let r = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::question::reword(tx, ctx, &decision, &w));
    assert!(r.is_ok(), "one that keeps the header's origin and the words is recorded: {:?}", r.err());
}

/// Overlapping but different scopes never join. One session asks a question on ITEM-1/2, then the same
/// words and options on ITEM-1/3: the second is refused pointing at the first, so its terminal answer can't answer the
/// first, and a later ITEM-1/2 ask doesn't take it.
#[test]
fn overlapping_scopes_are_refused_never_joined() {
    let mut env = Env::new("cockpit-overlap");
    env.start_session("s1");
    let opts = ["Ship (Recommended)", "Hold"];
    let text = "From Kaze: the billing fixes are reviewed and green on QA, and the release notes are written. Ship them to prod now?";
    let on = |items: &str| Question {
        question: text.into(),
        header: Some(items.into()),
        options: opts.iter().map(|o| (o.to_string(), format!("{o}, explained"))).collect(),
        multi: false,
    };
    let first = on("ITEM-1/2");
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &first, "tu-12") else { panic!("opened") };
    let second = on("ITEM-1/3");
    match ask(&mut env, "s1", &second, "tu-13") {
        Asked::Refused { decision: d, reason, .. } => {
            assert_eq!(d, decision);
            assert!(reason.contains(&decision), "{reason}");
        }
        other => panic!("ITEM-1/3 is not ITEM-1/2's question; got {other:?}"),
    }
    let response = json!({"answers": {text: "Ship (Recommended)"}});
    let answered = env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-13", &response));
    assert!(answered.is_empty(), "the refused pop-up answers nothing");
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &decision)).state, DecisionState::Open);
}

/// The same item with the same options in other words is another question. "Approve the plan?"
/// answered Approve, then "Drop the old table?" (Approve/Hold, same item, within the window) never takes that
/// answer: it is refused naming D-n and its answer, and `--distinct-from` (or "distinct from D-n") asks it. Both the
/// pop-up and the CLI.
#[test]
fn the_same_item_and_options_in_other_words_never_take_the_earlier_answer() {
    use loom::domain::input::DecisionAsk;
    use loom::domain::ops::decide::{AskContext, Asked as CliAsked};
    let mut env = Env::new("cockpit-same-item");
    for s in ["s1", "s2", "s3"] {
        env.start_session(s);
    }
    let w = env.work("Schema cleanup");
    let opts = ["Approve", "Hold"];
    let plan = question(&format!("{w}: Approve the plan?"), &opts);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &plan, "tu-1") else { panic!("opened") };
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &decision, "Approve"));
    env.advance(30);

    let drop = question(&format!("{w}: Drop the old table?"), &opts);
    match ask(&mut env, "s2", &drop, "tu-2") {
        Asked::Refused { decision: d, reason, .. } => {
            assert_eq!(d, decision);
            assert!(reason.contains("Approve") && reason.contains(&format!("distinct from {decision}")), "{reason}");
            assert!(!reason.contains("Act on that answer") && reason.contains("not yours"), "{reason}");
        }
        other => panic!("the pop-up took another question's answer: {other:?}"),
    }

    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From Sora, {w}: the old table"),
        ask: "Drop the old table now?".into(),
        unblocks: "the cleanup".into(),
        options: opts.iter().map(|o| o.to_string()).collect(),
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let extra = AskContext {
        situation: Some("the new table is live".into()),
        does: vec!["drops it".into(), "keeps it".into()],
        distinct_from: vec![],
        ..Default::default()
    };
    match env.as_(&session("s3"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra)) {
        CliAsked::Refused(d, why) => {
            assert_eq!(d.id, decision);
            assert!(why.contains("Approve") && why.contains(&format!("--distinct-from {decision}")), "{why}");
            assert!(!why.contains("Act on that answer") && why.contains("not yours"), "{why}");
        }
        CliAsked::Existing(d, line) => panic!("the CLI took {}'s answer: {line}", d.id),
        CliAsked::New(d) | CliAsked::Decided(d, _) => panic!("{} was asked though D-n matched", d.id),
    }
    let extra = AskContext { distinct_from: vec![decision.clone()], ..extra };
    let CliAsked::New(dropped) = env.as_(&session("s3"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra))
    else {
        panic!("asked")
    };

    // A follow-up (`--follows`) on the same item with the same options is a question of its own; the followed
    // question asked again unchanged is still a repeat.
    let follow = AskContext { distinct_from: vec![dropped.id.clone()], follows: vec![decision.clone()], ..extra };
    let clarify = DecisionAsk { ask: "Drop the old table before the plan's second step?".into(), ..input.clone() };
    let CliAsked::New(clarified) =
        env.as_(&session("s3"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &clarify, &follow))
    else {
        panic!("a follow-up of {decision} is its own question")
    };
    let follow = AskContext { distinct_from: vec![dropped.id, clarified.id], ..follow };
    let again = DecisionAsk { ask: format!("{w}: Approve the plan?"), ..input };
    match env.as_(&session("s3"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &again, &follow)) {
        CliAsked::Existing(d, _) | CliAsked::Refused(d, _) => assert_eq!(d.id, decision, "the unchanged repeat"),
        CliAsked::New(d) | CliAsked::Decided(d, _) => panic!("{} was asked though it repeats {decision}", d.id),
    }
}

/// Sessions that waited on a decision hear when it is dropped or its answer changes, not only when
/// it is answered.
#[test]
fn waiters_hear_when_a_decision_is_dropped_or_its_answer_changes() {
    let mut env = Env::new("cockpit-waiters-told");
    env.start_session("s1");
    env.start_session("s2");
    let mail = |env: &mut Env| {
        let now = env.now();
        env.db.read(|r| ops::msg::list(r, now, "s2", true)).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>()
    };
    let q = question("Free disk is 9 GB. Clean the Go cache?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    assert!(matches!(ask(&mut env, "s2", &q, "tu-2"), Asked::Refused { .. }), "s2 waits on it");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &decision, "Clean it"));
    let how = ops::decide::How::default();
    env.as_(&human(), |tx, ctx| ops::decide::supersede(tx, ctx, &decision, "Leave it", "the build needs it", &how));
    let want = format!("{decision} has a new answer: `loom decide show {decision}`; ask again if you still need it.");
    assert!(mail(&mut env).contains(&want), "{:?}", mail(&mut env));

    let q2 = question("Free disk is 8 GB. Clean the npm cache?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision: d2, .. } = ask(&mut env, "s1", &q2, "tu-3") else { panic!("opened") };
    assert!(matches!(ask(&mut env, "s2", &q2, "tu-4"), Asked::Refused { .. }));
    env.as_(&session("s1"), |tx, ctx| ops::decide::drop(tx, ctx, &d2, Some("not needed")));
    let want = format!("{d2} was dropped: `loom decide show {d2}`; ask again if you still need it.");
    assert!(mail(&mut env).contains(&want), "{:?}", mail(&mut env));
}

/// An agent doesn't replace another session's answer, drop its open question or reword it. The
/// asker and those waiting on it, the orchestrator and the supervisor may reword; drop and supersede need the
/// owner's word relayed with where it was said.
#[test]
fn another_session_cant_supersede_drop_or_reword_a_question_it_has_no_part_in() {
    use loom::domain::ops::decide::How;
    use loom::domain::ops::question::Reword;
    let mut env = Env::new("cockpit-guard-relay");
    for s in ["s1", "s2", "s3", "s4"] {
        env.start_session(s);
    }
    let q = question("Free disk is 9 GB. Clean the Go cache?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    let tried =
        |env: &mut Env, sid: &str, f: &dyn Fn(&mut dyn loom::store::Tx, &ops::Ctx) -> loom::error::Result<()>| {
            let r = env.try_as(&session(sid), Source::Cli, |tx, ctx| f(tx, ctx));
            if let Err(e) = &r {
                eprintln!("{sid}: {}", e.message);
            }
            r.is_ok()
        };
    let reword = Reword {
        what: Some("From Kaze: the Go build cache on this laptop".into()),
        ask: Some(
            "Free disk on this laptop fell to 9 GB this morning and builds start failing below 8 GB. Should loom clean \
             the Go build cache now, which frees about 6 GB and makes the next build slower, or leave it as it is?"
                .into(),
        ),
        why: Some("builders stop when the disk fills".into()),
        situation: Some("free disk fell to 9 GB this morning".into()),
        does: vec![],
    };
    let rw = |id: String, w: Reword| {
        move |tx: &mut dyn loom::store::Tx, ctx: &ops::Ctx| ops::question::reword(tx, ctx, &id, &w).map(|_| ())
    };
    assert!(!tried(&mut env, "s3", &rw(decision.clone(), reword.clone())), "an unrelated session doesn't reword it");
    let dropped = |id: String, how: How| {
        move |tx: &mut dyn loom::store::Tx, ctx: &ops::Ctx| {
            ops::decide::drop_with(tx, ctx, &id, Some("no"), &how).map(|_| ())
        }
    };
    assert!(!tried(&mut env, "s3", &dropped(decision.clone(), How::default())), "nor drops it");

    assert!(matches!(ask(&mut env, "s2", &q, "tu-2"), Asked::Refused { .. }), "s2 waits on it");
    assert!(tried(&mut env, "s2", &rw(decision.clone(), reword.clone())), "a waiting session may reword it");
    env.as_(&human(), |tx, ctx| ops::session::claim_orchestrator(tx, ctx, "s4"));
    assert!(tried(&mut env, "s4", &rw(decision.clone(), reword.clone())), "the orchestrator may reword it");

    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &decision, "Clean it"));
    let sup = |id: String, how: How| {
        move |tx: &mut dyn loom::store::Tx, ctx: &ops::Ctx| {
            ops::decide::supersede(tx, ctx, &id, "Leave it", "the build needs it", &how).map(|_| ())
        }
    };
    assert!(!tried(&mut env, "s3", &sup(decision.clone(), How::default())), "nor replaces its answer");
    let relayed = How { relayed: true, context: Some("the owner said so in M-12".into()), head: None };
    assert!(tried(&mut env, "s3", &sup(decision.clone(), relayed.clone())), "unless relaying the owner");

    let q2 = question("Free disk is 8 GB. Clean the npm cache?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision: d2, .. } = ask(&mut env, "s1", &q2, "tu-3") else { panic!("opened") };
    assert!(tried(&mut env, "s3", &dropped(d2.clone(), relayed)), "a relayed drop goes through");
}

fn ask_with(env: &mut Env, sid: &str, kind: DecisionKind, gate: Option<GateFor>, what: &str) -> String {
    let w = env.work(what);
    let input = loom::domain::input::DecisionAsk {
        kind,
        what: what.into(),
        ask: format!("{what}: add the record"),
        unblocks: "the certificate issues".into(),
        options: vec![],
        gate_for: gate,
        work_id: Some(w),
    };
    env.as_(&session(sid), |tx, ctx| ops::decide::ask_with(tx, ctx, &input, json!({}))).id
}

fn checks(env: &mut Env, d: &str) -> usize {
    let d = d.to_string();
    read(env, move |r, _| {
        let q = loom::store::EventQuery {
            kinds: vec!["decision.checked".into()],
            decision_id: Some(d),
            ..Default::default()
        };
        Ok(r.events(&q)?.len())
    })
}

fn desk_lines(env: &mut Env, sid: &str) -> usize {
    let sid = sid.to_string();
    read(env, move |r, ctx| Ok(ops::desk::stream(r, ctx, &sid, None)?.messages.len()))
}

// Only the session that asked a task checks it; never a joiner, never a question or a gate.
#[test]
fn only_the_original_asker_checks_a_task_and_never_a_question_or_a_gate() {
    let mut env = Env::new("check-asker");
    env.start_session("s1");
    env.start_session("s2");
    let task = ask_with(&mut env, "s1", DecisionKind::Task, None, "Add the TXT record");
    env.emit(&session("s2"), Source::Cli, |ctx| ctx.event("decision.joined").decision(&task));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &task, "Done"));
    let joiner = env.try_as(&session("s2"), Source::Cli, |tx, ctx| ops::decide::check(tx, ctx, &task, true, "dig ok"));
    assert!(joiner.unwrap_err().message.contains("asked"), "a session that joined it doesn't check it");
    assert_eq!(checks(&mut env, &task), 0);

    let approval = ask_with(&mut env, "s1", DecisionKind::Approval, None, "Approve the copy");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &approval, "Approve"));
    let q = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::check(tx, ctx, &approval, true, "ok"));
    assert!(q.unwrap_err().message.contains("task"), "an approval isn't checked");

    let gated = ask_with(&mut env, "s1", DecisionKind::Task, Some(GateFor::Release), "Gated task");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &gated, "Done"));
    let g = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::check(tx, ctx, &gated, true, "ok"));
    assert!(g.unwrap_err().message.contains("gate"), "a gate is the owner's to close");

    let done = env.as_(&session("s1"), |tx, ctx| ops::decide::check(tx, ctx, &task, true, "dig shows it"));
    assert_eq!(done.state, DecisionState::Done);
}

// One answer's failed check is recorded and told once; a new answer is checked afresh.
#[test]
fn a_repeated_failed_check_tells_the_owner_once_per_answer() {
    let mut env = Env::new("check-once");
    env.start_session("s1");
    let task = ask_with(&mut env, "s1", DecisionKind::Task, None, "Add the CNAME");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &task, "Done"));
    for _ in 0..3 {
        env.as_(&session("s1"), |tx, ctx| ops::decide::check(tx, ctx, &task, false, "dig returns nothing"));
    }
    assert_eq!((checks(&mut env, &task), desk_lines(&mut env, "s1")), (1, 1));
    env.as_(&session("s1"), |tx, ctx| ops::decide::check(tx, ctx, &task, false, "now it returns the old value"));
    assert_eq!((checks(&mut env, &task), desk_lines(&mut env, "s1")), (1, 1), "the result didn't change");

    env.advance(5);
    let how = ops::decide::How::default();
    env.as_(&human(), |tx, ctx| ops::decide::supersede(tx, ctx, &task, "Done again", "fixed the value", &how));
    env.as_(&session("s1"), |tx, ctx| ops::decide::check(tx, ctx, &task, false, "now it returns the old value"));
    assert_eq!((checks(&mut env, &task), desk_lines(&mut env, "s1")), (2, 2), "the new answer is checked afresh");
}

/// A new question that is merely alike to several earlier ones is refused once, naming all of them,
/// so one `--distinct-from` (or "distinct from A/B" in a pop-up) lets it through; before, each retry named the next
/// match and a hero question took nine retries.
#[test]
fn an_alike_refusal_names_every_match_so_one_retry_is_enough() {
    let mut env = Env::new("cockpit-alike-all");
    env.start_session("s1");
    let opts = ["Search first (Recommended)", "Report first"];
    let text = |round: &str, a: &str, b: &str| {
        format!(
            "Landing hero, {round}: should the landing hero lead with the {a} above the {b} on desktop and phone widths?"
        )
    };
    let Asked::Opened { decision: a, .. } =
        ask(&mut env, "s1", &question(&text("first draft", "domain search box", "posture report"), &opts), "t1")
    else {
        panic!("opened")
    };
    let second = question(&text("second draft", "posture report", "domain search box"), &opts);
    let new = |q: &Question, distinct: Vec<String>| NewAsk {
        question: q.question.clone(),
        text: q.question.clone(),
        options: opts.iter().map(|o| o.to_string()).collect(),
        work: None,
        distinct_from: distinct,
        follows: vec![],
    };
    let found =
        env.try_as(&session("s1"), Source::Hook, |tx, ctx| reask::find(&*tx, ctx, &new(&second, vec![]))).unwrap();
    let Some(m) = found else { panic!("alike to the first") };
    assert_eq!(m.how, reask::How::Alike);
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: "hero order".into(),
        ask: second.question.clone(),
        unblocks: "the hero".into(),
        options: opts.iter().map(|o| o.to_string()).collect(),
        gate_for: None,
        work_id: None,
    };
    let b = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_with(tx, ctx, &input, json!({}))).id;
    let third = question(&text("third draft", "domain search box", "posture report"), &opts);
    let m = env
        .try_as(&session("s1"), Source::Hook, |tx, ctx| reask::find(&*tx, ctx, &new(&third, vec![])))
        .unwrap()
        .expect("alike");
    let why = reask::refusal(&m, None, env.now(), false, false);
    assert!(
        why.contains(&format!("--distinct-from {a},{b}")) || why.contains(&format!("--distinct-from {b},{a}")),
        "{why}"
    );
    let again = env
        .try_as(&session("s1"), Source::Hook, |tx, ctx| {
            reask::find(&*tx, ctx, &new(&third, vec![a.clone(), b.clone()]))
        })
        .unwrap();
    assert!(again.is_none(), "one retry naming them all goes through");
}

fn plan() -> loom::domain::input::PlanFile {
    toml::from_str(include_str!("../fixtures/cli/plan.toml")).unwrap()
}

fn decisions(env: &mut Env) -> usize {
    read(env, |r, _| ops::decide::list(r, &Default::default())).len()
}

/// Questions as distinct as the reported pairs (alike in words, about other choices) are separate
/// questions: likeness alone never refuses two questions whose answers differ.
#[test]
fn item_561_distinct_questions_with_other_choices_are_asked_separately() {
    let mut env = Env::new("cockpit-561-distinct");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Egress guard");
    let pairs = [
        (
            format!(
                "From Sora, {w} QA check: the egress guard is merged and deploying to QA. May the QA subagent write on \
                 the QA customer account: add monitors and integrations at internal addresses, send one real chat \
                 test, then delete everything it created afterwards?"
            ),
            vec!["Allow with restore", "Refused requests only", "Wait for me"],
            format!(
                "From Sora, {w} QA check passed: the QA test copied the team's real chat webhook into the QA \
                 integrations vault. Deleting an integration never deletes its vault secrets, so those copies stay on \
                 the QA account after everything else was deleted. What should happen?"
            ),
            vec!["Purge + follow-up item", "Follow-up item only", "Leave it"],
        ),
        (
            format!(
                "From Sora, {w} blog: the bot is fixed and the drafts list is empty, but the two older approved drafts \
                 about fake renewal bills and fake job offers are gone, not published and no longer in drafts. Was that \
                 intended?"
            ),
            vec!["Yes, I deleted them", "No, find them"],
            format!(
                "From Sora, {w} blog, a follow-up: the two older approved drafts about fake renewal bills and fake job \
                 offers were deleted from drafts, but storage keeps old versions, so both can be restored exactly as \
                 they were. Restore them as drafts?"
            ),
            vec!["Restore as drafts (Recommended)", "Restore and publish", "Leave them deleted"],
        ),
    ];
    for (n, (a, ao, b, bo)) in pairs.iter().enumerate() {
        let qa = question(a, ao);
        let qb = question(b, bo);
        let (la, lb): (Vec<String>, Vec<String>) =
            (ao.iter().map(|o| o.to_string()).collect(), bo.iter().map(|o| o.to_string()).collect());
        let keys = loom::domain::item_key::ItemKeys::of(&env.cfg);
        let score = reask::likeness(
            &keys,
            &[],
            reask::Side { text: b, question: b, options: &lb, work: Some(&w), handle: None },
            reask::Side { text: a, question: a, options: &la, work: Some(&w), handle: None },
        );
        assert!(score >= 45, "pair {n} is alike in words, as the reported ones were ({score})");
        let Asked::Opened { .. } = ask(&mut env, "s1", &qa, &format!("tu-a{n}")) else { panic!("opened") };
        match ask(&mut env, "s2", &qb, &format!("tu-b{n}")) {
            Asked::Opened { .. } => {}
            other => panic!("pair {n} (likeness {score}) is another question: {other:?}"),
        }
    }
}

/// Another session's open question is not refused outright: the refusal offers to show it to the owner in
/// this session, and `decide present` does, so the owner's answer here answers it (one need, one decision).
#[test]
fn item_561_a_near_duplicate_can_be_shown_to_the_owner_here() {
    let mut env = Env::new("cockpit-561-present");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Free disk is 9 GB. Clean the Go cache now?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    let Asked::Refused { reason, .. } = ask(&mut env, "s2", &q, "tu-2") else { panic!("refused") };
    assert!(reason.contains(&format!("loom decide present {decision}")), "{reason}");
    let d = env.as_(&session("s2"), |tx, ctx| cockpit::present(tx, ctx, &decision));
    assert_eq!(d.ask, q.question);
    assert_eq!(ask(&mut env, "s2", &q, "tu-3"), Asked::Joined { decision: decision.clone() });
    let response = json!({"answers": {q.question.clone(): "Clean it"}});
    let done = env.as_(&session("s2"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-3", &response));
    assert_eq!(done, vec![decision.clone()]);
    assert_eq!(decisions(&mut env), 1, "one need, one decision");
}

/// A session that presents another session's open question names it in its own pop-up, in its own words and
/// option labels: the pop-up shows that question, and never sends the session back to `decide present` in a loop.
#[test]
fn item_573_a_presented_question_named_in_a_reworded_pop_up_is_shown() {
    let mut env = Env::new("cockpit-573-present");
    env.start_session("s1");
    env.start_session("s2");
    let q = question("Free disk is 9 GB. Clean the Go cache now?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    env.as_(&session("s2"), |tx, ctx| cockpit::present(tx, ctx, &decision));
    let reworded = question(
        &format!("From s2, relaying {decision}: the build laptop is at 9 GB free. Should the Go build cache be cleaned?"),
        &["Yes, clean", "No, keep"],
    );
    assert_eq!(ask(&mut env, "s2", &reworded, "tu-2"), Asked::Joined { decision: decision.clone() });
    let response = json!({"answers": {reworded.question.clone(): "Yes, clean"}});
    let done = env.as_(&session("s2"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-2", &response));
    assert_eq!(done, vec![decision.clone()]);
    assert_eq!(decisions(&mut env), 1, "one need, one decision");
}

/// The asker's own open question, named in a reworded pop-up, is shown too.
#[test]
fn item_573_the_askers_own_question_named_with_new_labels_is_shown() {
    let mut env = Env::new("cockpit-573-own");
    env.start_session("s1");
    let q = question("Free disk is 9 GB. Clean the Go cache now?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision, .. } = ask(&mut env, "s1", &q, "tu-1") else { panic!("opened") };
    let reworded = question(
        &format!("From s1, {decision} again: free disk is 9 GB on the laptop. Should the Go build cache be cleaned now?"),
        &["Clean now", "Keep it"],
    );
    assert_eq!(ask(&mut env, "s1", &reworded, "tu-2"), Asked::Joined { decision });
}

/// One owner approval is one decision: the session's own question named in its pop-up (with its options) is
/// that question; a relayed answer naming a pop-up the owner answered closes that pop-up's copy.
#[test]
fn item_561_one_approval_relayed_and_asked_makes_one_decision() {
    let mut env = Env::new("cockpit-561-one");
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    let d = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &w, &plan()));
    let pop = question(
        &format!(
            "From Kaze, {w}: the plan {} proposes three items for expiry alerts, about a day each. Approve it?",
            d.id
        ),
        &["Approve", "Change it"],
    );
    assert_eq!(ask(&mut env, "s1", &pop, "tu-1"), Asked::Joined { decision: d.id.clone() });
    let response = json!({"answers": {pop.question.clone(): "Approve"}});
    env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-1", &response));
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &d.id)).answer.as_deref(), Some("Approve"));
    assert_eq!(decisions(&mut env), 1);

    // A pop-up that became its own decision and was answered by the owner: relaying it closes the copy.
    let mine = ask_with(&mut env, "s1", DecisionKind::Decision, None, "acme cache cleanup");
    let other = question("Free disk is 9 GB on the build box. Clean the cache?", &["Clean it", "Leave it"]);
    let Asked::Opened { decision: copy, .. } = ask(&mut env, "s1", &other, "tu-2") else { panic!("opened") };
    let response = json!({"answers": {other.question.clone(): "Clean it"}});
    env.as_(&session("s1"), |tx, ctx| cockpit::answered_in_terminal(tx, ctx, "tu-2", &response));
    let how = ops::decide::How { relayed: true, context: Some(format!("AskUserQuestion, {copy}")), head: None };
    env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &mine, "Clean it", &how)).unwrap();
    assert_eq!(read(&mut env, |r, _| ops::need_decision(r, &copy)).state, DecisionState::Done, "carried over");
}

/// Answering again with the same meaning (a typo, a case, the same option in other words) is no conflict;
/// another answer still is.
#[test]
fn item_561_the_same_answer_with_a_typo_is_no_conflict() {
    let mut env = Env::new("cockpit-561-typo");
    env.start_session("s1");
    let d = ask_with(&mut env, "s1", DecisionKind::Decision, None, "acme drafts lost");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "not sure scheck once"));
    let how = ops::decide::How { relayed: true, context: Some("the owner, in the pop-up".into()), head: None };
    for again in ["not sure, check once", "Not Sure scheck once"] {
        let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &d, again, &how));
        assert!(r.is_ok(), "{again:?} says the same: {r:?}");
    }
    assert!(read(&mut env, |r, ctx| ops::decide::conflicts(r, ctx.now)).is_empty());
    let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &d, "yes, delete them", &how));
    assert!(r.is_err(), "another answer is still a conflict");
    assert!(ops::decide::same_answer_to(
        &["You check it (Recommended)".into(), "Allow me read-only prod".into(), "Skip for now".into()],
        "Allow me read-only prod",
        "Allow acme-bot read-only prod checks (pods, logs, errors)"
    ));
    assert!(!ops::decide::typo_apart("hold", "gold merge"));
}

/// No "owner acted" turn for a decision the session already closed.
#[test]
fn item_561_no_owner_ping_for_a_decision_the_session_closed() {
    let mut env = Env::new("cockpit-561-ping");
    env.start_session("s1");
    let d = ask_with(&mut env, "s1", DecisionKind::Decision, None, "acme ping");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "yes"));
    env.as_(&session("s1"), |tx, ctx| ops::decide::done(tx, ctx, &d));
    let items = env.as_(&session("s1"), |tx, ctx| ops::inbox::list(tx, ctx, "s1"));
    assert!(items.iter().all(|i| i.decision_id.as_deref() != Some(d.as_str())), "{items:?}");
}

/// Answers that pick different options, or differ in a number, are different answers.
#[test]
fn review_f50_different_numbers_or_options_are_never_one_answer() {
    let opts: Vec<String> = vec!["port 5432".into(), "port 5433".into()];
    assert!(!ops::decide::same_answer_to(&opts, "port 5432", "port 5433"));
    assert!(!ops::decide::same_answer_to(&[], "release v1.2.3", "release v1.2.4"));
    assert!(!ops::decide::same_answer_to(&[], "merge ITEM-12", "merge ITEM-13"));
    assert!(ops::decide::same_answer_to(&opts, "port 5432", "Port 5432"));
}

/// One option with different numbers in it is two answers.
#[test]
fn review_r2_f50_the_same_option_with_other_numbers_is_another_answer() {
    let opts: Vec<String> = vec!["Deploy (Recommended)".into(), "Hold".into()];
    assert!(!ops::decide::same_answer_to(&opts, "Deploy version v1.2.3", "Deploy version v1.2.4"));
    assert!(ops::decide::same_answer_to(&opts, "Deploy", "Deploy version v1.2.3"), "naming a version adds no clash");
    assert!(ops::decide::same_answer_to(&opts, "Deploy version v1.2.3", "deploy, version v1.2.3"));
}

/// An agent recording the owner's answer in other words (more detail, the option's own words) adds a note to
/// the decision instead of a conflict for the owner to settle; a different option is still a conflict.
#[test]
fn an_answer_in_other_words_is_a_note_not_a_conflict() {
    let mut env = Env::new("cockpit-584-note");
    env.start_session("s1");
    let d = env.as_(&session("s1"), |tx, ctx| {
        ops::decide::ask(
            tx,
            ctx,
            &loom::domain::input::DecisionAsk {
                kind: DecisionKind::Decision,
                what: "Ship the reminder copy".into(),
                ask: "Which copy ships?".into(),
                unblocks: "the reminder email".into(),
                options: vec!["Approve (Recommended)".into(), "Rewrite it".into()],
                gate_for: None,
                work_id: None,
            },
        )
    })
    .id;
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "Approve (Recommended)"));
    let how = ops::decide::How { relayed: true, context: Some("the owner, in the pop-up".into()), head: None };
    for again in ["Approve, and ship it after the QA run", "yes, go ahead"] {
        let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &d, again, &how));
        assert!(r.is_ok(), "{again:?} agrees: {r:?}");
    }
    assert!(read(&mut env, |r, ctx| ops::decide::conflicts(r, ctx.now)).is_empty(), "no conflict to settle");
    let notes = env
        .db
        .read(|r| r.events(&loom::store::EventQuery { decision_id: Some(d.clone()), kinds: vec!["decision.noted".into()], ..Default::default() }))
        .unwrap();
    assert_eq!(notes.len(), 2, "each kept as a note on the decision");
    let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &d, "Rewrite it", &how));
    assert!(r.is_err(), "another option is still a conflict");
}

/// "Follow-up to D-n" in front of the same question with the same options is the same
/// question: it is not opened again for the owner.
#[test]
fn r1_a_s8_a_follow_up_with_the_same_question_and_options_is_still_a_re_ask() {
    let mut env = Env::new("followup-same");
    env.start_session("s1");
    let opts = vec![("Monday".to_string(), "start of week".to_string()), ("Friday".to_string(), "end".to_string())];
    let q = |header: Option<&str>| ops::cockpit::Question {
        question: "Which day should the digest go out?".into(),
        header: header.map(str::to_string),
        options: opts.clone(),
        multi: false,
    };
    let first = env.as_(&session("s1"), |tx, ctx| ops::cockpit::ask(tx, ctx, &[q(Some("Digest day"))], Some("toolu_1")));
    let Some(ops::cockpit::Asked::Opened { decision, .. }) = first.first().cloned() else { panic!("{first:?}") };
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &decision, "Monday"));
    let header = format!("Follow-up to {decision}");
    let again =
        env.as_(&session("s1"), |tx, ctx| ops::cockpit::ask(tx, ctx, &[q(Some(header.as_str()))], Some("toolu_2")));
    assert!(!matches!(again.first(), Some(ops::cockpit::Asked::Opened { .. })), "reopened: {again:?}");
    // A follow-up that asks something new is opened.
    let next = ops::cockpit::Question {
        question: "Which hour on Monday should the digest go out?".into(),
        header: Some(header.clone()),
        options: vec![("9:00".into(), "".into()), ("17:00".into(), "".into())],
        multi: false,
    };
    let new = env.as_(&session("s1"), |tx, ctx| ops::cockpit::ask(tx, ctx, &[next], Some("toolu_3")));
    assert!(matches!(new.first(), Some(ops::cockpit::Asked::Opened { .. })), "{new:?}");
}

/// A second answer in free text that doesn't clearly agree with the standing one is a conflict
/// for the owner, not a note filed quietly: "Scrap the email entirely" after "Rewrite it", or another palette.
#[test]
fn f_s1_a_free_text_second_answer_that_does_not_agree_is_a_conflict() {
    let mut env = Env::new("cockpit-fs1");
    env.start_session("s1");
    let ask = |env: &mut Env, what: &str, q: &str, options: Vec<String>| {
        let input = loom::domain::input::DecisionAsk {
            kind: DecisionKind::Decision,
            what: what.into(),
            ask: q.into(),
            unblocks: "the reminder email".into(),
            options,
            gate_for: None,
            work_id: None,
        };
        env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &input)).id
    };
    let how = ops::decide::How { relayed: true, context: Some("the owner, in the pop-up".into()), head: None };
    let d = ask(&mut env, "Ship the reminder copy", "Which copy ships?", vec!["Approve (Recommended)".into(), "Rewrite it".into()]);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &d, "Rewrite it"));
    let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &d, "Scrap the email entirely", &how));
    assert!(r.is_err(), "{r:?}");
    let p = ask(&mut env, "Pick the chart colours", "Which palette for the charts?", vec![]);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &p, "Use the blue palette"));
    let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &p, "Use the green palette", &how));
    assert!(r.is_err(), "{r:?}");
    let open = read(&mut env, |r, ctx| ops::decide::conflicts(r, ctx.now));
    assert_eq!(open.len(), 2, "both are conflicts to settle: {open:?}");
    // The standing answer said again with more to it stays a note.
    let more = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &p, "Use the blue palette, darker", &how));
    assert!(more.is_ok(), "{more:?}");
    // Every word of the standing answer, and a reversal.
    let y = ask(&mut env, "Send the reminder", "Send it today?", vec![]);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &y, "Yes"));
    for (d, again) in [(&y, "No, my earlier yes was a mistake"), (&p, "Use the blue palette, not now")] {
        let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, d, again, &how));
        assert!(r.is_err(), "{again}: {r:?}");
    }
    assert_eq!(read(&mut env, |r, ctx| ops::decide::conflicts(r, ctx.now)).len(), 4);
    // A reversal behind the same yes is a conflict; a yes before the standing words or a separate
    // remark is a note.
    let z = ask(&mut env, "Send the digest", "Send it now?", vec![]);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &z, "Yes"));
    let r = env.as_(&session("s1"), |tx, ctx| {
        ops::decide::answer_with(tx, ctx, &z, "Yes was a mistake. Hold the reminder.", &how)
    });
    assert!(r.is_err(), "{r:?}");
    let r = env.as_(&session("s1"), |tx, ctx| {
        ops::decide::answer_with(tx, ctx, &p, "Sure, use the blue palette, darker", &how)
    });
    assert!(r.is_ok(), "a yes before the standing words is a note: {r:?}");
    // A new negation anywhere goes to the owner, a reversal ("No, use the rewrite") and a side remark
    // ("No rush") alike.
    let k = ask(&mut env, "The reminder copy", "Which copy?", vec![]);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &k, "Keep the current copy"));
    for again in ["Keep the current copy. No, use the rewrite.", "Keep the current copy. No rush on the handoff."] {
        let r = env.as_(&session("s1"), |tx, ctx| ops::decide::answer_with(tx, ctx, &k, again, &how));
        assert!(r.is_err(), "{again}: {r:?}");
    }
    assert_eq!(read(&mut env, |r, ctx| ops::decide::conflicts(r, ctx.now)).len(), 7);
}

/// An ask stands alone. Its headline is the question (the "From X, ITEM-n" lead goes to a context line), it
/// is about the item its words name, a placeholder why is replaced by what waits on it, a loom command is kept for
/// agents, the owner's earlier answer on the item shows, and "Explain more" keeps it open, tells the asker and is
/// cleared by the rewording.
#[test]
fn an_ask_stands_alone_and_explain_more_waits_for_a_rewording() {
    use loom::domain::ops::decide::{AskContext, Asked as New};
    let mut env = Env::new("cockpit-stands-alone");
    env.start_session("s1");
    let w = env.work("Landing planning");
    let earlier = DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From Nami, {w}: hero copy"),
        ask: "Which hero line?".into(),
        unblocks: "the hero ships".into(),
        options: vec!["Short".into(), "Long".into()],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let first = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &earlier));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &first.id, "Short"));
    env.advance(5);
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From Nami, {w} landing planning, round 1 of 2, distinct from {} (hero copy)", first.id),
        ask: format!(
            "From Nami, {w} landing planning, round 1 of 2. All sections are back. Which of these bother you? Then \
             `loom decide wait D-1`."
        ),
        unblocks: "Nami's next step".into(),
        options: vec!["Demos".into(), "Colour".into()],
        gate_for: None,
        work_id: None,
    };
    let extra = AskContext {
        situation: Some("The sections below the hero read alike".into()),
        does: vec!["the demos are redrawn".into(), "colour comes in".into()],
        distinct_from: vec![first.id.clone()],
        ..Default::default()
    };
    let New::New(d) = env.as_(&session("s1"), |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra)) else {
        panic!("a new ask")
    };
    assert_eq!(d.work_id.as_deref(), Some(w.as_str()), "linked to the item its words name");
    let card = read(&mut env, |r, ctx| cockpit::card_for(r, ctx, &d.id));
    assert_eq!(card.headline, "Which of these bother you?");
    let origin = card.origin.clone().unwrap();
    assert!(origin.starts_with(&format!("From Nami, {w} landing planning, round 1 of 2")), "{origin}");
    assert!(origin.contains(&format!("distinct from {}", first.id)), "{origin}");
    assert!(!card.why_given && card.why.contains("waits on your answer") && card.why.contains(&w), "{}", card.why);
    assert_eq!(card.for_agents, vec!["loom decide wait D-1"]);
    assert!(!card.ask_plain.contains("loom decide"), "{}", card.ask_plain);
    assert_eq!(card.earlier.iter().map(|e| (e.id.as_str(), e.answer.as_str())).collect::<Vec<_>>(), [(first.id.as_str(), "Short")]);

    // Explain more: open, marked, the asker told; only the owner asks it; a rewording clears it.
    assert!(env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::explain(tx, ctx, &d.id, None)).is_err());
    env.as_(&human(), |tx, ctx| ops::decide::explain(tx, ctx, &d.id, Some("what do the demos look like?")));
    let card = read(&mut env, |r, ctx| cockpit::card_for(r, ctx, &d.id));
    assert!(card.explain_asked.is_some() && card.row.decision.state == DecisionState::Open);
    let inbox = env.db.read(|r| r.events(&loom::store::EventQuery {
        decision_id: Some(d.id.clone()), kinds: vec!["decision.explain_asked".into()], ..Default::default()
    })).unwrap();
    assert_eq!(inbox.len(), 1);
    let now = env.now();
    let mail = env.db.read(|r| ops::msg::list(r, now, "s1", false)).unwrap();
    assert!(mail.iter().any(|m| m.text.contains("plainer explanation") && m.text.contains("what do the demos look like")), "{mail:?}");
    let reword = ops::question::Reword { why: Some("The redesign of the lower sections waits on it".into()), ..Default::default() };
    env.as_(&session("s1"), |tx, ctx| ops::question::reword(tx, ctx, &d.id, &reword));
    let card = read(&mut env, |r, ctx| cockpit::card_for(r, ctx, &d.id));
    assert!(card.explain_asked.is_none() && card.why_given, "the rewording answers it");
}

/// Owner text carries no loom commands; `decide ask` names what to move out.
#[test]
fn an_agents_what_or_why_with_a_command_is_refused() {
    use loom::domain::ops::decide::AskContext;
    let mut env = Env::new("cockpit-lint");
    env.start_session("s1");
    let w = env.work("Docs");
    let input = DecisionAsk {
        kind: DecisionKind::Decision,
        what: format!("From Kaze, {w}: run `loom decide wait D-882` first"),
        ask: "Ship it?".into(),
        unblocks: "the release".into(),
        options: vec![],
        gate_for: None,
        work_id: Some(w),
    };
    let extra = AskContext { situation: Some("ready".into()), ..Default::default() };
    let Err(err) = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask_owner(tx, ctx, &input, &extra)) else {
        panic!("refused")
    };
    assert!(err.message.contains("a command for agents"), "{}", err.message);
}

/// An ask bound to no item is recorded on the item its words name only when they name exactly one; the
/// card still links the first one it names, for display.
#[test]
fn an_ask_is_recorded_on_an_item_only_when_its_words_name_just_one() {
    let mut env = Env::new("cockpit-sole-item");
    let (a, b) = (env.work("Export"), env.work("Import"));
    let asked = |env: &mut Env, what: String| {
        let ask = DecisionAsk {
            kind: DecisionKind::Decision,
            what,
            ask: "Which first?".into(),
            unblocks: "the release".into(),
            options: vec!["Yes".into(), "No".into()],
            gate_for: None,
            work_id: None,
        };
        env.as_(&human(), |tx, ctx| ops::decide::ask(tx, ctx, &ask))
    };
    let one = asked(&mut env, format!("The {a} export columns"));
    assert_eq!(one.work_id.as_deref(), Some(a.as_str()));
    let two = asked(&mut env, format!("Unlike {b}, {a} needs columns"));
    assert_eq!(two.work_id, None, "two items named: not guessed");
    let card = read(&mut env, |r, ctx| cockpit::card_for(r, ctx, &two.id));
    assert_eq!(card.row.work.map(|w| w.id), Some(b), "the card links the first it names");
}

/// A pop-up question under 15 words is refused, one between that and `cockpit.min_question_words` only
/// warned; a follow-up names the decision it follows, and `decide show` says so.
#[test]
fn short_questions_warn_and_follow_ups_are_recorded() {
    let mut env = Env::new("cockpit-floor");
    env.start_session("s1");
    let short = question("Clean the cache now?", &["Yes", "No"]);
    assert!(ops::question::pop_up_gaps(&short).iter().any(|g| g.contains("at least 15")));
    let middling = question(
        "The build cache holds 9 GB and the disk is nearly full today, so should it be cleaned now?",
        &["Yes", "No"],
    );
    assert!(ops::question::pop_up_gaps(&middling).is_empty(), "20 words pass");
    assert!(ops::question::pop_up_warning(30, &middling).is_some_and(|w| w.contains("about 30")));
    let Asked::Opened { decision: first, .. } = ask(&mut env, "s1", &middling, "tu-1") else { panic!() };
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &first, "Yes"));
    let next = question(
        &format!("Follow-up to {first}: the cache is cleaned. Should the next build also run with fewer jobs to spare it?"),
        &["Fewer jobs", "As before"],
    );
    let Asked::Opened { decision: second, .. } = ask(&mut env, "s1", &next, "tu-2") else { panic!("opened") };
    let brief = env.db.read(|r| ops::question::brief(r, &second)).unwrap();
    assert_eq!(brief.follows, vec![first]);
}

/// The card says which of its acts ask for the owner's system check, by loom's act rule: approving or dropping a
/// release or prod gate does (a drop lets it through); a done gate, a plan and an ordinary ask don't (merges ask
/// nobody). A setting says the same for its key. A database born without owner proof asks for none.
#[test]
fn a_card_and_a_setting_say_whether_they_need_the_owners_proof() {
    use cockpit::NeedsProof;
    let mut env = Env::new("cockpit-needs-proof");
    env.db.write(|tx| tx.delete_meta(loom::owner::META_KEY)).unwrap();
    env.start_session("s1");
    let gates = [(GateFor::Release, true), (GateFor::Prod, true), (GateFor::Done, false)];
    let mut release = None;
    for (gate, needs) in gates {
        let id = ask_with(&mut env, "s1", DecisionKind::Approval, Some(gate), &format!("Ship the {gate:?} step"));
        release.get_or_insert(id.clone());
        let card = read(&mut env, move |r, ctx| cockpit::card_for(r, ctx, &id));
        assert_eq!(card.needs_proof, NeedsProof { approve: needs, drop: needs }, "{gate:?} gate");
    }
    let plain = ask_with(&mut env, "s1", DecisionKind::Approval, None, "Approve the copy");
    let card = read(&mut env, move |r, ctx| cockpit::card_for(r, ctx, &plain));
    assert_eq!(card.needs_proof, NeedsProof::default(), "an ordinary ask");
    let w = env.work("Expiry alerts");
    let proposed = env.as_(&session("s1"), |tx, ctx| ops::proposal::propose(tx, ctx, &w, &plan()));
    let card = read(&mut env, move |r, ctx| cockpit::card_for(r, ctx, &proposed.id));
    assert!(card.plan.is_some() && card.needs_proof == NeedsProof::default(), "a plan's approval");

    let list = read(&mut env, |r, ctx| settings::list(r, ctx.cfg));
    let needs = |key: &str| list.iter().find(|s| s.key == key).unwrap_or_else(|| panic!("{key}")).needs_proof;
    for key in ["merge.agent_repos", "merge.local_proof_repos", "owner.unlock_for", "self.github_logins"] {
        assert!(needs(key), "{key} is critical");
    }
    for key in ["capacity.laptop_builders", "room.window", "session.terminal"] {
        assert!(!needs(key), "{key} is ordinary");
    }

    env.db.write(|tx| tx.set_meta(loom::owner::META_KEY, "off")).unwrap();
    let release = release.unwrap();
    let card = read(&mut env, move |r, ctx| cockpit::card_for(r, ctx, &release));
    assert_eq!(card.needs_proof, NeedsProof::default(), "no dialog comes, so no act is marked");
    let list = read(&mut env, |r, ctx| settings::list(r, ctx.cfg));
    assert!(list.iter().all(|s| !s.needs_proof), "nor any setting");
}
