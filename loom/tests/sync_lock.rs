//! A GitHub sync holds loom's write lock briefly: a CI wait's refresh runs no git under it, one PR's write stays
//! under a second on a store of thousands of PRs, and a sync of many PRs writes them in short steps.

#![cfg(feature = "test-fault")]

mod common;

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use common::*;
use loom::domain::input::EvidenceAdd;
use loom::domain::model::*;
use loom::domain::ops;
use loom::gh::node::Response;
use loom::gh::{cmd, pipeline, prs, sync};
use loom::store::{EventQuery, PrQuery, Store};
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

/// A CI wait's refresh runs no git and fetches nothing while it holds the write lock: what the write asks of GitHub's
/// commits is fetched after it, off the lock, and a read before it (`sync::warm`) answers it ahead.
#[test]
fn a_wait_refresh_runs_no_git_under_the_write_lock() {
    let mut env = Env::new("sync-lock-no-git");
    let (first, head) = clone(&env);
    // "GitHub" is the clone itself; a test build keeps its throwaway fetch folders beside it.
    let remote = env.dir.join("clones").join("acme-app");
    env.cfg.gh.git_remote = Some(remote.to_string_lossy().into_owned());
    let probes = std::path::PathBuf::from(format!("{}.probes", remote.display()));
    let base = git(&remote, &["rev-parse", "main"]);
    let work = env.work("Invoices");
    // The PR's base commit in full, as GitHub gives it: only a question of full ids is asked of GitHub.
    let on_base = |head: &str| {
        let mut n = node(7, &work, head);
        n["baseRefOid"] = json!(base);
        response(vec![n])
    };
    refresh(&mut env, &on_base(&first), 7);
    // A review of the PR's first head: once the PR moves on, the merge check asks whether the new head carries it.
    let review = EvidenceAdd {
        work_id: work.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(first),
        reference: Some(url(7)),
        body_md: "no findings".into(),
        ok: true,
        flags: Vec::new(),
    };
    env.as_(&human(), |tx, ctx| ops::evidence::add(tx, ctx, &review));
    let resp = on_base(&head);
    let before = cmd::git_runs_here();
    refresh(&mut env, &resp, 7);
    assert_eq!(cmd::git_runs_here(), before, "the write ran git under the lock");
    assert!(!probes.exists(), "the write fetched from GitHub under the lock");
    let (cfg, now) = (env.cfg.clone(), env.now());
    loom::gh::heads::answer_pending(&cfg);
    assert!(probes.exists(), "what the write asked is fetched after it");

    let memo = cmd::git_memo();
    env.db_read(|r| sync::warm(r, &cfg, &resp, now));
    let before = cmd::git_runs_here();
    refresh(&mut env, &resp, 7);
    assert_eq!(cmd::git_runs_here(), before, "after the read before it, the write ran git under the lock");
    drop(memo);
}

/// One PR's write stays under a second on a store with as many PRs as a busy owner's.
#[test]
fn one_pr_write_holds_the_lock_under_a_second_in_a_large_store() {
    let mut env = Env::new("sync-lock-timing");
    let work = env.work("Invoices");
    let me = env.cfg.me.id.clone();
    let at = env.now();
    env.as_(&human(), |tx, _| {
        for n in 1000..3000u32 {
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
        }
        Ok(())
    });
    let resp = response(vec![node(7, &work, "1234567abcd")]);
    refresh(&mut env, &resp, 7);
    let held = refresh(&mut env, &resp, 7);
    println!("one PR's write among 2000 PRs held the lock {held:?}");
    assert!(held < Duration::from_secs(1), "one PR's write held the lock {held:?}");
}

/// A full sync's plan and its read of `nodes`, fetched now.
fn full_read(env: &mut Env, nodes: Vec<Value>) -> (pipeline::Plan, pipeline::Fetched) {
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
    (plan, f)
}

fn twelve(work: &str) -> Vec<Value> {
    (1..=12).map(|n| node(n, work, &format!("{n:07}abc"))).collect()
}

fn open_prs(env: &mut Env) -> Vec<Pr> {
    env.db_read(|r| r.prs(&PrQuery { states: vec![PrState::Open], ..Default::default() }))
}

/// What a sync left in the store: its PR rows and the kind and subject of each event, in order.
fn stored(env: &mut Env) -> (Value, Vec<(String, Option<String>)>) {
    let rows = serde_json::to_value(open_prs(env)).unwrap();
    let events = env.db_read(|r| r.events(&EventQuery::default()));
    (rows, events.into_iter().map(|e| (e.kind, e.subject)).collect())
}

/// A sync of many PRs writes them in steps, one PR whole in each, and leaves what one write of them all leaves.
#[test]
fn a_sync_in_steps_leaves_what_one_write_leaves() {
    let mut stepped = Env::new("sync-lock-steps");
    let work = stepped.work("Invoices");
    let (plan, f) = full_read(&mut stepped, twelve(&work));
    let mut writes = 0;
    let mut write = |step: pipeline::Step| {
        writes += 1;
        stepped.try_as(&human(), Source::Sync, |tx, ctx| step(tx, ctx))
    };
    let in_steps = pipeline::apply_steps_every(&mut write, &plan, f, Duration::ZERO).unwrap();
    assert_eq!(writes, 1 + 12 + 1, "a first write, one per PR, and a last one");

    let mut whole = Env::new("sync-lock-whole");
    let same = whole.work("Invoices");
    assert_eq!(same, work);
    let (plan, f) = full_read(&mut whole, twelve(&work));
    let at_once = whole.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &plan, f)).unwrap();

    assert_eq!(in_steps.prs, at_once.prs, "the same report");
    assert_eq!(in_steps.health.ok_at, at_once.health.ok_at, "both count as read");
    assert!(in_steps.health.ok_at.is_some());
    assert_eq!(stored(&mut stepped), stored(&mut whole), "the same rows and events");
}

/// A sync that stops part way leaves the PRs it wrote whole, the rest unwritten, and the sync not counted as read.
#[test]
fn a_sync_stopped_part_way_leaves_each_pr_whole_and_is_not_read() {
    let mut env = Env::new("sync-lock-stopped");
    let work = env.work("Invoices");
    let (plan, f) = full_read(&mut env, twelve(&work));
    let mut writes = 0;
    let mut write = |step: pipeline::Step| {
        writes += 1;
        // The first write, then PRs 1 to 4; the write of PR 5 finds the database gone.
        if writes == 6 {
            return Err(loom::error::Error::internal("the database stopped"));
        }
        env.try_as(&human(), Source::Sync, |tx, ctx| step(tx, ctx))
    };
    assert!(pipeline::apply_steps_every(&mut write, &plan, f, Duration::ZERO).is_err());
    let numbers: Vec<i64> = open_prs(&mut env).iter().map(|p| p.number).collect();
    assert_eq!(numbers.len(), 4, "{numbers:?}");
    assert!(numbers.iter().all(|n| (1..=4).contains(n)), "{numbers:?}");
    let health = env.db_read(pipeline::SyncHealth::read);
    assert!(health.ok_at.is_none(), "an unfinished sync is not a read: the next one is full again");
}

/// A newer read of one PR written between a full sync's steps stands: the older full read never overwrites it.
#[test]
fn a_newer_pr_write_between_steps_stands() {
    let mut env = Env::new("sync-lock-between");
    let work = env.work("Invoices");
    let (plan, f) = full_read(&mut env, twelve(&work));
    let mut newer = node(5, &work, "0000005abc");
    newer["title"] = json!("change 5, renamed");
    let newer = response(vec![newer]);
    let mut writes = 0;
    let mut write = |step: pipeline::Step| {
        writes += 1;
        if writes == 5 {
            refresh(&mut env, &newer, 5);
        }
        env.try_as(&human(), Source::Sync, |tx, ctx| step(tx, ctx))
    };
    pipeline::apply_steps_every(&mut write, &plan, f, Duration::ZERO).unwrap();
    let row = env.db_read(|r| r.pr(&url(5))).unwrap();
    assert_eq!(row.title.as_deref(), Some("change 5, renamed"));
    assert_eq!(open_prs(&mut env).len(), 12);
}
