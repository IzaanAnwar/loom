//! Which commit a PR wait waits on, and when another head is a move (pr14-head-plan v3). A wait pins one commit as
//! it is armed and never asks who pushed: `--head`, else this clone's recent push GitHub does not show yet, else
//! GitHub's head. Any other head is a move once GitHub has shown the pin, or on a row synced `HEAD_SETTLE` after the
//! arm. Each test is one row of the plan's table.

use std::time::Duration;

use loom::clock::Ts;
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::{self, wait};
use loom::gh::pushed::recent_push;
use serde_json::json;
use wait::{HEAD_SETTLE, LocalPush, PinnedBy, Trigger, Wait, WaitState};

use super::clone::{BRANCH, Clone, commit_in, push_in};
use super::common::{Env, human, session};
use super::{Fake, PR, arm_as, check, pinned, set_pr, settle};

const REPO: &str = "acme/acme-app";

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// What `loom wait` pins in `dir` when GitHub's fresh read shows `github`: the plan's rule 1 end to end, git included.
fn pin_in(env: &Env, dir: &std::path::Path, flag: Option<&str>, github: &str) -> (String, PinnedBy) {
    let pushed = recent_push(dir, REPO, BRANCH);
    wait::pin(flag, github, pushed.as_ref(), env.now())
}

/// Arms a CI (or head) wait as session s1 on the pin, GitHub's row showing `github` (green) at the fetch.
fn armed(env: &mut Env, pin: (String, PinnedBy), github: &str, ci: bool) -> Wait {
    let fetched = env.now();
    green(env, github, fetched);
    let (head, by) = pin;
    let trigger = if ci { Trigger::Ci { pr: PR.into(), head } } else { Trigger::Head { pr: PR.into(), head } };
    arm_as(env, "s1", pinned(trigger, fetched, by), &Fake::default())
}

/// GitHub's row: `head`, its CI green, synced at `at`.
fn green(env: &mut Env, head: &str, at: Ts) {
    set_pr(env, head, CiState::Success, vec![check("test", "success", Some(at))], at);
}

/// The clock moves `by`, a sync then writes the row (`head`, green), and the wait is settled.
fn synced(env: &mut Env, w: &Wait, by: Duration, head: &str) -> Wait {
    env.clock.advance(by);
    let now = env.now();
    green(env, head, now);
    settle(env, "s1", &w.id, &Fake::default())
}

fn outcome(w: &Wait) -> Option<&str> {
    w.found.as_ref().map(|f| f.outcome.as_str())
}

/// A session, and a clone whose PR branch was pushed an hour ago: GitHub's head.
fn setup(name: &str) -> (Env, Clone, String) {
    let mut env = Env::new(name);
    env.start_session("s1");
    let clone = Clone::new(&env.dir, env.now().minus(secs(3600)));
    let github = clone.git(&["rev-parse", "HEAD"]);
    (env, clone, github)
}

/// Push, then `wait ci` from the checkout while GitHub still reports the old head for 30 s: the pushed commit is
/// pinned, the stale reads are no move, and its own CI ends the wait.
#[test]
fn a_push_then_a_ci_wait_pins_the_pushed_commit_while_github_catches_up() {
    let (mut env, clone, old) = setup("heads-push");
    let new = clone.commit("fix");
    clone.push(env.now(), &[]);
    let pin = pin_in(&env, &clone.dir, None, &old);
    assert_eq!(pin, (new.clone(), PinnedBy::Push));
    let w = armed(&mut env, pin, &old, true);
    assert_eq!(w.state, WaitState::Armed, "green CI on the commit it left is not its CI");
    assert_eq!(synced(&mut env, &w, secs(30), &old).state, WaitState::Armed, "GitHub still catching up");
    assert_eq!(outcome(&synced(&mut env, &w, secs(10), &new)), Some("success"));
}

/// The same, but GitHub stays on the old head: past the settle the row is a move, dated at that row.
#[test]
fn a_push_github_never_shows_is_a_move_at_the_settle() {
    let (mut env, clone, old) = setup("heads-never");
    clone.commit("fix");
    clone.push(env.now(), &[]);
    let pin = pin_in(&env, &clone.dir, None, &old);
    let w = armed(&mut env, pin, &old, true);
    assert_eq!(synced(&mut env, &w, secs(60), &old).state, WaitState::Armed);
    let fired = synced(&mut env, &w, secs(60), &old);
    assert_eq!(outcome(&fired), Some("moved"));
    assert_eq!(fired.ended_at, Some(env.now()), "dated at the row that showed it");
}

/// An orchestrator's head wait, and its subagent pushes the branch (review S66): a move like any other.
#[test]
fn a_subagents_push_fires_its_orchestrators_head_wait() {
    let (mut env, clone, old) = setup("heads-subagent");
    let pin = pin_in(&env, &clone.dir, None, &old);
    let w = armed(&mut env, pin, &old, false);
    assert_eq!(w.pinned_by, Some(PinnedBy::Github));
    let builder = clone.sibling();
    let theirs = commit_in(&builder, "builder");
    push_in(&builder, env.now(), &["origin", &format!("HEAD:{BRANCH}"), "--force"]);
    // Recorded under the orchestrator's session, as a subagent's push is: who pushed is never asked.
    env.as_(&session("s1"), |tx, ctx| {
        let data = json!({"repo": REPO, "changed": true, "refs": [BRANCH]});
        ops::emit(tx, ctx, ctx.event(ty::GIT_PUSH).subject(BRANCH).data(data)).map(drop)
    });
    assert_eq!(outcome(&synced(&mut env, &w, secs(5), &theirs)), Some("moved"), "at once: GitHub showed the pin");
}

/// A teammate resets the branch to an older commit after this clone's push (review S67): seen once GitHub showed
/// the push, it fires at once; never seen, it fires at the settle.
#[test]
fn a_teammates_reset_to_an_older_commit_fires_within_the_settle() {
    let (mut env, clone, old) = setup("heads-reset");
    clone.commit("fix");
    clone.push(env.now(), &[]);
    let pin = pin_in(&env, &clone.dir, None, &old);
    let seen = armed(&mut env, pin.clone(), &old, false);
    assert_eq!(synced(&mut env, &seen, secs(10), &pin.0).state, WaitState::Armed, "GitHub shows the push");
    assert_eq!(outcome(&synced(&mut env, &seen, secs(10), &old)), Some("moved"), "the reset, at once");

    let never = armed(&mut env, pin, &old, false);
    assert_eq!(synced(&mut env, &never, secs(90), &old).state, WaitState::Armed);
    assert_eq!(outcome(&synced(&mut env, &never, secs(30), &old)), Some("moved"), "within the settle");
}

/// `--head` wins over this clone's push and GitHub's head.
#[test]
fn head_given_wins_over_the_checkout_and_github() {
    let (env, clone, old) = setup("heads-flag");
    clone.commit("fix");
    clone.push(env.now(), &[]);
    assert_eq!(pin_in(&env, &clone.dir, Some("abcdef1"), &old), ("abcdef1".into(), PinnedBy::Flag));
}

/// Run outside a checkout of the branch, the wait pins GitHub's fresh read; with no read it refuses (review S56).
#[test]
fn outside_a_checkout_github_is_pinned_and_no_read_is_no_wait() {
    let (mut env, _clone, old) = setup("heads-outside");
    let elsewhere = env.dir.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    assert_eq!(pin_in(&env, &elsewhere, None, &old), (old.clone(), PinnedBy::Github));
    let trigger = Trigger::Ci { pr: PR.into(), head: old };
    let unread = wait::Arm { fetched_at: None, ..pinned(trigger, env.now(), PinnedBy::Github) };
    let probes = wait::Probes::none(env.now());
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| wait::arm(tx, ctx, unread, &probes));
    assert_eq!(refused.unwrap_err().exit, 3);
}

/// This clone pushed X yesterday, a teammate pushed Y since and nothing was fetched (plan review Q1): the old push says
/// nothing about the branch now, so GitHub's Y is pinned, and Y's CI is judged with no false move.
#[test]
fn an_old_push_is_no_pin() {
    let (mut env, clone, _) = setup("heads-old-push");
    clone.commit("yesterday");
    clone.push(env.now().minus(secs(86_400)), &[]);
    let teammates = "f".repeat(40);
    let pin = pin_in(&env, &clone.dir, None, &teammates);
    assert_eq!(pin, (teammates.clone(), PinnedBy::Github));
    assert_eq!(outcome(&armed(&mut env, pin, &teammates, true)), Some("success"), "Y's own CI");
}

/// A push from a detached HEAD, without `-u`, to a remote not named `origin`, to a fork, or from a sibling worktree,
/// while GitHub still shows the old head: the remote-tracking ref and its push entry pin the pushed commit in each.
#[test]
fn every_way_of_pushing_pins_the_pushed_commit() {
    type Push = fn(&Clone, Ts) -> (String, &'static str);
    let ways: [(&str, Push); 5] = [
        ("detached HEAD", |c, at| {
            c.git(&["switch", "-q", "--detach"]);
            (c.commit("detached"), push_to(c, at, "origin"))
        }),
        ("without -u", |c, at| {
            c.git(&["switch", "-q", "-c", "local-name"]);
            (c.commit("local"), push_to(c, at, "origin"))
        }),
        ("a remote not named origin", |c, at| {
            c.remote("gh", REPO);
            (c.commit("gh"), push_to(c, at, "gh"))
        }),
        ("a fork", |c, at| {
            c.remote("fork", "fork/acme-app");
            (c.commit("fork"), push_to(c, at, "fork"))
        }),
        ("a sibling worktree", |c, at| {
            let dir = c.sibling();
            let sha = commit_in(&dir, "sibling");
            push_in(&dir, at, &["origin", &format!("HEAD:{BRANCH}"), "--force"]);
            (sha, REPO)
        }),
    ];
    for (n, (name, push)) in ways.into_iter().enumerate() {
        let (mut env, clone, old) = setup(&format!("heads-way-{n}"));
        let (pushed, repo) = push(&clone, env.now());
        let local = recent_push(&clone.dir, repo, BRANCH);
        assert_eq!(local.as_ref().map(|p| p.sha.as_str()), Some(pushed.as_str()), "{name}");
        let pin = wait::pin(None, &old, local.as_ref(), env.now());
        assert_eq!(pin.1, PinnedBy::Push, "{name}");
        let w = armed(&mut env, pin, &old, true);
        assert_eq!(synced(&mut env, &w, secs(60), &old).state, WaitState::Armed, "{name}: no move");
    }
}

/// `git push <remote> HEAD:<branch>`; the repository that remote names.
fn push_to(c: &Clone, at: Ts, remote: &str) -> &'static str {
    push_in(&c.dir, at, &[remote, &format!("HEAD:{BRANCH}"), "--force"]);
    if remote == "fork" { "fork/acme-app" } else { REPO }
}

/// A server row synced 10 s after the arm shows the old head; judged at arm + 3 min it is still no move (plan review
/// P1): the settle is measured on the row, not on now.
#[test]
fn a_row_synced_before_the_settle_is_no_move_however_late_it_is_judged() {
    let (mut env, clone, old) = setup("heads-p1");
    clone.commit("fix");
    clone.push(env.now(), &[]);
    let pin = pin_in(&env, &clone.dir, None, &old);
    let w = armed(&mut env, pin, &old, true);
    env.clock.advance(secs(10));
    let early = env.now();
    green(&mut env, &old, early);
    env.clock.advance(secs(170));
    assert_eq!(settle(&mut env, "s1", &w.id, &Fake::default()).state, WaitState::Armed);
}

/// An amend force-pushed before arming, GitHub still showing the commit it replaced: the new commit is pinned, and
/// the replaced one is no move within the settle.
#[test]
fn a_force_push_before_arming_pins_the_new_commit() {
    let (mut env, clone, _) = setup("heads-amend");
    let first = clone.commit("fix");
    clone.push(env.now().minus(secs(30)), &[]);
    clone.git(&["commit", "-q", "--amend", "-m", "fix, amended"]);
    let amended = clone.git(&["rev-parse", "HEAD"]);
    clone.push(env.now(), &["--force"]);
    let pin = pin_in(&env, &clone.dir, None, &first);
    assert_eq!(pin, (amended, PinnedBy::Push));
    let w = armed(&mut env, pin, &first, true);
    assert_eq!(synced(&mut env, &w, secs(60), &first).state, WaitState::Armed);
}

/// The waiter's own new push after arming, once GitHub showed the pin, is a move: no "own push" exception (plan
/// review P5).
#[test]
fn the_waiters_own_later_push_is_a_move() {
    let (mut env, clone, old) = setup("heads-own");
    let pin = pin_in(&env, &clone.dir, None, &old);
    let w = armed(&mut env, pin, &old, false);
    let next = clone.commit("next");
    clone.push(env.now(), &[]);
    assert_eq!(outcome(&synced(&mut env, &w, secs(5), &next)), Some("moved"));
}

/// The pin among the PR's commits the sync recorded, and a newer head: the branch moved past it, at once.
#[test]
fn a_pin_in_the_prs_commit_list_with_a_newer_head_moves_at_once() {
    let (mut env, clone, old) = setup("heads-listed");
    let mine = clone.commit("fix");
    clone.push(env.now(), &[]);
    let pin = pin_in(&env, &clone.dir, None, &old);
    let w = armed(&mut env, pin, &old, true);
    env.as_(&human(), |tx, ctx| {
        let data = json!({"repo": REPO, "sha": mine, "pr": PR});
        let key = loom::gh::sync::commit_seen_key(REPO, &mine);
        let seen = ctx.event(ty::COMMIT_SEEN).subject(format!("{REPO}@{mine}")).data(data).dedupe(key);
        ops::emit(tx, ctx, seen).map(drop)
    });
    assert_eq!(outcome(&synced(&mut env, &w, secs(5), &"e".repeat(40))), Some("moved"));
}

/// The rule itself, without git: a push GitHub shows already, or one made before the settle, is no pin.
#[test]
fn the_pin_rule() {
    let now: Ts = "2026-11-03T10:00:00Z".parse().unwrap();
    let push = |sha: &str, ago: u64| LocalPush { sha: sha.into(), at: now.minus(secs(ago)) };
    let cases: [(&str, Option<&str>, Option<LocalPush>, (&str, PinnedBy)); 5] = [
        ("GitHub alone", None, None, ("aaaaaaa1", PinnedBy::Github)),
        ("a fresh push GitHub doesn't show", None, Some(push("bbbbbbb2", 5)), ("bbbbbbb2", PinnedBy::Push)),
        ("a push GitHub shows", None, Some(push("aaaaaaa1", 5)), ("aaaaaaa1", PinnedBy::Github)),
        ("a push older than the settle", None, Some(push("bbbbbbb2", 121)), ("aaaaaaa1", PinnedBy::Github)),
        ("--head", Some("ccccccc"), Some(push("bbbbbbb2", 5)), ("ccccccc", PinnedBy::Flag)),
    ];
    for (name, flag, pushed, (head, by)) in cases {
        assert_eq!(wait::pin(flag, "aaaaaaa1", pushed.as_ref(), now), (head.to_string(), by), "{name}");
    }
    assert_eq!(HEAD_SETTLE, secs(120));
}
