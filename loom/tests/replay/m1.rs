//! M1, model calls spent polling: its definition, case by case.

use crate::cases::{Case, case, check};
use crate::log::Log;
use loom::domain::event::ty;
use serde_json::json;

const CHECKS: &str = "gh pr checks 12 -R o/r";

fn twice(l: &mut Log, command: &str, minutes_apart: f64) {
    l.bash(0.0, "r1", command);
    l.bash(minutes_apart, "r1", command);
}

/// `CHECKS` read twice by r1, with `run`'s wait on `on` ending as `kind` between the reads.
fn ended(l: &mut Log, kind: &str, on: &str, run: &str) {
    l.bash(0.0, "r1", CHECKS);
    l.push(1.0, kind, "service:loom", |e| {
        e.run_id = Some(run.into());
        e.data = json!({"on": on});
    });
    l.bash(2.0, "r1", CHECKS);
}

fn cases() -> Vec<Case> {
    vec![
        case("a sleep", |l| l.bash(0.0, "r1", "sleep 10"), 1, &[("sleep", 1)]),
        case(
            "a loop that sleeps between CI reads is one sleep",
            |l| l.bash(0.0, "r1", "until gh pr checks 12 | grep -q pass; do sleep 10; done"),
            1,
            &[("sleep", 1), ("reread", 0)],
        ),
        case("gh run watch", |l| l.bash(0.0, "r1", "gh run watch 99"), 1, &[("watch", 1)]),
        case("gh pr checks --watch", |l| l.bash(0.0, "r1", "gh pr checks 12 --watch"), 1, &[("watch", 1)]),
        case(
            "--watch=true, by its value (S22)",
            |l| l.bash(0.0, "r1", "gh pr checks 12 --watch=true"),
            1,
            &[("watch", 1)],
        ),
        case(
            "--watch=false is a first look",
            |l| l.bash(0.0, "r1", "gh pr checks 12 --watch=false"),
            0,
            &[("watch", 0)],
        ),
        case("a first read of a PR's checks", |l| l.bash(0.0, "r1", CHECKS), 0, &[("reread", 0)]),
        case("the same checks a minute later, nothing pushed", |l| twice(l, CHECKS, 1.0), 1, &[("reread", 1)]),
        case(
            "the same checks a day later, nothing pushed: no gap makes a look new, a wait would have told (R-135)",
            |l| twice(l, CHECKS, 24.0 * 60.0),
            1,
            &[("reread", 1)],
        ),
        case(
            "a head lookup, then the first checks read (S21)",
            |l| {
                l.bash(0.0, "r1", "gh pr view 12 -R o/r --json headRefOid");
                l.bash(1.0, "r1", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "#12 without -R in two directories is two PRs (S21)",
            |l| {
                l.bash_in(0.0, "r1", "/w/app", "gh pr checks 12");
                l.bash_in(1.0, "r1", "/w/api", "gh pr checks 12");
            },
            0,
            &[("reread", 0)],
        ),
        case("#12 without -R twice in one directory", |l| twice(l, "gh pr checks 12", 1.0), 1, &[("reread", 1)]),
        case(
            "another agent's first read",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.bash(1.0, "r2", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case("a PR's words read twice", |l| twice(l, "gh pr view 12 --json title,body", 1.0), 0, &[("reread", 0)]),
        case("a run's logs read twice", |l| twice(l, "gh run view 991 --log", 1.0), 0, &[("reread", 0)]),
        case("a run read twice", |l| twice(l, "gh run view 991", 1.0), 1, &[("reread", 1)]),
        case("a run list read twice (S22)", |l| twice(l, "gh run list --branch b", 1.0), 1, &[("reread", 1)]),
        case(
            "run lists with their filter values swapped (S41)",
            |l| {
                l.bash(0.0, "r1", "gh run list --branch a --workflow b");
                l.bash(1.0, "r1", "gh run list --branch b --workflow a");
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a commit's checks through gh api read twice",
            |l| twice(l, "gh api repos/o/r/commits/abc/check-runs", 1.0),
            1,
            &[("reread", 1)],
        ),
        case(
            "a push that moved a ref, then the same read (S22)",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.pushed(1.0, "r1", "o/r", true);
                l.bash(2.0, "r1", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a push that moved nothing (a dry run, a rejection), then the same read (S22)",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.pushed(1.0, "r1", "o/r", false);
                l.bash(2.0, "r1", CHECKS);
            },
            1,
            &[("reread", 1)],
        ),
        case(
            "another agent's push, then the same read (S33)",
            |l| {
                l.bash(0.0, "r2", CHECKS);
                l.pushed(2.0, "r1", "o/r", true);
                l.bash(4.0, "r2", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a push recorded before pushes said whether they moved a ref (S39)",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.push(1.0, ty::GIT_PUSH, "agent:main", |e| {
                    e.run_id = Some("r1".into());
                    e.data = json!({"repo": "o/r", "refs": ["item-1"]});
                });
                l.bash(2.0, "r1", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a read before the window, the same read in it: the window cuts no history (S45)",
            |l| {
                l.bash(-60.0, "r1", CHECKS);
                l.bash(1.0, "r1", CHECKS);
            },
            1,
            &[("reread", 1)],
        ),
        case(
            "polls before the window are not counted in it (S45)",
            |l| {
                l.bash(-60.0, "r1", CHECKS);
                l.bash(-59.0, "r1", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a PR merged by the agent, then its state confirmed: its own write (S47)",
            |l| {
                l.bash(0.0, "r1", "gh pr view 12 -R o/r --json state,mergeable");
                l.bash(1.0, "r1", "gh pr merge 12 -R o/r --squash");
                l.bash(2.0, "r1", "gh pr view 12 -R o/r --json state");
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a run the agent reran, then read: its own write, though a wait would tell when it ends (S47)",
            |l| {
                l.bash(0.0, "r1", "gh run view 991 -R o/r");
                l.bash(1.0, "r1", "gh run rerun 991 -R o/r --failed");
                l.bash(2.0, "r1", "gh run view 991 -R o/r");
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a merge naming no repository, then a read naming it: the write's repository is unknown (S53)",
            |l| {
                l.bash(0.0, "r1", "gh pr view 12 -R o/r --json state");
                l.bash_in(1.0, "r1", "/w/app", "gh pr merge 12 --squash");
                l.bash(2.0, "r1", "gh pr view 12 -R o/r --json state");
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "an api write, then the same read (S47)",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.bash(1.0, "r1", "gh api -X PUT repos/o/r/pulls/12/merge -f merge_method=squash");
                l.bash(2.0, "r1", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a comment on the PR, then the same read: a comment moves nothing a read sees",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.bash(1.0, "r1", "gh pr comment 12 -R o/r --body done");
                l.bash(2.0, "r1", CHECKS);
            },
            1,
            &[("reread", 1)],
        ),
        case(
            "another agent's merge, then the same read: only a push or the agent's own write resets",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.bash(1.0, "r2", "gh pr merge 12 -R o/r --squash");
                l.bash(2.0, "r1", CHECKS);
            },
            1,
            &[("reread", 1)],
        ),
        case(
            "a push loom could not name a repository for resets every read (S50)",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.push(1.0, ty::GIT_PUSH, "agent:main", |e| {
                    e.run_id = Some("r2".into());
                    e.data = json!({"changed": true});
                });
                l.bash(2.0, "r1", CHECKS);
            },
            0,
            &[("reread", 0)],
        ),
        case(
            "a CI wait of the caller fired, then the same read: the state it waited on changed",
            |l| ended(l, ty::WAIT_FIRE, "ci", "r1"),
            0,
            &[("reread", 0)],
        ),
        case(
            "a head wait of the caller fired, then the same read",
            |l| ended(l, ty::WAIT_FIRE, "head", "r1"),
            0,
            &[("reread", 0)],
        ),
        case(
            "a timer of the caller fired between two reads: polling with a timer (S58)",
            |l| ended(l, ty::WAIT_FIRE, "timer", "r1"),
            1,
            &[("reread", 1)],
        ),
        case(
            "a CI wait of the caller timed out: nothing changed (S58)",
            |l| ended(l, ty::WAIT_TIMEOUT, "ci", "r1"),
            1,
            &[("reread", 1)],
        ),
        case(
            "another agent's CI wait fired, then the same read",
            |l| ended(l, ty::WAIT_FIRE, "ci", "r2"),
            1,
            &[("reread", 1)],
        ),
        case(
            "a call the guard refused (S23)",
            |l| l.push(0.0, ty::POLL_REFUSED, "agent:main", |e| e.run_id = Some("r1".into())),
            1,
            &[("refused", 1), ("reread", 0)],
        ),
        case(
            "a push to another repository, then the same read",
            |l| {
                l.bash(0.0, "r1", CHECKS);
                l.pushed(1.0, "r1", "o/other", true);
                l.bash(2.0, "r1", CHECKS);
            },
            1,
            &[("reread", 1)],
        ),
    ]
}

#[test]
fn m1_counts_sleeps_watches_and_rereads_with_nothing_pushed_since() {
    check("M1", cases());
}
