//! A PR borrows the shared QA slot for its pre-merge E2E and gives it back; its result is evidence.

mod common;

use std::time::Duration;

use common::*;
use loom::domain::input::EvidenceAdd;
use loom::domain::model::*;
use loom::domain::ops::lock::{self, Acquire};
use loom::error::ErrorCode;
use loom::store::Store;

const PR: &str = "https://github.com/acme/acme-app/pull/526";
const OTHER: &str = "https://github.com/acme/acme-app/pull/527";

fn borrow(env: &mut Env, who: &loom::cli::app::Caller, pr: &str, mins: u64) -> loom::error::Result<Acquire> {
    env.try_as(who, Source::Cli, |tx, ctx| {
        lock::borrow(tx, ctx, pr, Duration::from_secs(mins * 60), 100, "host-a", &|_| false)
    })
}

fn slot(env: &mut Env) -> Option<lock::QaSlot> {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db.read(|r| lock::qa_slot(r, &cfg, now)).unwrap()
}

#[test]
fn a_pr_borrows_qa_until_it_returns_it_and_others_wait() {
    let mut env = Env::new("qa-borrow");
    env.start_session("s1");
    env.start_session("s2");
    let (s1, s2) = (session("s1"), session("s2"));

    let Acquire::Got(l) = borrow(&mut env, &s1, PR, 45).unwrap() else { panic!("free") };
    assert_eq!((l.domain.as_str(), l.pr.as_deref()), ("qa", Some(PR)));
    let held = slot(&mut env).unwrap();
    assert_eq!(held.pr_label.as_deref(), Some(PR), "an unsynced PR shows as its URL");
    assert_eq!(held.session_id.as_deref(), Some("s1"));

    assert!(matches!(borrow(&mut env, &s2, OTHER, 45).unwrap(), Acquire::Held(_)), "another PR waits");
    assert!(matches!(borrow(&mut env, &s2, PR, 45).unwrap(), Acquire::Held(_)), "another session can't extend it");
    env.advance(30);
    let Acquire::Got(again) = borrow(&mut env, &s1, PR, 45).unwrap() else { panic!("its holder extends") };
    assert!(again.lease_until > l.lease_until);

    let err = env.try_as(&s2, Source::Cli, |tx, ctx| lock::give_back(tx, ctx, None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    let err = env.try_as(&s1, Source::Cli, |tx, ctx| lock::give_back(tx, ctx, Some(OTHER))).unwrap_err();
    assert!(err.message.contains("lent to"), "{}", err.message);
    env.as_(&s1, |tx, ctx| lock::give_back(tx, ctx, Some(PR)));
    assert!(slot(&mut env).is_none());
    let err = env.try_as(&s1, Source::Cli, |tx, ctx| lock::give_back(tx, ctx, None)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage);

    let Acquire::Got(_) = borrow(&mut env, &s2, OTHER, 10).unwrap() else { panic!("free again") };
    env.advance(11);
    assert!(matches!(borrow(&mut env, &s1, PR, 45).unwrap(), Acquire::Got(_)), "an expired borrow is free");
    let err = borrow(&mut env, &s1, PR, 4 * 60).err().expect("refused");
    assert_eq!(err.code, ErrorCode::Usage, "a borrow is at most 3h");
}

#[test]
fn a_running_qa_deploy_is_not_returned_and_a_borrow_is_kept_while_its_process_is_gone() {
    let mut env = Env::new("qa-run");
    env.start_session("s1");
    let s1 = session("s1");
    let claim = lock::Claim { domain: "qa", ttl: Duration::from_secs(600), pid: 7, host: "host-a", command: "deploy" };
    env.as_(&s1, |tx, ctx| lock::try_acquire(tx, ctx, &claim, &|_| true));
    let err = env.try_as(&s1, Source::Cli, |tx, ctx| lock::give_back(tx, ctx, None)).unwrap_err();
    assert!(err.message.contains("lock run qa"), "{}", err.message);
    assert!(
        matches!(borrow(&mut env, &s1, PR, 45).unwrap(), Acquire::Got(_)),
        "a lock run whose process died is reclaimed"
    );

    let other = lock::Claim { domain: "qa", ttl: Duration::from_secs(600), pid: 8, host: "host-a", command: "deploy" };
    let got = env.as_(&s1, |tx, ctx| lock::try_acquire(tx, ctx, &other, &|_| false));
    assert!(matches!(got, Acquire::Held(_)), "a borrow holds by its lease, not a process");
}

/// A lease whose loom was killed is never renewed, but while its command still runs here it is in use: it is not
/// taken when it runs out, and counts as held. Once the command is gone it is free.
#[test]
fn an_expired_lease_whose_command_still_runs_is_kept() {
    let mut env = Env::new("qa-expired-alive");
    env.start_session("s1");
    let s1 = session("s1");
    let first = lock::Claim { domain: "qa", ttl: Duration::from_secs(60), pid: 7, host: "host-a", command: "deploy" };
    env.as_(&s1, |tx, ctx| lock::try_acquire(tx, ctx, &first, &|_| true));
    env.as_(&s1, |tx, _| lock::set_child(tx, "qa", 7, "host-a", 70));
    env.advance(2);
    let second = lock::Claim { domain: "qa", ttl: Duration::from_secs(60), pid: 8, host: "host-a", command: "deploy" };
    let running = |l: &loom::domain::model::Lock| l.child_pid == Some(70);
    let got = env.as_(&s1, |tx, ctx| lock::try_acquire(tx, ctx, &second, &running));
    assert!(matches!(got, Acquire::Held(_)), "its command still runs, so the lease is in use");
    let live = env.as_(&s1, |tx, ctx| lock::held_live(&*tx, "qa", ctx.now, &running));
    assert_eq!(live.len(), 1, "and counts as held");
    let got = env.as_(&s1, |tx, ctx| lock::try_acquire(tx, ctx, &second, &|_| false));
    assert!(matches!(got, Acquire::Got(_)), "free once the command is gone");
    // A command that runs on past the ceiling (a daemon left in its group) no longer keeps the lease.
    env.as_(&s1, |tx, _| lock::set_child(tx, "qa", 8, "host-a", 80));
    env.advance(lock::COMMAND_CEILING.as_secs() / 60 + 1);
    let third = lock::Claim { domain: "qa", ttl: Duration::from_secs(60), pid: 9, host: "host-a", command: "deploy" };
    let still = |l: &loom::domain::model::Lock| l.child_pid == Some(80);
    let got = env.as_(&s1, |tx, ctx| lock::try_acquire(tx, ctx, &third, &still));
    assert!(matches!(got, Acquire::Got(_)), "reclaimable past the ceiling");
}

#[test]
fn pre_merge_e2e_evidence_needs_the_template() {
    let mut env = Env::new("qa-evidence");
    let w = env.work("Email security");
    let add = |env: &mut Env, body: &str| {
        let input = EvidenceAdd {
            work_id: w.clone(),
            kind: EvidenceKind::PreMergeE2e,
            proof_n: None,
            revision: None,
            reference: Some("app#526".into()),
            body_md: body.into(),
            ok: true,
            flags: vec![],
        };
        env.try_as(&human(), Source::Cli, |tx, ctx| loom::domain::ops::evidence::add(tx, ctx, &input))
    };
    let err = add(&mut env, include_str!("../../templates/pre-merge-e2e.md")).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    let e = add(
        &mut env,
        "Revision: 5195192bbbb\nPR: app#526\nImage: app:5195192\nSpecs: email-security on rel-chromium\nResult: 14 passed\nRun: https://x/1\n",
    )
    .unwrap();
    assert_eq!(e.revision.as_deref(), Some("5195192bbbb"));
}
