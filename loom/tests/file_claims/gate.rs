//! The integration gate (plan r7 §4): `loom gate check --before merge` judges the PR's net change against every
//! other live reservation and open PR on its files, for exactly the head it pins, and refuses with exit 5 while git
//! can't merge them.

use std::path::Path;
use std::process::Command;

use loom::domain::model::*;
use loom::store::Store;

use super::bench::{S1, S2};
use super::hooks::{BIN, Bench};
use super::repo::{FILE, git};

fn pr(n: u32, head: &str, sha: &str, state: PrState) -> Pr {
    let t = |s: &str| s.parse().unwrap();
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/acme-app/pull/{n}"),
        repo: "acme/acme-app".into(),
        number: n.into(),
        author_id: None,
        branch: Some(head.into()),
        base: Some("main".into()),
        work_id: None,
        title: Some(format!("PR {n}")),
        state,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: serde_json::Value::Array(vec![]),
        head_sha: Some(sha.into()),
        merge_sha: None,
        opened_at: Some(t("2026-11-06T08:00:00Z")),
        merged_at: (state == PrState::Merged).then(|| t("2026-11-06T09:30:00Z")),
        synced_at: t("2026-11-06T09:00:00Z"),
        detail: PrDetail { files: vec![FILE.into()], ..Default::default() },
    }
}

fn seed(b: &Bench, prs: &[Pr]) {
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    db.write(|tx| {
        for p in prs {
            tx.upsert_pr(p)?;
        }
        Ok(())
    })
    .unwrap();
}

/// The gate's verdict for PR `n` at `head`, run in the clone: its exit and its `claims` part.
fn gate(b: &Bench, n: u32, head: &str) -> (i32, serde_json::Value) {
    gate_on(b, n, head, "main")
}

fn gate_on(b: &Bench, n: u32, head: &str, base: &str) -> (i32, serde_json::Value) {
    let mut c = Command::new(BIN);
    b.env(&mut c);
    c.current_dir(&b.repo.root).env("LOOM_NOW", b.clock.borrow().as_str()).args([
        "--json",
        "gate",
        "check",
        "--before",
        "merge",
        "--pr",
        &format!("https://github.com/acme/acme-app/pull/{n}"),
        "--head",
        head,
        "--base",
        base,
    ]);
    let out = c.output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.code().unwrap_or(-1), v["claims"].clone())
}

fn commit_line(b: &Bench, who: super::bench::Who, dir: &Path, n: usize, text: &str) -> String {
    super::bench::sed(dir, n, text);
    b.bash(who, dir, &format!("git commit -qam {text}"));
    git(dir, &["rev-parse", "HEAD"])
}

/// T28 (Q9): a builder's own reservations on its PR's head branch never refuse that PR; a head the clone lacks,
/// with a rival on its files, refuses as unreadable and names the fetch.
#[test]
fn the_gate_skips_the_prs_own_branch_and_names_a_missing_head() {
    let b = Bench::new("gate-own");
    let two = b.repo.branch("item-2-b", "main");
    let head = commit_line(&b, S2, &two, 3, "theirs");
    seed(&b, &[pr(9, "item-2-b", &head, PrState::Open)]);
    let (_, claims) = gate(&b, 9, &head);
    assert!(claims.is_null(), "its own takes: {claims}");

    let one = b.repo.branch("item-1-a", "main");
    commit_line(&b, S1, &one, 30, "mine");
    let missing = "1111111111111111111111111111111111111111";
    seed(&b, &[pr(10, "item-9-gone", missing, PrState::Open)]);
    let (code, claims) = gate(&b, 10, missing);
    assert_eq!(code, 5);
    assert_eq!(claims["reason"], "unreadable", "{claims}");
    assert!(claims["text"].as_str().unwrap_or_default().contains("fetch"), "{claims}");
}

/// T28/T29 (Q8): a PR that conflicts with a live rival is refused (exit 5, the rival named); once the rival's PR
/// merged, the gate passes whatever conflict reports remain.
#[test]
fn the_gate_refuses_a_conflict_until_the_rival_lands() {
    let b = Bench::new("gate-conflict");
    let two = b.repo.branch("item-2-b", "main");
    let theirs = commit_line(&b, S2, &two, 3, "theirs");
    seed(&b, &[pr(9, "item-2-b", &theirs, PrState::Open)]);
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
    assert!(claims["text"].as_str().unwrap_or_default().contains("item-2-b"), "{claims}");
    assert!(!b.events("claim.conflict").is_empty());
    seed(&b, &[pr(9, "item-2-b", &theirs, PrState::Merged)]);
    let (_, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "the rival landed: {claims}");
}

/// K11: a base this clone lacks (never fetched, or pruned after the lower PR of a stack merged) is never taken as
/// "no base": the gate names the fetch, and never judges the head's whole history.
#[test]
fn the_gate_names_the_fetch_for_a_base_the_clone_lacks() {
    let b = Bench::new("gate-no-base");
    let two = b.repo.branch("item-2-b", "main");
    let theirs = commit_line(&b, S2, &two, 3, "theirs");
    seed(&b, &[pr(9, "item-2-b", &theirs, PrState::Open)]);
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 30, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate_on(&b, 10, &mine, "item-9-gone");
    assert_eq!((code, claims["reason"].as_str()), (5, Some("unreadable")), "{claims}");
    let text = claims["text"].as_str().unwrap_or_default();
    assert!(text.contains("git fetch origin item-9-gone"), "{text}");
    let (_, claims) = gate_on(&b, 10, &mine, "main");
    assert!(claims.is_null(), "with its base, its own change is clean: {claims}");
}

/// K4 at an edit: a branch stacked on another (its PR into the other's branch, at any depth) lands after it and
/// rebases on it, so neither side's edit is refused for the other's change. Without the stack the same edit is.
#[test]
fn a_stacked_pair_never_refuses_each_others_edits() {
    let b = Bench::new("stack-edit");
    let one = b.repo.branch("item-1-a", "main");
    let a1 = commit_line(&b, S1, &one, 3, "a1");
    let two = b.repo.branch("item-2-b", "item-1-a");
    let now = super::hooks::NOW;
    assert_eq!(b.write_at(now, "s2", &two, "b1", &super::bench::id()), None);
    assert!(b.write_at(now, "s1", &one, "a2", &super::bench::id()).is_some(), "not stacked yet: refused");
    let top = Pr { base: Some("item-3-c".into()), ..pr(21, "item-2-b", &a1, PrState::Open) };
    let middle = Pr { base: Some("item-1-a".into()), ..pr(22, "item-3-c", &a1, PrState::Open) };
    seed(&b, &[pr(20, "item-1-a", &a1, PrState::Open), top, middle]);
    assert_eq!(b.write_at(now, "s1", &one, "a2", &super::bench::id()), None, "stacked two deep: settled");
}

/// A rival branch that merged the PR and moved on is judged at its tip, not at an older reservation.
#[test]
fn a_rival_that_merged_the_pr_and_moved_on_is_no_conflict() {
    let b = Bench::new("gate-moved-on");
    let first = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &first, 3, "theirs");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    git(&b.repo.root, &["worktree", "remove", "--force", first.to_str().unwrap()]);
    let name = format!("{}-again", b.repo.root.file_name().unwrap().to_string_lossy());
    let second = b.repo.root.with_file_name(name);
    git(&b.repo.root, &["worktree", "add", "-q", second.to_str().unwrap(), "item-2-b"]);
    let second = std::fs::canonicalize(second).unwrap();
    b.bash(S2, &second, "git merge -q -s ours --no-edit item-1-a");
    commit_line(&b, S2, &second, 30, "later");
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "exit {code}: {claims}");
}
