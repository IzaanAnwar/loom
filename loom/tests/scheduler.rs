mod common;

use std::time::Duration;

use common::*;
use loom::domain::model::*;
use loom::domain::ops::{self, lock, queue};
use loom::store::Store;

fn claim(pid: i64) -> lock::Claim<'static> {
    lock::Claim { domain: "heavy", ttl: Duration::from_secs(600), pid, host: "host-a", command: "cargo test" }
}

fn turn(env: &mut Env, pid: i64, priority: i64) -> Result<i64, (usize, usize)> {
    let c = claim(pid);
    env.as_(&human(), |tx, ctx| lock::acquire_in_turn(tx, ctx, &c, priority, &|_| true))
        .map(|l| l.pid)
        .map_err(|(_, p)| (p.position, p.of))
}

/// Runs waiting for one Cargo target folder take it in turn: the first come, release-blocking work ahead of it, and a
/// waiter that asks more often never jumps the queue, so none starves. Each folder has its own queue.
#[test]
fn runs_wait_for_a_target_folder_in_turn() {
    let mut env = Env::new("scheduler-target");
    let folder = lock::target_queue("/c/acme-0a1b2c3d-rust");
    let ahead = |env: &mut Env, pid: i64, priority: i64, queue: &str| {
        let c = lock::Claim { domain: queue, ttl: Duration::ZERO, pid, host: "host-a", command: "cargo test" };
        env.as_(&human(), |tx, ctx| lock::ahead_in_queue(tx, ctx, &c, priority, &|_| true))
    };
    assert_eq!(ahead(&mut env, 1, 0, &folder), 0, "the first waiter is next");
    env.advance(1);
    assert_eq!(ahead(&mut env, 2, 0, &folder), 1);
    for _ in 0..5 {
        assert_eq!(ahead(&mut env, 2, 0, &folder), 1, "asking again and again keeps its place behind the first");
    }
    assert_eq!(ahead(&mut env, 3, 1, &folder), 0, "release-blocking work goes first");
    assert_eq!(ahead(&mut env, 1, 0, &folder), 1);
    assert_eq!(ahead(&mut env, 9, 0, &lock::target_queue("/c/other-0a1b2c3d-rust")), 0, "another folder's queue");
    env.as_(&human(), |tx, _| lock::leave_queue(tx, &folder, 3, "host-a"));
    assert_eq!(ahead(&mut env, 1, 0, &folder), 0, "next once the one before took the folder");
    assert_eq!(ahead(&mut env, 2, 0, &folder), 1);
    // A waiter that stopped asking leaves the queue.
    env.advance(3);
    assert_eq!(ahead(&mut env, 2, 0, &folder), 0);
}

#[test]
fn heavy_runs_queue_in_turn_with_release_blocking_work_first() {
    let mut env = Env::new("scheduler-turn");
    // loom.toml ships two heavy slots.
    assert_eq!(turn(&mut env, 1, 0), Ok(1));
    assert_eq!(turn(&mut env, 2, 0), Ok(2));
    assert_eq!(turn(&mut env, 3, 0), Err((1, 1)));
    env.advance(1);
    assert_eq!(turn(&mut env, 4, 0), Err((2, 2)));
    assert_eq!(turn(&mut env, 5, 1), Err((1, 3)), "release-blocking work goes to the front");
    assert_eq!(turn(&mut env, 3, 0), Err((2, 3)), "a waiter keeps its place behind it");
    env.as_(&human(), |tx, ctx| lock::release(tx, ctx, "heavy", 1, "host-a", Some(0), None));
    assert_eq!(turn(&mut env, 3, 0), Err((2, 3)), "a freed slot goes to the head of the queue, not whoever asks");
    assert_eq!(turn(&mut env, 5, 1), Ok(5));
    assert_eq!(turn(&mut env, 3, 0), Err((1, 2)));
    // A waiter that stopped asking leaves the queue.
    env.advance(3);
    assert_eq!(turn(&mut env, 4, 0), Err((1, 1)));
}

#[test]
fn the_eta_comes_from_measured_holds() {
    let mut env = Env::new("scheduler-eta");
    for pid in 10..14 {
        assert_eq!(turn(&mut env, pid, 0).unwrap(), pid);
        env.advance(4);
        env.as_(&human(), |tx, ctx| lock::release(tx, ctx, "heavy", pid, "host-a", Some(0), None));
    }
    assert_eq!(env.db.read(|r| lock::typical_hold(r, "heavy")).unwrap(), Some(240));
}

#[test]
fn a_pass_on_the_same_tree_is_remembered_until_the_cache_ttl() {
    let mut env = Env::new("scheduler-cache");
    let c = CachedRun {
        key: "k1".into(),
        tree: "abc123".into(),
        command: "cargo test".into(),
        dir: "/w/loom".into(),
        ms: 61_000,
        at: env.now(),
    };
    env.as_(&human(), |tx, _| lock::remember_pass(tx, &c));
    let hit = |env: &mut Env| {
        let (now, cfg) = (env.now(), env.cfg.clone());
        env.db.read(|r| lock::cached(r, &human().resolve(r, &cfg, now, Source::Cli)?, "k1")).unwrap()
    };
    assert_eq!(hit(&mut env).map(|h| h.tree), Some("abc123".into()));
    env.advance(25 * 60);
    assert!(hit(&mut env).is_none(), "older than scheduler.cache_ttl");
}

#[test]
fn a_session_withdraws_its_queued_start_and_a_handoff_drops_the_senders() {
    let mut env = Env::new("scheduler-drop");
    env.start_session("s1");
    env.start_session("s2");
    let queue_on = |env: &mut Env, title: &str| {
        let w = env.work(title);
        let mut input = start(&w);
        input.queue = true;
        input.session_id = Some("s1".into());
        let r = env.as_(&session("s1"), |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap();
        (w, r)
    };
    for t in ["a", "b", "c"] {
        assert_eq!(queue_on(&mut env, t).1.exec_state, ExecState::Running);
    }
    let (_, mine) = queue_on(&mut env, "queued, withdrawn");
    let (handed, theirs) = queue_on(&mut env, "queued, handed off");
    assert_eq!((mine.exec_state, theirs.exec_state), (ExecState::Queued, ExecState::Queued));
    assert!(
        env.try_as(&session("s2"), Source::Cli, |tx, ctx| queue::drop_queued(tx, ctx, &mine.id)).is_err(),
        "not another's"
    );
    assert_eq!(env.as_(&session("s1"), |tx, ctx| queue::drop_queued(tx, ctx, &mine.id)), 1);
    assert_eq!(env.run(&mine.id).exec_state, ExecState::Killed);
    assert_eq!(env.as_(&session("s2"), |tx, ctx| queue::drop_for_handoff(tx, ctx, "s1", &handed)), 1);
    assert_eq!(env.run(&theirs.id).exec_state, ExecState::Killed);
}

mod evidence {
    use super::*;
    use loom::domain::event::NewEvent;
    use loom::domain::input::EvidenceAdd;
    use loom::domain::ops::evidence;

    fn review(work: &str, rev: &str) -> EvidenceAdd {
        EvidenceAdd {
            work_id: work.into(),
            kind: EvidenceKind::Review,
            proof_n: None,
            revision: Some(rev.into()),
            reference: None,
            body_md: "reviewed".into(),
            ok: true,
            flags: vec![],
        }
    }

    /// A ULID typed for a SHA is refused even before loom knows a commit, and a short SHA
    /// is stored as the full head it names.
    #[test]
    fn a_revision_is_a_sha_and_a_short_one_is_stored_in_full() {
        let mut env = Env::new("evidence-short-sha");
        let w = env.work("Reviewed work");
        let typo = env.try_as(&human(), Source::Cli, |tx, ctx| evidence::add(tx, ctx, &review(&w, "01M6VYQTM3X7")));
        assert_eq!(typo.unwrap_err().exit, 2);
        let full = "abcdef1234567890abcdef1234567890abcdef12";
        let wid = w.clone();
        env.emit(&human(), Source::Hook, |ctx| {
            NewEvent::new("git.commit", &ctx.actor.id, Source::Hook)
                .work(Some(&wid))
                .subject(full)
                .data(serde_json::json!({}))
        });
        let e = env.as_(&human(), |tx, ctx| evidence::add(tx, ctx, &review(&w, "ABCDEF1")));
        assert_eq!(e.revision.as_deref(), Some(full));
    }

    #[test]
    fn a_revision_must_be_a_commit_of_the_item_and_a_wrong_entry_is_superseded() {
        let mut env = Env::new("evidence-revision");
        let w = env.work("Reviewed work");
        // Nothing known yet: any well-formed sha is taken.
        env.as_(&human(), |tx, ctx| evidence::add(tx, ctx, &review(&w, "1111111")));
        let wid = w.clone();
        env.emit(&human(), Source::Hook, |ctx| {
            NewEvent::new("git.commit", &ctx.actor.id, Source::Hook)
                .work(Some(&wid))
                .subject("abcdef1")
                .data(serde_json::json!({}))
        });
        let wrong = env.try_as(&human(), Source::Cli, |tx, ctx| evidence::add(tx, ctx, &review(&w, "abcdee9")));
        let msg = wrong.unwrap_err().message;
        assert!(msg.contains("nearest is abcdef1"), "{msg}");
        assert!(env.try_as(&human(), Source::Cli, |tx, ctx| evidence::add(tx, ctx, &review(&w, "not-a-sha"))).is_err());
        let ok = env.as_(&human(), |tx, ctx| evidence::add(tx, ctx, &review(&w, "abcdef1")));
        let all = env.db.read(|r| r.evidence(&w)).unwrap();
        assert_eq!(all.len(), 2);
        let first = all.iter().find(|e| e.revision.as_deref() == Some("1111111")).unwrap().id.clone();
        let fixed = env.as_(&human(), |tx, ctx| evidence::supersede(tx, ctx, &first, &review(&w, "abcdef1")));
        let mut all: Vec<String> = env.db.read(|r| r.evidence(&w)).unwrap().into_iter().map(|e| e.id).collect();
        let mut want = vec![ok.id.clone(), fixed.id.clone()];
        all.sort();
        want.sort();
        assert_eq!(all, want, "the wrong entry stops counting");
        assert!(env.db.read(|r| r.evidence_item(&first)).unwrap().is_some(), "and is never deleted");
        assert!(
            env.try_as(&human(), Source::Cli, |tx, ctx| evidence::supersede(tx, ctx, &first, &review(&w, "abcdef1")))
                .is_err()
        );
    }
}

#[test]
fn a_dead_holder_frees_its_slot_for_the_head_of_the_queue_at_once() {
    let mut env = Env::new("scheduler-dead");
    assert_eq!(turn(&mut env, 1, 0), Ok(1));
    assert_eq!(turn(&mut env, 2, 0), Ok(2));
    let c = claim(3);
    let got = env.as_(&human(), |tx, ctx| lock::acquire_in_turn(tx, ctx, &c, 0, &|l| l.pid != 1));
    assert_eq!(got.map(|l| l.pid).ok(), Some(3), "pid 1 is gone: its slot is reclaimed, not held until its lease ends");
}
