//! M4, M5, M5.age and M6: asks to the owner.

use serde_json::{Value, json};

use crate::common::{self, Env};
use crate::log::{Log, at, part, row};
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::DecisionAsk;
use loom::domain::model::{Decision, DecisionKind, Source};
use loom::domain::ops;
use loom::replay::{self, Window};
use loom::store::Store;

fn ask_input(what: &str) -> DecisionAsk {
    DecisionAsk {
        kind: DecisionKind::Decision,
        what: what.into(),
        ask: "yes or no".into(),
        unblocks: "the merge".into(),
        options: vec!["Yes".into(), "No".into()],
        gate_for: None,
        work_id: None,
    }
}

fn decision(what: &str) -> Decision {
    let mut env = Env::new("replay-question");
    env.as_(&common::human(), |tx, ctx| ops::decide::ask(tx, ctx, &ask_input(what)))
}

#[test]
fn questions_match_by_their_words_whatever_their_case_punctuation_or_ids() {
    let key = |what: &str| replay::question_key(&decision(what));
    assert_eq!(key("D-12: Ship the board change?"), key("ship the board change"));
    assert_ne!(key("Ship the board change?"), key("Ship the landing change?"));
}

/// Review S15: a question counts as presented again only when the question box showed it again. A call an owner
/// rule answered before it opened was never shown; a call with any question left open shows all of them; a question
/// asked on the command line has unknown delivery, shown apart.
#[test]
fn a_question_counts_again_only_when_the_box_showed_it_again() {
    let mut log = Log::default();
    log.asked(0.0, "D-1", "k1", Some("c1"));
    log.asked(3.0, "D-2", "k1", Some("c2"));
    log.decision(3.0, ty::DECISION_ANSWERED, "service:rules", "D-2");
    log.asked(4.0, "D-3", "k1", None);
    log.push(5.0, ty::DECISION_JOINED, "agent:main", |e| {
        e.decision_id = Some("D-1".into());
        e.data = json!({"call": "c3"});
    });
    log.decision(5.5, ty::DECISION_WAITING, "agent:other", "D-1");
    log.decision(6.0, ty::DECISION_ANSWERED, "izaan", "D-1");
    log.asked(7.0, "D-4", "k1", Some("c4"));
    log.asked(10.0, "D-6", "k6", Some("c6"));
    log.decision(10.0, ty::DECISION_ANSWERED, "service:rules", "D-6");
    log.asked(10.0, "D-7", "k7", Some("c6"));
    log.asked(11.0, "D-8", "k6", Some("c8"));
    log.asked(2.0 * 24.0 * 60.0, "D-9", "k1", Some("c9"));
    let r = log.measured(&mut Env::new("replay-same"), 3.0 * 24.0 * 60.0);
    let counted = (part(&r, "M4", "while_waiting"), part(&r, "M4", "after_answer"));
    let apart = (part(&r, "M4", "unknown_delivery_not_counted"), part(&r, "M4", "refused_copies_not_counted"));
    assert_eq!((row(&r, "M4").seen, counted, apart), (3, (1, 2), (1, 1)), "D-2 never shown; D-9 a day later");
}

/// Review S15: an ask is keyed by the words it had when shown; a reword, even after the window, keys only itself.
#[test]
fn an_ask_keeps_the_words_it_was_shown_in() {
    let mut env = Env::new("replay-words");
    let d = env.as_(&common::human(), |tx, ctx| ops::decide::ask(tx, ctx, &ask_input("Ship the board change?")));
    let reworded = json!({"what": "Ship the landing change?", "ask": "yes or no",
                          "before": {"what": "Ship the board change?", "ask": "yes or no"}});
    env.emit(&common::human(), Source::Cli, |_| {
        let mut ev = NewEvent::new(ty::DECISION_REWORDED, "izaan", Source::Cli).data(reworded);
        ev.decision_id = Some(d.id.clone());
        ev
    });
    let w = Window { from: "2026-11-01T00:00:00Z".parse().unwrap(), to: "2026-12-01T00:00:00Z".parse().unwrap() };
    let mut keys = Vec::new();
    env.db
        .read(|r| {
            replay::sanitized(r, w, |e| {
                keys.push((e.kind.clone(), e.data["question_key"].clone()));
                Ok(())
            })
        })
        .unwrap();
    let words = |what: &str| Value::from(replay::words_key(what, "yes or no", &d.options, None));
    let want = vec![
        (ty::DECISION_ASKED.to_string(), words("Ship the board change?")),
        (ty::DECISION_REWORDED.to_string(), words("Ship the landing change?")),
    ];
    assert_eq!(keys, want);
}

/// Review S16: an ask with an end is judged by M5 alone; M5.age ages only the asks that set none.
#[test]
fn asks_age_until_their_first_answer_and_only_a_recorded_end_is_missed() {
    let mut log = Log::default();
    let day = 24.0 * 60.0;
    let asked = |log: &mut Log, id: &str, data: Value| {
        log.push(0.0, ty::DECISION_ASKED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.data = data;
        });
    };
    asked(&mut log, "D-1", json!({}));
    log.decision(5.0, ty::DECISION_ANSWERED, "service:rules", "D-1");
    asked(&mut log, "D-2", json!({}));
    asked(&mut log, "D-3", json!({"ends": at(60.0)}));
    log.decision(day + 30.0, ty::DECISION_DROPPED, "agent:main", "D-3");
    let r = log.measured(&mut Env::new("replay-age"), 2.0 * day);
    assert_eq!((row(&r, "M5").seen, part(&r, "M5", "without_an_end")), (1, 2));
    assert_eq!(row(&r, "M5.age").seen, 1, "D-2 open; D-1 answered in 5 minutes; D-3 had an end");
}

#[test]
fn answers_in_the_owners_name_carry_its_mark() {
    let mut log = Log::default();
    let answered = |log: &mut Log, kind: &str, actor: &str, data: Value| {
        log.push(1.0, kind, actor, |e| {
            e.decision_id = Some("D-1".into());
            e.data = data;
        });
    };
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"from": {"relayed": true}}));
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"on_behalf_of": "izaan", "grant": "G"}));
    answered(&mut log, ty::DECISION_SUPERSEDED, "agent:main", json!({"from": {"relayed": true}}));
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"from": {"via": "session"}}));
    answered(&mut log, ty::DECISION_ANSWERED, "izaan", json!({"from": {"via": "terminal"}}));
    let r = log.measured(&mut Env::new("replay-relay"), 60.0);
    assert_eq!((row(&r, "M6").seen, part(&r, "M6", "unmarked_not_counted")), (3, 1));
}
