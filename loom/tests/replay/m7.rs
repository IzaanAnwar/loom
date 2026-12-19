//! M7, messages lost without anyone knowing: its definition, case by case. A count resting on records that name no
//! notice is a range: at least the copies nobody was told about by record, at most those and the ones a notice in
//! the same instant may have covered.

use crate::cases::{Case, WINDOW_END, case, check};
use crate::log::Log;
use loom::domain::event::ty;
use serde_json::{Value, json};

fn ended(l: &mut Log, minutes: f64, session: &str) {
    l.push(minutes, ty::SESSION_ENDED, "agent:main", |e| e.session_id = Some(session.into()));
}

/// loom marked `session` unreachable, its record saying `data`.
fn unreachable(l: &mut Log, minutes: f64, session: &str, data: Value) {
    l.push(minutes, ty::SESSION_UNREACHABLE, "service:loom", |e| {
        e.subject = Some(session.into());
        e.data = data;
    });
}

/// loom's notice to the owner.
fn notice(l: &mut Log, minutes: f64) {
    l.sent(minutes, "service:loom", json!({"kind": "fyi", "msg": "M-90", "to_owner": true}));
}

fn cases() -> Vec<Case> {
    vec![
        case(
            "a copy whose end a record states, its sender told (step 1.5)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                ended(l, 5.0, "s-a");
                l.push(5.0, ty::MSG_UNDELIVERABLE, "service:loom", |e| {
                    e.subject = Some("M-1".into());
                    e.data = json!({"session": "s-a"});
                });
            },
            0,
            &[("stated_end", 1)],
        ),
        case("a delivered copy", |l| l.copy(0.0, "s-a", "M-1", "w1", Some(1.0)), 0, &[("still_waiting", 0)]),
        case(
            "a copy whose session ended unread, nobody told",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                ended(l, 5.0, "s-a");
            },
            1,
            &[("owner_told", 0)],
        ),
        case(
            "a copy sent to a session already gone",
            |l| {
                ended(l, 0.0, "s-a");
                l.copy(5.0, "s-a", "M-1", "w1", None);
            },
            1,
            &[],
        ),
        case(
            "the owner told, as the unreachable record names its notice (S17)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                notice(l, 5.0);
                unreachable(l, 5.0, "s-a", json!({"owner_told": true}));
            },
            0,
            &[("owner_told", 1)],
        ),
        case(
            "the record says the owner was not told (S17)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                unreachable(l, 5.0, "s-a", json!({"owner_told": false}));
            },
            1,
            &[("owner_told", 0)],
        ),
        case(
            "one sweep told the owner about one session and not the other (S17)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                l.copy(0.0, "s-b", "M-2", "w2", None);
                notice(l, 5.0);
                unreachable(l, 5.0, "s-a", json!({"owner_told": true}));
                unreachable(l, 5.0, "s-b", json!({"owner_told": false}));
            },
            1,
            &[("owner_told", 1)],
        ),
        case(
            "an older record names no notice, and a notice came in its instant: a range (S34)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                notice(l, 5.0);
                unreachable(l, 5.0, "s-a", json!({}));
            },
            1,
            &[("owner_told", 0), ("owner_told_by_time", 1)],
        )
        .at_least(0),
        case(
            "an older record names no notice, and none came in its instant",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                unreachable(l, 5.0, "s-a", json!({}));
            },
            1,
            &[("owner_told_by_time", 0)],
        ),
        case(
            "an escalated copy",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                l.push(3.0, ty::MSG_ESCALATED, "service:loom", |e| e.subject = Some("M-1".into()));
                ended(l, 5.0, "s-a");
            },
            0,
            &[("escalated", 1)],
        ),
        case("a copy waiting on a live session", |l| l.copy(0.0, "s-a", "M-1", "w1", None), 0, &[("still_waiting", 1)]),
        case(
            "a session gone, then back, then reading its copy",
            |l| {
                ended(l, 0.0, "s-a");
                l.bash(1.0, "a", "ls");
                l.copy(2.0, "s-a", "M-1", "w1", Some(3.0));
            },
            0,
            &[("still_waiting", 0)],
        ),
        case(
            "a session that acted after it was marked unreachable is not gone",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                unreachable(l, 5.0, "s-a", json!({"owner_told": false}));
                l.bash(6.0, "a", "ls");
            },
            0,
            &[("still_waiting", 1)],
        ),
        case(
            "a session loom will resume on its own is not gone (S43)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                unreachable(l, 5.0, "s-a", json!({"owner_notice": null, "fixed_by": "loom"}));
            },
            0,
            &[("still_waiting", 1)],
        ),
        case(
            "loom stopped resuming it and told the owner: gone, the owner told (S43, S44)",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", None);
                unreachable(l, 5.0, "s-a", json!({"owner_notice": null, "fixed_by": "loom"}));
                unreachable(l, 9.0, "s-a", json!({"owner_notice": "M-90", "fixed_by": "owner"}));
            },
            0,
            &[("still_waiting", 0), ("owner_told", 1)],
        ),
        case(
            "a copy left before the window is not counted in it (S45)",
            |l| {
                l.copy(-60.0, "s-a", "M-1", "w1", None);
                ended(l, -50.0, "s-a");
            },
            0,
            &[],
        ),
        case(
            "a copy delivered only after the window's end, its session gone",
            |l| {
                l.copy(0.0, "s-a", "M-1", "w1", Some(WINDOW_END + 5.0));
                ended(l, 5.0, "s-a");
            },
            1,
            &[],
        ),
    ]
}

#[test]
fn m7_counts_copies_left_unread_by_a_gone_session_with_nobody_told() {
    check("M7", cases());
}

/// The rules of step 1.5 end every copy of a session that went away with a stated reason, so none is lost unknown.
#[test]
fn m7_with_rules_leaves_none() {
    let mut l = Log::default();
    l.copy(0.0, "s-a", "M-1", "w1", None);
    ended(&mut l, 5.0, "s-a");
    let r = l.measured(&mut crate::common::Env::new("replay-m7-rules"), WINDOW_END);
    let m7 = crate::log::row(&r, "M7");
    assert_eq!((m7.seen, m7.with_rules, m7.met()), (1, Some(0), Some(true)));
}
