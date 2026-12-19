//! M4, the same question presented to the owner again: its definition, case by case.

use crate::cases::{Case, case, check};
use crate::log::Log;
use loom::domain::event::ty;
use serde_json::json;

const DAY: f64 = 24.0 * 60.0;

/// D-1 worded k1, shown by the box in call c1 at the log's start.
fn shown(l: &mut Log) {
    l.asked(0.0, "D-1", "k1", Some("c1"));
}

fn answered(l: &mut Log, minutes: f64, id: &str) {
    l.decision(minutes, ty::DECISION_ANSWERED, "owner", id);
}

fn cases() -> Vec<Case> {
    vec![
        case("one showing", shown, 0, &[("while_waiting", 0), ("after_answer", 0)]),
        case(
            "the same words shown while the first still waits",
            |l| {
                shown(l);
                l.asked(5.0, "D-2", "k1", Some("c2"));
            },
            1,
            &[("while_waiting", 1), ("after_answer", 0)],
        ),
        case(
            "the same words shown after the first was answered",
            |l| {
                shown(l);
                answered(l, 3.0, "D-1");
                l.asked(5.0, "D-2", "k1", Some("c2"));
            },
            1,
            &[("while_waiting", 0), ("after_answer", 1)],
        ),
        case(
            "the same words shown two days later (S36: no window)",
            |l| {
                shown(l);
                answered(l, 3.0, "D-1");
                l.asked(2.0 * DAY, "D-2", "k1", Some("c2"));
            },
            1,
            &[("after_answer", 1)],
        ),
        case(
            "different words",
            |l| {
                shown(l);
                l.asked(5.0, "D-2", "k2", Some("c2"));
            },
            0,
            &[("while_waiting", 0), ("after_answer", 0)],
        ),
        case(
            "an ask a rule answered before the box opened is never shown (S15)",
            |l| {
                shown(l);
                l.asked(5.0, "D-2", "k1", Some("c2"));
                l.decision(5.0, ty::DECISION_ANSWERED, "service:rules", "D-2");
            },
            0,
            &[("while_waiting", 0), ("after_answer", 0)],
        ),
        case(
            "a rule-answered ask in a box call that also held an open one is shown (S15)",
            |l| {
                l.asked(0.0, "D-6", "k6", Some("c6"));
                l.decision(0.0, ty::DECISION_ANSWERED, "service:rules", "D-6");
                l.asked(0.0, "D-7", "k7", Some("c6"));
                l.asked(5.0, "D-8", "k6", Some("c8"));
            },
            1,
            &[("after_answer", 1)],
        ),
        case(
            "the same words twice in one box call",
            |l| {
                l.asked(0.0, "D-1", "k1", Some("c1"));
                l.asked(0.0, "D-2", "k1", Some("c1"));
            },
            1,
            &[("while_waiting", 1)],
        ),
        case(
            "the same words asked again on the command line (S15: delivery unknown)",
            |l| {
                shown(l);
                l.asked(5.0, "D-2", "k1", None);
            },
            0,
            &[("while_waiting", 0), ("unknown_delivery_not_counted", 1)],
        ),
        case(
            "words shown by the box after a command-line ask of them",
            |l| {
                l.asked(0.0, "D-1", "k1", None);
                l.asked(5.0, "D-2", "k1", Some("c2"));
            },
            0,
            &[("while_waiting", 0), ("unknown_delivery_not_counted", 1)],
        ),
        case(
            "a copy loom refused (decision.waiting) is shown apart",
            |l| {
                shown(l);
                l.decision(5.0, ty::DECISION_WAITING, "agent:other", "D-1");
            },
            0,
            &[("refused_copies_not_counted", 1)],
        ),
        case(
            "a join shows the question again while it waits",
            |l| {
                shown(l);
                l.joined(5.0, "D-1", "k1", "c3");
            },
            1,
            &[("while_waiting", 1)],
        ),
        case(
            "a question the box showed before the window, joined twice in it (S35, S45)",
            |l| {
                l.asked(-60.0, "D-1", "k1", Some("c0"));
                l.joined(10.0, "D-1", "k1", "c1");
                l.joined(70.0, "D-1", "k1", "c2");
            },
            2,
            &[("while_waiting", 2)],
        ),
        case(
            "a question asked on the command line before the window, joined twice in it (S45)",
            |l| {
                l.asked(-60.0, "D-1", "k1", None);
                l.joined(10.0, "D-1", "k1", "c1");
                l.joined(70.0, "D-1", "k1", "c2");
            },
            1,
            &[("while_waiting", 1), ("unknown_delivery_not_counted", 1)],
        ),
        case(
            "repeats before the window are not counted in it (S45)",
            |l| {
                l.asked(-60.0, "D-1", "k1", Some("c0"));
                l.asked(-50.0, "D-2", "k1", Some("c1"));
            },
            0,
            &[("while_waiting", 0)],
        ),
        case(
            "a join after a reword shows the new words: another question (S35)",
            |l| {
                shown(l);
                l.push(3.0, ty::DECISION_REWORDED, "owner", |e| {
                    e.decision_id = Some("D-1".into());
                    e.data = json!({"question_key": "k2"});
                });
                l.joined(5.0, "D-1", "k2", "c3");
            },
            0,
            &[("while_waiting", 0)],
        ),
        case(
            "the old words asked again after a reword: they were shown",
            |l| {
                shown(l);
                l.push(3.0, ty::DECISION_REWORDED, "owner", |e| {
                    e.decision_id = Some("D-1".into());
                    e.data = json!({"question_key": "k2"});
                });
                l.asked(5.0, "D-2", "k1", Some("c2"));
            },
            1,
            &[("while_waiting", 1)],
        ),
    ]
}

#[test]
fn m4_counts_each_showing_of_words_the_box_showed_before() {
    check("M4", cases());
}
