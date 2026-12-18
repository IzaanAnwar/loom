//! M8, a message delivered again, and M8.resend, its words sent again as a new message: their definitions, case by
//! case.

use crate::cases::{Case, WINDOW_END, case, check};

fn m8_cases() -> Vec<Case> {
    vec![
        case("one copy", |l| l.copy(0.0, "s-a", "M-1", "w1", Some(1.0)), 0, &[]),
        case(
            "the same message twice to one session",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(2.0, "s-a", "M-1", "w1", Some(3.0));
            },
            1,
            &[],
        ),
        case(
            "the same message three times to one session",
            |l| {
                for n in 0..3 {
                    l.copy(f64::from(n), "s-a", "M-1", "w1", Some(10.0));
                }
            },
            2,
            &[],
        ),
        case(
            "the same message to two sessions",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(0.0, "s-b", "M-1", "w1", Some(1.0));
            },
            0,
            &[],
        ),
        case(
            "the same message to a session and to its subagent",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy_between(0.0, ("", "s-a", "ag-1"), "M-1", "w1", Some(1.0));
            },
            0,
            &[],
        ),
    ]
}

fn resend_cases() -> Vec<Case> {
    vec![
        case(
            "the same words as a new message",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(30.0, "s-a", "M-2", "w1", Some(31.0));
            },
            1,
            &[],
        ),
        case(
            "the same words three times",
            |l| {
                for n in 0..3 {
                    l.copy(f64::from(n) * 10.0, "s-a", &format!("M-{n}"), "w1", Some(50.0));
                }
            },
            2,
            &[],
        ),
        case(
            "the same words as a new message, never delivered",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(30.0, "s-a", "M-2", "w1", None);
            },
            0,
            &[],
        ),
        case(
            "the same words as a new message, delivered after the window's end",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(30.0, "s-a", "M-2", "w1", Some(WINDOW_END + 1.0));
            },
            0,
            &[],
        ),
        case(
            "the same words eight hours later: no gap sets a resend apart (S46)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(480.0, "s-a", "M-2", "w1", Some(481.0));
            },
            1,
            &[],
        ),
        case(
            "the first words sent before the window, sent again in it (S45)",
            |l| {
                l.copy(-60.0, "s-a", "M-1", "w1", Some(-59.0));
                l.copy(30.0, "s-a", "M-2", "w1", Some(31.0));
            },
            1,
            &[],
        ),
        case(
            "a resend before the window is not counted in it (S45)",
            |l| {
                l.copy(-60.0, "s-a", "M-1", "w1", Some(-59.0));
                l.copy(-30.0, "s-a", "M-2", "w1", Some(-29.0));
            },
            0,
            &[],
        ),
        case(
            "the same words from two subagents of one session",
            |l| {
                l.copy_between(0.0, ("b1", "s-a", ""), "M-1", "w1", Some(1.0));
                l.copy_between(1.0, ("b2", "s-a", ""), "M-2", "w1", Some(2.0));
            },
            0,
            &[],
        ),
        case(
            "the same words to another recipient",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(1.0, "s-b", "M-2", "w1", Some(2.0));
            },
            0,
            &[],
        ),
        case(
            "another copy of the same message id is M8's (S18)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(1.0));
                l.copy(1.0, "s-a", "M-1", "w1", Some(2.0));
            },
            0,
            &[],
        ),
    ]
}

#[test]
fn m8_counts_a_second_copy_of_one_message_for_one_reader() {
    check("M8", m8_cases());
}

#[test]
fn m8_resend_counts_the_same_words_delivered_again_as_a_new_message() {
    check("M8.resend", resend_cases());
}
