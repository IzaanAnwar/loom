//! M9, overlapping edits found after they were made: its definition, case by case, and what the claims rule
//! leaves of it once it is in force.

use crate::cases::{Case, WINDOW_END, case, check};
use crate::common::Env;
use crate::log::{Log, row};
use loom::domain::event::ty;
use serde_json::json;

/// A named case: the log it writes, and what M9 reads from it.
type Row<'a, Want> = (&'a str, &'a dyn Fn(&mut Log), Want);

/// M9's `with_rules`, `changes_made` and `changes_made_and_judged`.
type Coverage = (Option<u64>, Option<u64>, Option<u64>);

/// A warning that two branches, `a` and `b`, conflict, with `held` of them held by sessions.
fn found_between(l: &mut Log, minutes: f64, held: u64, a: &str, b: &str) {
    let data = json!({"held": held, "a": {"branch": a}, "b": {"branch": b}});
    l.push(minutes, ty::OVERLAP_FOUND, "service:loom", |e| e.data = data);
}

fn found(l: &mut Log, minutes: f64, held: u64) {
    found_between(l, minutes, held, "item-1-a", "item-2-b");
}

/// The claim guard judged session `sid`'s change on `branch` at `minutes`, and the tool then made it, one call.
fn guarded(l: &mut Log, minutes: f64, sid: &str, branch: &str) {
    let call = format!("{sid}-{minutes}");
    l.push(minutes, ty::CLAIM_TAKE, &format!("agent:{sid}"), |e| {
        e.session_id = Some(sid.into());
        e.data = json!({"by": "edit", "branch": branch, "call": call});
    });
    l.push(minutes, ty::FILE_CHANGED, &format!("agent:{sid}"), |e| {
        e.session_id = Some(sid.into());
        e.data = json!({"call": call});
    });
}

/// Session `sid` changed a file.
fn changed(l: &mut Log, minutes: f64, sid: &str) {
    l.push(minutes, ty::FILE_CHANGED, &format!("agent:{sid}"), |e| e.session_id = Some(sid.into()));
}

/// Session `sid`'s tool call `call` (a key) as the guard judged it (`kind`, a take or a refusal) and the tool made it
/// (`made`, the file change it reported).
fn call(l: &mut Log, minutes: f64, sid: &str, call: &str, judged: Option<&str>, made: bool) {
    if let Some(kind) = judged {
        l.push(minutes, kind, &format!("agent:{sid}"), |e| {
            e.session_id = Some(sid.into());
            e.data = json!({"by": "edit", "branch": "item-1-a", "call": call, "reason": "conflict"});
        });
    }
    if made {
        l.push(minutes, ty::FILE_CHANGED, &format!("agent:{sid}"), |e| {
            e.session_id = Some(sid.into());
            e.data = json!({"call": call});
        });
    }
}

const NONE: &[(&str, u64)] = &[
    ("both_branches_held_by_sessions", 0),
    ("one_branch_held_by_a_session", 0),
    ("warnings_with_both_branches_guarded", 0),
];

fn cases() -> Vec<Case> {
    vec![
        case("no warning", |_| {}, 0, NONE),
        case(
            "one warning per held count",
            |l| {
                found(l, 5.0, 2);
                found(l, 6.0, 1);
            },
            2,
            &[("both_branches_held_by_sessions", 1), ("one_branch_held_by_a_session", 1)],
        ),
        case("a guarded change is no warning", |l| guarded(l, 5.0, "s1", "item-1-a"), 0, NONE),
        case(
            "coverage is counted apart from the warnings",
            |l| {
                guarded(l, 1.0, "s1", "item-1-a");
                changed(l, 2.0, "s2");
                found(l, 5.0, 2);
            },
            1,
            &[("changes_made_and_judged", 1), ("changes_made", 2), ("warnings_with_both_branches_guarded", 0)],
        ),
    ]
}

#[test]
fn m9_cases() {
    check("M9", cases());
}

/// What the claim guard leaves of M9 is filled only for a window it covered whole: every change made was judged,
/// and every warning's two branches passed the guard. A warning about a branch the guard never saw, or a change
/// made with no guard, says nothing of the rule, so the row says nothing either.
#[test]
fn m9_with_rules_is_filled_only_where_the_guard_covered_everything() {
    let measured = |log: &dyn Fn(&mut Log), name: &str| {
        let mut l = Log::default();
        log(&mut l);
        let r = l.measured(&mut Env::new(name), WINDOW_END);
        (row(&r, "M9").with_rules, row(&r, "M9").met())
    };
    let rows: [Row<(Option<u64>, Option<bool>)>; 5] = [
        ("before the guard", &|l| found(l, 5.0, 2), (None, None)),
        ("guarded, no warning", &|l| guarded(l, 1.0, "s1", "item-1-a"), (Some(0), Some(true))),
        (
            "a warning both of whose branches were guarded",
            &|l| {
                guarded(l, 1.0, "s1", "item-1-a");
                guarded(l, 2.0, "s2", "item-2-b");
                found(l, 5.0, 2);
            },
            (Some(1), Some(false)),
        ),
        (
            "a warning about a branch the guard never saw",
            &|l| {
                guarded(l, 1.0, "s1", "item-1-a");
                found_between(l, 5.0, 2, "item-1-a", "item-9-z");
            },
            (None, None),
        ),
        (
            "a change made without the guard",
            &|l| {
                guarded(l, 1.0, "s1", "item-1-a");
                changed(l, 3.0, "s2");
            },
            (None, None),
        ),
    ];
    for (i, (name, log, want)) in rows.into_iter().enumerate() {
        assert_eq!(measured(log, &format!("replay-m9-guarded-{i}")), want, "{name}");
    }
}

/// Coverage is counted by the tool call: a change counts as judged only when the guard judged that very call. One
/// refused call and another call made without the guard is one change made and none judged, so the rule's value is
/// unknown; a change whose call the log can't tell is unknown too (S14).
#[test]
fn m9_coverage_follows_each_change_to_its_own_verdict() {
    let measured = |log: &dyn Fn(&mut Log), name: &str| {
        let mut l = Log::default();
        log(&mut l);
        let r = l.measured(&mut Env::new(name), WINDOW_END);
        let m9 = row(&r, "M9");
        (m9.with_rules, m9.parts.get("changes_made").copied(), m9.parts.get("changes_made_and_judged").copied())
    };
    let rows: [Row<Coverage>; 3] = [
        (
            "a refusal and an unrelated unguarded change",
            &|l| {
                call(l, 1.0, "s1", "c1", Some(ty::CLAIM_REFUSED), false);
                call(l, 1.0, "s1", "c2", None, true);
            },
            (None, Some(1), Some(0)),
        ),
        (
            "a change its own call's take judged",
            &|l| call(l, 1.0, "s1", "c1", Some(ty::CLAIM_TAKE), true),
            (Some(0), Some(1), Some(1)),
        ),
        (
            "a change the log can't tie to a call",
            &|l| {
                call(l, 1.0, "s1", "c1", Some(ty::CLAIM_TAKE), true);
                changed(l, 2.0, "s1");
            },
            (None, Some(2), Some(1)),
        ),
    ];
    for (i, (name, log, want)) in rows.into_iter().enumerate() {
        assert_eq!(measured(log, &format!("replay-m9-call-{i}")), want, "{name}");
    }
}
