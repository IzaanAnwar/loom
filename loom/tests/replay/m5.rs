//! M5, asks open past their end, and M5.age, asks with no end that waited more than a day: their definitions,
//! case by case.

use crate::cases::{Case, WINDOW_END, case, check};
use crate::log::Log;
use loom::domain::event::ty;

const DAY: f64 = 24.0 * 60.0;

fn settled(l: &mut Log, minutes: f64, kind: &str) {
    l.decision(minutes, kind, "izaan", "D-1");
}

fn m5_cases() -> Vec<Case> {
    vec![
        case(
            "answered before its end",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, 30.0, ty::DECISION_ANSWERED);
            },
            0,
            &[("without_an_end", 0)],
        ),
        case(
            "answered after its end",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, 90.0, ty::DECISION_ANSWERED);
            },
            1,
            &[],
        ),
        case("open at the window's end, past its end", |l| l.asked_ending(0.0, "D-1", 60.0), 1, &[]),
        case("open, its end after the window's end", |l| l.asked_ending(0.0, "D-1", WINDOW_END + 60.0), 0, &[]),
        case(
            "dropped after its end",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, 90.0, ty::DECISION_DROPPED);
            },
            1,
            &[],
        ),
        case(
            "done before its end",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, 30.0, ty::DECISION_DONE);
            },
            0,
            &[],
        ),
        case("no end recorded: not judged", |l| l.asked(0.0, "D-1", "k1", None), 0, &[("without_an_end", 1)]),
    ]
}

fn age_cases() -> Vec<Case> {
    vec![
        case(
            "no end, answered within a day",
            |l| {
                l.asked(0.0, "D-1", "k1", None);
                settled(l, DAY - 1.0, ty::DECISION_ANSWERED);
            },
            0,
            &[("answered_after", 0)],
        ),
        case(
            "no end, answered after a day",
            |l| {
                l.asked(0.0, "D-1", "k1", None);
                settled(l, DAY + 1.0, ty::DECISION_ANSWERED);
            },
            1,
            &[("answered_after", 1)],
        ),
        case(
            "no end, closed unanswered after a day",
            |l| {
                l.asked(0.0, "D-1", "k1", None);
                settled(l, DAY + 1.0, ty::DECISION_DROPPED);
            },
            1,
            &[("closed_unanswered_after", 1)],
        ),
        case(
            "no end, open at the window's end and older than a day",
            |l| l.asked(0.0, "D-1", "k1", None),
            1,
            &[("open_at_end", 1)],
        ),
        case(
            "no end, open at the window's end and younger than a day",
            |l| l.asked(WINDOW_END - 60.0, "D-1", "k1", None),
            0,
            &[("open_at_end", 0)],
        ),
        case(
            "an end set, open after a day: M5's alone (S16)",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, DAY + 1.0, ty::DECISION_DROPPED);
            },
            0,
            &[("closed_unanswered_after", 0)],
        ),
    ]
}

#[test]
fn m5_counts_asks_still_waiting_past_the_end_their_asker_set() {
    check("M5", m5_cases());
}

#[test]
fn m5_age_counts_asks_with_no_end_that_waited_more_than_a_day() {
    check("M5.age", age_cases());
}
