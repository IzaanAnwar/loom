//! M5, asks open past their end, and M5.age, asks that set no end: their definitions, case by case.

use crate::cases::{Case, WINDOW_END, case, check};
use crate::log::Log;
use loom::domain::event::ty;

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
            &[],
        ),
        case(
            "answered exactly at its end: not past it (S50)",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, 60.0, ty::DECISION_ANSWERED);
            },
            0,
            &[],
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
        case(
            "an answer replaced after its end: the first answer came after the end too (S50)",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, 90.0, ty::DECISION_SUPERSEDED);
            },
            1,
            &[],
        ),
        case("open at the window's end, past its end", |l| l.asked_ending(0.0, "D-1", 60.0), 1, &[]),
        case("open, its end after the window's end", |l| l.asked_ending(0.0, "D-1", WINDOW_END + 60.0), 0, &[]),
        case(
            "dropped before its end (S50)",
            |l| {
                l.asked_ending(0.0, "D-1", 60.0);
                settled(l, 30.0, ty::DECISION_DROPPED);
            },
            0,
            &[],
        ),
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
        case(
            "an ask opened before the window is not counted in it (S45)",
            |l| l.asked_ending(-120.0, "D-1", -60.0),
            0,
            &[],
        ),
        case("no end recorded: M5.age's", |l| l.asked(0.0, "D-1", "k1", None), 0, &[]),
    ]
}

/// Three asks with no end, open 10, 20 and 600 minutes.
fn three_asks(l: &mut Log) {
    for (n, minutes) in [(1, 10.0), (2, 20.0), (3, 600.0)] {
        let id = format!("D-{n}");
        l.asked(0.0, &id, "k1", None);
        l.decision(minutes, ty::DECISION_ANSWERED, "izaan", &id);
    }
}

fn age_cases() -> Vec<Case> {
    vec![
        case("an ask that set an end: M5's (S16)", |l| l.asked_ending(0.0, "D-1", 60.0), 0, &[("open_at_end", 0)]),
        case(
            "no end, answered after 10 minutes",
            |l| {
                l.asked(0.0, "D-1", "k1", None);
                settled(l, 10.0, ty::DECISION_ANSWERED);
            },
            1,
            &[("median_open_minutes", 10), ("longest_open_minutes", 10), ("open_at_end", 0)],
        ),
        case(
            "no end, a day and more open: no age line makes it worse than any other (S46)",
            |l| {
                l.asked(0.0, "D-1", "k1", None);
                settled(l, 2000.0, ty::DECISION_DROPPED);
            },
            1,
            &[("longest_open_minutes", 2000), ("open_at_end", 0)],
        ),
        case(
            "no end, open at the window's end",
            |l| l.asked(WINDOW_END - 60.0, "D-1", "k1", None),
            1,
            &[("longest_open_minutes", 60), ("open_at_end", 1)],
        ),
        case(
            "three asks with no end: their median, p90 and longest ages",
            three_asks,
            3,
            &[("median_open_minutes", 20), ("p90_open_minutes", 600), ("longest_open_minutes", 600)],
        ),
        case(
            "an ask opened before the window is not counted in it (S45)",
            |l| l.asked(-60.0, "D-1", "k1", None),
            0,
            &[],
        ),
    ]
}

#[test]
fn m5_counts_asks_still_waiting_past_the_end_their_asker_set() {
    check("M5", m5_cases());
}

#[test]
fn m5_age_counts_asks_that_set_no_end_and_gives_how_long_they_stayed_open() {
    check("M5.age", age_cases());
}
