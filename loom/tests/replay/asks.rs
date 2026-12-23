//! Asks to the owner: how a question is keyed by its words, and M6. M4 and M5 are tables of their own.

use serde_json::{Value, json};

use crate::common::{self, Env};
use crate::log::{Log, part, row};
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

/// Review S15 and S35: an ask, and each later showing of it by join, is keyed by the words it had then: a reword
/// keys only the showings after it, even when it comes after the window.
#[test]
fn a_question_keeps_the_words_it_had_at_each_showing() {
    let mut env = Env::new("replay-words");
    let d = env.as_(&common::human(), |tx, ctx| ops::decide::ask(tx, ctx, &ask_input("Ship the board change?")));
    let joined = |env: &mut Env, call: &str| {
        env.advance(1);
        let data = json!({"call": call});
        env.emit(&common::human(), Source::Cli, |_| {
            let mut ev = NewEvent::new(ty::DECISION_JOINED, "owner", Source::Cli).data(data);
            ev.decision_id = Some(d.id.clone());
            ev
        });
    };
    joined(&mut env, "c1");
    env.advance(1);
    let reworded = json!({"what": "Ship the landing change?", "ask": "yes or no",
                          "before": {"what": "Ship the board change?", "ask": "yes or no"}});
    env.emit(&common::human(), Source::Cli, |_| {
        let mut ev = NewEvent::new(ty::DECISION_REWORDED, "owner", Source::Cli).data(reworded);
        ev.decision_id = Some(d.id.clone());
        ev
    });
    joined(&mut env, "c2");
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
        (ty::DECISION_JOINED.to_string(), words("Ship the board change?")),
        (ty::DECISION_JOINED.to_string(), words("Ship the landing change?")),
    ];
    assert_eq!(keys, want);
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
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"on_behalf_of": "owner", "grant": "G"}));
    answered(&mut log, ty::DECISION_SUPERSEDED, "agent:main", json!({"from": {"relayed": true}}));
    answered(&mut log, ty::DECISION_ANSWERED, "agent:main", json!({"from": {"via": "session"}}));
    answered(&mut log, ty::DECISION_ANSWERED, "owner", json!({"from": {"via": "terminal"}}));
    let r = log.measured(&mut Env::new("replay-relay"), 60.0);
    assert_eq!((row(&r, "M6").seen, part(&r, "M6", "unmarked_not_counted")), (3, 1));
}
