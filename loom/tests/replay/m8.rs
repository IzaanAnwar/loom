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

/// A copy for s-a from `sender` worded w1: message `msg` of `kind`, in `thread` (`r:M-n` answers M-n, else an item),
/// read at `read` if ever, with the `msg.sent` that names its kind.
fn said(l: &mut crate::log::Log, minutes: f64, sender: &str, msg: &str, kind: &str, thread: &str, read: Option<f64>) {
    let mut sent = serde_json::json!({"kind": kind, "msg": msg});
    let mut copy = serde_json::json!({"msg": msg, "text_key": "w1", "kind": kind});
    match thread.strip_prefix("r:") {
        Some(answers) => {
            sent["reply_to"] = answers.into();
            copy["reply_to"] = answers.into();
        }
        None => copy["work"] = thread.into(),
    }
    match sender.strip_prefix("service:") {
        Some(_) => copy["from_actor"] = sender.into(),
        None => copy["from_session"] = sender.into(),
    }
    let actor = if sender.starts_with("service:") { sender } else { "agent:main" };
    l.sent(minutes, actor, sent);
    l.received(minutes, "s-a", copy, read);
}

fn thread_cases() -> Vec<Case> {
    vec![
        case(
            "the same words about another item (one handoff per item)",
            |l| {
                said(l, 0.0, "s-b", "M-1", "handoff", "CER-1", Some(1.0));
                said(l, 2.0, "s-b", "M-2", "handoff", "CER-2", Some(3.0));
            },
            0,
            &[],
        ),
        case(
            "the same words in answer to another message",
            |l| {
                said(l, 0.0, "s-b", "M-1", "reply", "r:M-7", Some(1.0));
                said(l, 2.0, "s-b", "M-2", "reply", "r:M-8", Some(3.0));
            },
            0,
            &[],
        ),
        case(
            "the same words about the same item",
            |l| {
                said(l, 0.0, "s-b", "M-1", "fyi", "CER-1", Some(1.0));
                said(l, 2.0, "s-b", "M-2", "fyi", "CER-1", Some(3.0));
            },
            1,
            &[],
        ),
    ]
}

#[test]
fn m8_resend_is_the_same_words_in_the_same_thread() {
    check("M8.resend", thread_cases());
}

/// What step 1.5's rules leave of the resends: (case, the two copies, resends left).
#[test]
fn m8_resend_with_rules_drops_what_the_rules_refuse() {
    type Log = crate::log::Log;
    let rows: [(&str, fn(&mut Log), u64); 6] = [
        ("an agent's fyi again: refused", |l| {
            said(l, 0.0, "s-b", "M-1", "fyi", "CER-1", Some(1.0));
            said(l, 2.0, "s-b", "M-2", "fyi", "CER-1", Some(3.0));
        }, 0),
        ("an ask again while unanswered: the same op", |l| {
            said(l, 0.0, "s-b", "M-1", "request", "CER-1", Some(1.0));
            said(l, 90.0, "s-b", "M-2", "request", "CER-1", Some(91.0));
        }, 0),
        ("an ask again after its answer: a new one", |l| {
            said(l, 0.0, "s-b", "M-1", "request", "CER-1", Some(1.0));
            l.sent(5.0, "agent:main", serde_json::json!({"kind": "reply", "msg": "M-5", "reply_to": "M-1"}));
            said(l, 90.0, "s-b", "M-2", "request", "CER-1", Some(91.0));
        }, 1),
        ("loom's notice again while unread: dropped", |l| {
            said(l, 0.0, "service:loom", "M-1", "fyi", "", Some(10.0));
            said(l, 2.0, "service:loom", "M-2", "fyi", "", Some(11.0));
        }, 0),
        ("loom's notice again after it was read: news", |l| {
            said(l, 0.0, "service:loom", "M-1", "fyi", "", Some(1.0));
            said(l, 2.0, "service:loom", "M-2", "fyi", "", Some(3.0));
        }, 1),
        ("the same reply again in its thread", |l| {
            said(l, 0.0, "s-b", "M-1", "reply", "r:M-7", Some(1.0));
            said(l, 2.0, "s-b", "M-2", "reply", "r:M-7", Some(3.0));
        }, 1),
    ];
    for (n, (name, log, left)) in rows.into_iter().enumerate() {
        let mut l = Log::default();
        log(&mut l);
        let r = l.measured(&mut crate::common::Env::new(&format!("replay-m8-rules-{n}")), WINDOW_END);
        let row = crate::log::row(&r, "M8.resend");
        assert_eq!((row.seen, row.with_rules), (1, Some(left)), "{name}");
    }
}
