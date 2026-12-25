//! A GitHub sync holds loom's write lock briefly: a CI wait's refresh runs no git under it, one PR's write stays
//! under a second on a store of thousands of PRs, and a sync of many PRs writes them in short steps.

mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::input::EvidenceAdd;
use loom::domain::model::*;
use loom::domain::ops;
use loom::gh::node::Response;
use loom::gh::{cmd, pipeline, prs, sync};
use loom::store::{PrQuery, Store};
use serde_json::{Value, json};

fn url(number: u32) -> String {
    format!("https://github.com/acme/acme-app/pull/{number}")
}

/// Open PR `number` of the owner's on `work` at `head`, as GitHub's GraphQL shows it.
fn node(number: u32, work: &str, head: &str) -> Value {
    json!({
        "repository": {"nameWithOwner": "acme/acme-app", "databaseId": 101},
        "id": format!("PR_{number}"), "baseRefOid": "ba5e0000",
        "number": number, "title": format!("change {number}"), "url": url(number), "state": "OPEN",
        "isDraft": false, "createdAt": "2026-11-03T09:00:00Z", "mergedAt": null, "closedAt": null,
        "body": format!("Work: {work}"), "headRefName": format!("{}-change-{number}", work.to_lowercase()),
        "headRefOid": head, "baseRefName": "main", "author": {"login": "owner-login", "__typename": "User"},
        "mergeCommit": null, "reviewDecision": null, "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": head, "tree": {"oid": "7ree"}, "statusCheckRollup": null}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": [{"path": "src/lib.rs", "changeType": "MODIFIED"}]},
        "baseRef": {"branchProtectionRule": null}, "restarts": {"nodes": []},
        "updatedAt": "2026-11-03T09:30:00Z", "changedFiles": 1
    })
}

fn response(nodes: Vec<Value>) -> Response {
    serde_json::from_value(json!({"data": {"open": {"nodes": nodes}}})).unwrap()
}

/// A refresh of PR `number` read a minute later, as a CI wait writes it.
fn refresh(env: &mut Env, resp: &Response, number: u32) -> Duration {
    env.advance(1);
    let at = env.now();
    let started = Instant::now();
    env.as_(&human(), |tx, ctx| sync::apply(tx, ctx, resp, &Default::default(), at, Some(&url(number))));
    started.elapsed()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The owner's clone of acme-app: `main` as its remote has it, and a branch of two commits on it. Their shas,
/// oldest first.
fn clone(env: &Env) -> (String, String) {
    let dir = env.dir.join("clones").join("acme-app");
    std::fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "base"]);
    git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(&dir, &["switch", "-q", "-c", "change"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let first = git(&dir, &["rev-parse", "HEAD"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "second"]);
    (first, git(&dir, &["rev-parse", "HEAD"]))
}

/// A CI wait's refresh reads the clones before its write, so the write runs no git while it holds the lock.
#[test]
fn a_wait_refresh_runs_no_git_under_the_write_lock() {
    let mut env = Env::new("sync-lock-no-git");
    let (first, head) = clone(&env);
    let work = env.work("Invoices");
    let resp = response(vec![node(7, &work, &head)]);
    refresh(&mut env, &resp, 7);
    // A review of the branch's first commit: the merge check asks the clone whether the head carries it.
    let review = EvidenceAdd {
        work_id: work.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(first),
        reference: None,
        body_md: "no findings".into(),
        ok: true,
        flags: Vec::new(),
    };
    env.as_(&human(), |tx, ctx| ops::evidence::add(tx, ctx, &review));

    let (cfg, now) = (env.cfg.clone(), env.now());
    let memo = cmd::git_memo();
    env.db_read(|r| sync::warm(r, &cfg, &resp, now));
    let before = cmd::git_runs_here();
    refresh(&mut env, &resp, 7);
    assert_eq!(cmd::git_runs_here(), before, "the write ran git under the lock");
    drop(memo);

    let before = cmd::git_runs_here();
    refresh(&mut env, &resp, 7);
    assert!(cmd::git_runs_here() > before, "without the read before it, the write reads the clone itself");
}

/// One PR's write stays under a second on a store of thousands of PRs and their events.
#[test]
fn one_pr_write_holds_the_lock_under_a_second_in_a_large_store() {
    let mut env = Env::new("sync-lock-timing");
    let work = env.work("Invoices");
    let me = env.cfg.me.id.clone();
    let at = env.now();
    env.as_(&human(), |tx, ctx| {
        for n in 1000..4000u32 {
            let state = if n % 2 == 0 { "open" } else { "merged" };
            let pr: Pr = serde_json::from_value(json!({
                "url": url(n), "repo": "acme/acme-app", "number": n, "author_id": me, "branch": format!("change-{n}"),
                "base": "main", "work_id": work, "title": format!("change {n}"), "state": state, "review": "none",
                "awaiting": "none", "review_rounds": 0, "ci": "success", "checks": [],
                "head_sha": format!("{n:07}aa"), "merge_sha": null, "opened_at": at, "merged_at": null,
                "synced_at": at, "detail": {}
            }))
            .unwrap();
            tx.upsert_pr(&pr)?;
            let ev = NewEvent::new(ty::PR_OPENED, sync::ACTOR, Source::Sync).work(Some(&work)).subject(url(n));
            ops::emit(tx, ctx, ev.dedupe(format!("seed:{n}")))?;
        }
        Ok(())
    });
    let resp = response(vec![node(7, &work, "1234567abcd")]);
    refresh(&mut env, &resp, 7);
    let held = refresh(&mut env, &resp, 7);
    println!("one PR's write among 3000 PRs held the lock {held:?}");
    assert!(held < Duration::from_secs(1), "one PR's write held the lock {held:?}");
}

/// A sync of many PRs writes them in steps, each PR whole in one, and ends as one write of them all would.
#[test]
fn a_sync_of_many_prs_writes_them_in_steps() {
    let mut env = Env::new("sync-lock-steps");
    let work = env.work("Invoices");
    let nodes = (1..=12).map(|n| node(n, &work, &format!("{n:07}abc"))).collect();
    let (cfg, now) = (env.cfg.clone(), env.now());
    let plan = env.db.read(|r| pipeline::plan(r, &cfg, now)).unwrap();
    let mut got = prs::Got::from(response(nodes));
    got.stats.listed = 12;
    let f = pipeline::Fetched {
        renames: Default::default(),
        at: env.now(),
        prs: Ok(got),
        lineage: None,
        tags: vec![],
        threads: vec![],
        contained: vec![],
        releases: vec![],
        required: vec![],
    };
    let mut writes = 0;
    let mut write = |step: pipeline::Step| {
        writes += 1;
        env.try_as(&human(), Source::Sync, |tx, ctx| step(tx, ctx))
    };
    let all = pipeline::apply_steps_every(&mut write, &plan, f, Duration::ZERO).unwrap();
    assert_eq!(writes, 1 + 12 + 1, "a first write, one per PR, and a last one");
    assert_eq!(all.prs.as_ref().map(|r| r.prs_seen), Some(12));
    assert!(all.health.ok_at.is_some(), "the sync counts as read");
    let open = env.db_read(|r| r.prs(&PrQuery { states: vec![PrState::Open], ..Default::default() }));
    assert_eq!(open.len(), 12);
}
