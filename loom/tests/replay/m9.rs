//! M9, overlapping edits found after they were made: its definition, case by case, and what the claims rule
//! leaves of it once it is in force.

use crate::cases::{Case, WINDOW_END, case, check};
use crate::common::Env;
use crate::log::{Log, row};
use loom::domain::event::ty;
use serde_json::json;

/// A warning that two branches conflict, with `held` of them held by sessions.
fn found(l: &mut Log, minutes: f64, held: u64) {
    l.push(minutes, ty::OVERLAP_FOUND, "service:loom", |e| e.data = json!({"held": held}));
}

/// The claims rule at work: a file claimed by session s1.
fn claimed(l: &mut Log, minutes: f64) {
    l.push(minutes, ty::CLAIM_TAKE, "agent:s1", |e| e.session_id = Some("s1".into()));
}

fn cases() -> Vec<Case> {
    vec![
        case("no warning", |_| {}, 0, &[("both_branches_held_by_sessions", 0), ("one_branch_held_by_a_session", 0)]),
        case(
            "one warning per held count",
            |l| {
                found(l, 5.0, 2);
                found(l, 6.0, 1);
            },
            2,
            &[("both_branches_held_by_sessions", 1), ("one_branch_held_by_a_session", 1)],
        ),
        case(
            "a claim is no warning",
            |l| claimed(l, 5.0),
            0,
            &[("both_branches_held_by_sessions", 0), ("one_branch_held_by_a_session", 0)],
        ),
    ]
}

#[test]
fn m9_cases() {
    check("M9", cases());
}

/// Before claims existed nothing replays the rule; once claims are in force, the warnings still found are what the
/// rule left.
#[test]
fn m9_with_rules_is_what_claims_in_force_left() {
    let measured = |log: fn(&mut Log), name: &str| {
        let mut l = Log::default();
        log(&mut l);
        l.measured(&mut Env::new(name), WINDOW_END)
    };
    let before = measured(|l| found(l, 5.0, 2), "replay-m9-before");
    assert_eq!(row(&before, "M9").with_rules, None);
    let after = measured(
        |l| {
            claimed(l, 1.0);
            found(l, 5.0, 2);
        },
        "replay-m9-after",
    );
    assert_eq!(row(&after, "M9").with_rules, Some(1));
    let clean = measured(|l| claimed(l, 1.0), "replay-m9-clean");
    assert_eq!((row(&clean, "M9").with_rules, row(&clean, "M9").met()), (Some(0), Some(true)));
}
