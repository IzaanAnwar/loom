//! A PR wait's head: the waiter's own push is never a move (review S57). GitHub shows a push seconds after git
//! reports it, so the head is pinned on the caller's newer push, and a head it pushed from or to is no move.

use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::{self, wait};
use serde_json::json;

use super::common::{Env, session};
use super::{Fake, PR, arm, arm_as, check, ci_wait, set_pr, settle};
use wait::{Arm, Trigger, WaitState};

/// Session `sid` pushed the PR's branch from `from` to `to`, as the post-tool hook records it.
fn pushed(env: &mut Env, sid: &str, from: &str, to: &str) {
    let data = json!({"repo": "acme/acme-app", "changed": true,
        "moves": [{"branch": "cer-1-invoices", "from": from, "to": to}]});
    env.as_(&session(sid), |tx, ctx| {
        ops::emit(tx, ctx, ctx.event(ty::GIT_PUSH).subject("cer-1-invoices").data(data)).map(drop)
    });
}

fn pinned(env: &mut Env, sid: &str) -> Option<String> {
    let pr = env.db_read(|r| r.pr(PR)).unwrap();
    env.db_read(|r| wait::pinned_head(r, Some(sid), &pr))
}

/// Right after `git push`, GitHub may still name the commit the push left: the wait pins the pushed commit, waits
/// through the stale reads, and judges CI on the head the caller pushed.
#[test]
fn a_ci_wait_after_a_push_waits_on_the_pushed_head_while_github_catches_up() {
    let mut env = Env::new("waits-own-push");
    env.start_session("s1");
    env.start_session("s2");
    let (now, fake) = (env.now(), Fake::default());
    set_pr(&mut env, "aaaaaaa1", CiState::Success, vec![check("test", "success", Some(now))], now);
    pushed(&mut env, "s1", "aaaaaaa", "bbbbbbb");
    assert_eq!(pinned(&mut env, "s1").as_deref(), Some("bbbbbbb"), "the caller's push GitHub does not show yet");
    assert_eq!(pinned(&mut env, "s2").as_deref(), Some("aaaaaaa1"), "another session's push is not its own");

    let w = arm_as(&mut env, "s1", ci_wait("bbbbbbb", now), &fake);
    assert_eq!(w.state, WaitState::Armed, "green CI on the commit it left is not its CI");
    env.advance(1);
    let later = env.now();
    set_pr(&mut env, "aaaaaaa1", CiState::Success, vec![check("test", "success", Some(now))], later);
    assert_eq!(settle(&mut env, "s1", &w.id, &fake).state, WaitState::Armed, "GitHub still catching up: no move");

    env.advance(1);
    let shown = env.now();
    set_pr(&mut env, "bbbbbbb2", CiState::Success, vec![check("test", "success", Some(shown))], shown);
    assert_eq!(settle(&mut env, "s1", &w.id, &fake).found.unwrap().outcome, "success");
}

/// A head wait ends on someone else's move, a merge or a close, never on a push of its own waiter's.
#[test]
fn a_head_wait_ends_on_someone_elses_move_not_its_own_push() {
    let mut env = Env::new("waits-head");
    env.start_session("s1");
    let (now, fake) = (env.now(), Fake::default());
    set_pr(&mut env, "aaaaaaa1", CiState::Pending, vec![], now);
    let head = Arm { fetched_at: Some(now), ..arm(Trigger::Head { pr: PR.into(), head: "aaaaaaa1".into() }) };
    let w = arm_as(&mut env, "s1", head, &fake);

    env.advance(1);
    pushed(&mut env, "s1", "aaaaaaa", "bbbbbbb");
    let after = env.now();
    set_pr(&mut env, "bbbbbbb2", CiState::Pending, vec![], after);
    assert_eq!(settle(&mut env, "s1", &w.id, &fake).state, WaitState::Armed, "its own push");

    env.advance(1);
    let theirs = env.now();
    set_pr(&mut env, "ccccccc3", CiState::Pending, vec![], theirs);
    let found = settle(&mut env, "s1", &w.id, &fake).found.unwrap();
    assert_eq!(found.outcome, "moved");
    assert!(found.detail.contains("from bbbbbbb to ccccccc"), "from the head it expected: {}", found.detail);
}
