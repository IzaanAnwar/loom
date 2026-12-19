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
        "main",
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
    let two = b.repo.branch("cer-2-b", "main");
    let head = commit_line(&b, S2, &two, 3, "theirs");
    seed(&b, &[pr(9, "cer-2-b", &head, PrState::Open)]);
    let (_, claims) = gate(&b, 9, &head);
    assert!(claims.is_null(), "its own takes: {claims}");

    let one = b.repo.branch("cer-1-a", "main");
    commit_line(&b, S1, &one, 30, "mine");
    let missing = "1111111111111111111111111111111111111111";
    seed(&b, &[pr(10, "cer-9-gone", missing, PrState::Open)]);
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
    let two = b.repo.branch("cer-2-b", "main");
    let theirs = commit_line(&b, S2, &two, 3, "theirs");
    seed(&b, &[pr(9, "cer-2-b", &theirs, PrState::Open)]);
    let one = b.repo.branch("cer-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "cer-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
    assert!(claims["text"].as_str().unwrap_or_default().contains("cer-2-b"), "{claims}");
    assert!(!b.events("claim.conflict").is_empty());
    seed(&b, &[pr(9, "cer-2-b", &theirs, PrState::Merged)]);
    let (_, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "the rival landed: {claims}");
}
