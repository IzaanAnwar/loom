//! What the poll guard leaves of M1, M2, M9 and M10. M1's counts, M7 and M8 are tables of their own.

use std::process::Command;

use serde_json::json;

use crate::common::Env;
use crate::log::{Log, part, row};
use loom::domain::event::ty;
use loom::domain::ops::overlap::Conflict;
use loom::replay;

/// Review S23: what the guard leaves is known only for a window it covered whole: every Bash call recorded under it.
/// Then it is what the log shows, its refusals and any poll that got past it; one call outside it leaves it unknown.
#[test]
fn polling_with_rules_is_measured_only_where_the_guard_covered_every_call() {
    let guarded = |log: &mut Log, minutes: f64, command: &str| {
        log.push(minutes, ty::TOOL_BASH, "agent:main", |e| {
            e.run_id = Some("r1".into());
            e.subject = Some(command.into());
            e.data = json!({"poll_guard": true});
        });
    };
    let mut log = Log::default();
    guarded(&mut log, 1.0, "cargo test");
    log.push(2.0, ty::POLL_REFUSED, "agent:main", |e| e.run_id = Some("r1".into()));
    guarded(&mut log, 3.0, "sleep 5");
    let r = log.measured(&mut Env::new("replay-guarded"), 60.0);
    assert_eq!((row(&r, "M1").seen, row(&r, "M1").with_rules), (2, Some(2)), "a refusal and a sleep that got past");

    log.bash(4.0, "r2", "cargo build");
    let r = log.measured(&mut Env::new("replay-half-guarded"), 60.0);
    assert_eq!(row(&r, "M1").with_rules, None);
}

#[test]
fn status_messages_are_fyis_agents_wrote() {
    let mut log = Log::default();
    log.sent(1.0, "agent:main", json!({"kind": "fyi"}));
    log.sent(2.0, "agent:builder", json!({"kind": "fyi", "subagent": true}));
    log.sent(3.0, "service:loom", json!({"kind": "fyi"}));
    log.sent(4.0, "owner", json!({"kind": "fyi"}));
    log.sent(5.0, "agent:main", json!({"kind": "request"}));
    let r = log.measured(&mut Env::new("replay-fyi"), 60.0);
    assert_eq!(row(&r, "M2").seen, 2);
    let apart = (part(&r, "M2", "loom_notices_not_counted"), part(&r, "M2", "people_not_counted"));
    assert_eq!(apart, (1, 1));
}

/// Two questions one agent waits on together count once, and its run ending stops the count.
#[test]
fn idle_time_merges_an_agents_waits_and_stops_at_its_end() {
    let mut log = Log::default();
    let asked = |log: &mut Log, m: f64, id: &str, run: &str| {
        log.push(m, ty::DECISION_ASKED, "agent:main", |e| {
            e.decision_id = Some(id.into());
            e.run_id = Some(run.into());
        });
    };
    asked(&mut log, 0.0, "D-1", "r1");
    asked(&mut log, 0.0, "D-2", "r1");
    log.bash(30.0, "r1", "ls");
    asked(&mut log, 40.0, "D-3", "r2");
    log.push(60.0, ty::RUN_ENDED, "agent:main", |e| e.run_id = Some("r2".into()));
    asked(&mut log, 70.0, "D-4", "r3");
    log.bash(75.0, "r3", "ls");
    let r = log.measured(&mut Env::new("replay-idle"), 120.0);
    assert_eq!(row(&r, "M10").seen, 30 + 20, "r1 once, r2 until its end, r3 a long turn");
}

#[test]
fn overlap_warnings_say_how_many_branches_sessions_held() {
    let mut log = Log::default();
    let both = json!({"a": {"session": "s1"}, "b": {"session": "s2"}});
    let one = json!({"a": {"session": null}, "b": {"session": "s2"}});
    log.push(1.0, ty::OVERLAP_FOUND, "service:loom", |e| e.data = both);
    log.push(2.0, ty::OVERLAP_FOUND, "service:loom", |e| e.data = one);
    let r = log.measured(&mut Env::new("replay-overlaps"), 60.0);
    assert_eq!((row(&r, "M9").seen, part(&r, "M9", "both_branches_held_by_sessions")), (2, 1));
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Review S20: a controlled run's arm is judged by loom's one detector over the branches it left, whoever held
/// them: the same conflicting pair counts the same in every arm.
#[test]
fn an_arms_branches_are_judged_by_the_one_detector() {
    let env = Env::new("replay-arm");
    let clone = env.dir.join("repo");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", "main"]);
    git(
        &clone,
        &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "base"],
    );
    let commit = |branch: &str, file: &str, text: &str| {
        git(&clone, &["checkout", "-q", "-B", branch, "main"]);
        std::fs::write(clone.join(file), text).unwrap();
        git(&clone, &["add", file]);
        git(&clone, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", branch]);
    };
    commit("a", "shared.txt", "a\n");
    commit("b", "shared.txt", "b\n");
    commit("c", "other.txt", "c\n");
    let branches = ["a", "b", "c"].map(String::from);
    let arm = replay::overlaps::arm(&env.cfg, &clone, "main", &branches).unwrap();
    assert_eq!((arm.branches, arm.conflicting), (3, 1));
    assert_eq!((arm.pairs[0].a.as_str(), arm.pairs[0].b.as_str(), arm.pairs[0].conflict), ("a", "b", Conflict::Merge));
    let flag = replay::overlaps::arm(&env.cfg, &clone, "--output=/tmp/x", &branches);
    assert!(flag.is_err(), "a ref is never read as a flag");
    let bare = env.dir.join("bare");
    git(&env.dir, &["clone", "-q", "--bare", clone.to_str().unwrap(), bare.to_str().unwrap()]);
    let refused = replay::overlaps::arm(&env.cfg, &bare, "main", &branches).expect_err("review S40: a bare clone");
    assert!(refused.message.contains("bare clone"), "{}", refused.message);
}
