//! M1, M2, M7 to M10: polling, status messages, lost and repeated messages, overlaps and idle time.

use std::process::Command;

use serde_json::json;

use crate::common::Env;
use crate::log::{Log, part, row};
use loom::domain::event::ty;
use loom::domain::ops::overlap::Conflict;
use loom::replay;

/// A sleep, a CI watch, and a read of only state the same agent already read with nothing pushed since are polls;
/// a first read of any facet, another agent's read, a read after a recorded push that moved a head of its repository
/// and a read of a PR's words are not (review S21, S22).
#[test]
fn polling_is_counted_by_what_each_call_reads() {
    let mut log = Log::default();
    log.bash(1.0, "r1", "until gh pr checks 12 | grep -q pass; do sleep 10; done");
    log.bash(2.0, "r1", "gh run watch 99");
    log.bash(2.5, "r1", "gh pr checks 12 --repo o/r --watch=true");
    log.bash(3.0, "r1", "gh pr view 12 --repo o/r --json headRefOid");
    log.bash(3.5, "r1", "gh pr checks 12 --repo o/r");
    log.bash(4.0, "r1", "gh pr view 12 --repo o/r --json statusCheckRollup");
    log.bash(4.5, "r2", "gh pr checks 12 --repo o/r");
    log.bash(4.8, "r1", "git push --dry-run origin cer-1");
    log.pushed(4.8, "r1", "o/r", false);
    log.bash(4.9, "r1", "gh pr checks 12 --repo o/r");
    log.pushed(5.0, "r1", "o/r", true);
    log.bash(6.0, "r1", "gh pr checks 12 --repo o/r");
    log.bash(7.0, "r1", "gh pr view 12 --json title,body");
    log.bash(8.0, "r1", "gh pr view 12 --json title,body");
    log.bash(9.0, "r1", "gh run list --branch cer-1");
    log.bash(9.5, "r1", "gh run list --branch cer-1 --json status");
    let r = log.measured(&mut Env::new("replay-polls"), 60.0);
    let parts = (part(&r, "M1", "sleep"), part(&r, "M1", "watch"), part(&r, "M1", "reread"));
    assert_eq!((row(&r, "M1").seen, parts), (6, (1, 2, 3)), "rereads at 4.0, 4.9 and 9.5");
}

#[test]
fn status_messages_are_fyis_agents_wrote() {
    let mut log = Log::default();
    log.sent(1.0, "agent:main", json!({"kind": "fyi"}));
    log.sent(2.0, "agent:builder", json!({"kind": "fyi", "subagent": true}));
    log.sent(3.0, "service:loom", json!({"kind": "fyi"}));
    log.sent(4.0, "izaan", json!({"kind": "fyi"}));
    log.sent(5.0, "agent:main", json!({"kind": "request"}));
    let r = log.measured(&mut Env::new("replay-fyi"), 60.0);
    assert_eq!(row(&r, "M2").seen, 2);
    let apart = (part(&r, "M2", "loom_notices_not_counted"), part(&r, "M2", "people_not_counted"));
    assert_eq!(apart, (1, 1));
}

/// A copy is lost when its session is gone at the window's end without having read it and nobody was told: the owner
/// notice the unreachable record names, or an escalation of the message, is someone knowing. Review S17: one sweep
/// that tells the owner about one session and not another, both in one instant, loses the other's copies; an older
/// record that names no notice is linked by time and shown as an estimate.
#[test]
fn a_message_is_lost_only_when_nobody_was_told() {
    let mut log = Log::default();
    let copy = |m: &str| json!({"msg": m, "from_session": "s-x", "text": m});
    log.received(1.0, "s-a", copy("M-1"), None);
    log.push(2.0, ty::SESSION_ENDED, "agent:main", |e| e.session_id = Some("s-a".into()));
    log.received(3.0, "s-a", copy("M-2"), None);
    log.received(4.0, "s-b", copy("M-3"), None);
    log.received(4.0, "s-g", copy("M-7"), None);
    log.sent(5.0, "service:loom", json!({"kind": "fyi", "to_owner": true}));
    let unreachable = |log: &mut Log, m: f64, s: &str, data: serde_json::Value| {
        log.push(m, ty::SESSION_UNREACHABLE, "service:loom", |e| {
            e.subject = Some(s.into());
            e.data = data;
        });
    };
    unreachable(&mut log, 5.0, "s-b", json!({"owner_notice": "M-90"}));
    unreachable(&mut log, 5.0, "s-g", json!({"owner_notice": null}));
    log.received(5.5, "s-h", copy("M-8"), None);
    log.sent(5.6, "service:loom", json!({"kind": "fyi", "to_owner": true}));
    unreachable(&mut log, 5.6, "s-h", json!({}));
    log.received(5.8, "s-i", copy("M-9"), None);
    unreachable(&mut log, 5.9, "s-i", json!({"owner_notice": "M-91"}));
    log.bash(5.95, "i", "ls");
    log.received(6.0, "s-c", copy("M-4"), None);
    log.push(7.0, ty::MSG_ESCALATED, "service:loom", |e| e.subject = Some("M-4".into()));
    log.push(8.0, ty::SESSION_ENDED, "agent:main", |e| e.session_id = Some("s-c".into()));
    log.received(9.0, "s-d", copy("M-5"), Some(10.0));
    log.received(11.0, "s-e", copy("M-6"), None);
    let r = log.measured(&mut Env::new("replay-lost"), 60.0);
    assert_eq!(row(&r, "M7").seen, 3, "M-1 and M-2 to an ended session, M-7 told nobody");
    let told = (part(&r, "M7", "owner_told"), part(&r, "M7", "owner_told_by_time"));
    let rest = (part(&r, "M7", "escalated"), part(&r, "M7", "still_waiting"));
    assert_eq!((told, rest), ((1, 1), (1, 2)), "s-h's older record is linked to its notice by time");
}

/// Umi's handoff of 17 Dec reached Kaze four times in 0.2 s as four messages: three resends. Two builders of one
/// session saying the same words are two senders; one message delivered twice is a duplicate, not a resend; a copy
/// not delivered in the window is no resend (review S18).
#[test]
fn duplicates_are_one_message_twice_and_resends_are_new_messages_delivered() {
    let mut log = Log::default();
    let from = |agent: &str, m: &str, text: &str| json!({"msg": m, "from_session": "s-umi", "from_agent": agent, "text": text});
    for (i, m) in ["M-1", "M-2", "M-3", "M-4"].iter().enumerate() {
        log.received(1.0 + i as f64 * 0.001, "s-kaze", from("", m, "PRs #7, #8 and #9 pushed"), Some(2.0));
    }
    log.received(3.0, "s-kaze", from("b1", "M-5", "Done"), Some(4.0));
    log.received(3.5, "s-kaze", from("b2", "M-6", "Done"), Some(4.0));
    log.received(5.0, "s-kaze", from("b2", "M-6", "Done"), Some(6.0));
    log.received(5.5, "s-kaze", from("b2", "M-10", "Done"), None);
    log.received(130.0, "s-kaze", from("", "M-7", "PRs #7, #8 and #9 pushed"), Some(131.0));
    let r = log.measured(&mut Env::new("replay-copies"), 200.0);
    assert_eq!((row(&r, "M8").seen, row(&r, "M8.resend").seen), (1, 3));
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
}
