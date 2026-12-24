//! The integration gate (plan r7 §4): `loom gate check --before merge` judges the PR's net change against every
//! other live reservation and open PR on its files, for exactly the head it pins, and refuses with exit 5 while git
//! can't merge them.

use std::path::Path;
use std::process::Command;

use loom::domain::model::*;
use loom::store::Store;

use super::bench::{S1, S2};
use super::hooks::{BIN, Bench};
use super::repo::{FILE, git, numbered, with_line_of};

/// A second file, so a rival can share one file with a PR and not another.
const OTHER: &str = "src/lib.rs";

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
    gate_as(b, None, n, head, base)
}

/// The gate run by session `sid`, or from the owner's terminal.
fn gate_as(b: &Bench, sid: Option<&str>, n: u32, head: &str, base: &str) -> (i32, serde_json::Value) {
    let mut c = Command::new(BIN);
    b.stand_in(&mut c);
    if let Some(sid) = sid {
        c.env("LOOM_SESSION", sid);
    }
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
    seed(&b, &[pr_into(9, "item-2-b", &theirs, "item-9-gone", &[FILE])]);
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 30, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate_on(&b, 10, &mine, "item-9-gone");
    assert_eq!((code, claims["reason"].as_str()), (5, Some("unreadable")), "{claims}");
    let text = claims["text"].as_str().unwrap_or_default();
    assert!(text.contains("git fetch origin item-9-gone"), "{text}");
    seed(&b, &[pr(9, "item-2-b", &theirs, PrState::Open)]);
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

/// Session `sid` claims PR `n`, as a builder that opened it does.
fn claim_pr(b: &Bench, sid: &str, n: u32) {
    let mut c = Command::new(BIN);
    b.stand_in(&mut c);
    let url = format!("https://github.com/acme/acme-app/pull/{n}");
    c.current_dir(&b.repo.root).env("LOOM_NOW", b.clock.borrow().as_str()).env("LOOM_SESSION", sid);
    let out = c.args(["session", "claim", "pr", &url]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// Commits line `n` as `text` with plain git, outside any agent: no reservation.
fn plain_commit(dir: &Path, n: usize, text: &str) -> String {
    super::bench::sed(dir, n, text);
    super::repo::commit(dir, text)
}

/// A criss-cross history is judged with every merge base, as git merges it: one base alone conflicts here, the
/// two together don't.
#[test]
fn a_criss_cross_rival_git_merges_cleanly_is_no_conflict() {
    let b = Bench::new("gate-criss-cross");
    let one = b.repo.branch("item-1-a", "main");
    let two = b.repo.branch("item-2-b", "main");
    let p1 = plain_commit(&one, 3, "a");
    let q1 = plain_commit(&two, 20, "b");
    git(&one, &["merge", "-q", "--no-ff", "--no-edit", &q1]);
    git(&two, &["merge", "-q", "--no-ff", "--no-edit", &p1]);
    commit_line(&b, S2, &two, 20, "b2");
    let mine = commit_line(&b, S1, &one, 3, "a2");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "exit {code}: {claims}");
}

/// A criss-cross rival that really conflicts with the PR is still refused.
#[test]
fn a_criss_cross_rival_with_a_real_conflict_is_refused() {
    let b = Bench::new("gate-criss-cross-real");
    let one = b.repo.branch("item-1-a", "main");
    let two = b.repo.branch("item-2-b", "main");
    let p1 = plain_commit(&one, 3, "a");
    let q1 = plain_commit(&two, 20, "b");
    git(&one, &["merge", "-q", "--no-ff", "--no-edit", &q1]);
    git(&two, &["merge", "-q", "--no-ff", "--no-edit", &p1]);
    commit_line(&b, S2, &two, 30, "theirs");
    let mine = commit_line(&b, S1, &one, 30, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
}

/// A conflict the rival already has with the PR's base is the rival's to settle, not charged to the PR.
#[test]
fn a_rivals_own_conflict_with_the_base_is_not_charged() {
    let b = Bench::new("gate-rival-base");
    let two = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &two, 3, "theirs");
    plain_commit(&b.repo.root, 3, "main moved on");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 30, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "exit {code}: {claims}");
}

/// A PR that edits the base's new lines, where a rival far behind the base conflicts with them, isn't charged: that
/// conflict is the rival's with the base, whichever PR lands first.
#[test]
fn a_pr_editing_lines_a_rival_already_conflicts_on_is_not_charged() {
    let b = Bench::new("gate-rival-base-same-lines");
    let two = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &two, 3, "theirs");
    plain_commit(&b.repo.root, 3, "main moved on");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "exit {code}: {claims}");
}

/// A PR behind its base that conflicts with it is told to update, not charged to a rival that merges cleanly.
#[test]
fn a_pr_that_conflicts_with_its_base_is_told_so_not_blamed_on_a_rival() {
    let b = Bench::new("gate-pr-behind-base");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    let two = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &two, 30, "theirs");
    plain_commit(&b.repo.root, 3, "main moved on");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("base_conflict")), "{claims}");
    assert!(claims["theirs"].is_null(), "{claims}");
    assert!(claims["text"].as_str().unwrap_or("").contains("update it with main"), "{claims}");
}

/// A conflict the PR adds is charged, though the rival already conflicts with the base elsewhere in the same file.
#[test]
fn a_new_conflict_beside_the_rivals_own_is_still_charged() {
    let b = Bench::new("gate-rival-base-and-mine");
    let two = b.repo.branch("item-2-b", "main");
    super::bench::sed(&two, 3, "theirs");
    commit_line(&b, S2, &two, 30, "theirs-too");
    plain_commit(&b.repo.root, 3, "main moved on");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 30, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
}

/// One session's own branches never refuse each other at the gate, as coord never calls them an overlap; another
/// session's PR with the same change still does.
#[test]
fn the_gate_never_refuses_a_session_against_its_own_branches() {
    let b = Bench::new("gate-own-series");
    let other = b.repo.branch("item-3-c", "main");
    commit_line(&b, S1, &other, 3, "second");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "first");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    claim_pr(&b, "s1", 10);
    let (code, claims) = gate_as(&b, Some("s1"), 10, &mine, "main");
    assert!(claims.is_null(), "exit {code}: {claims}");
    let rival = b.repo.branch("item-2-b", "main");
    let theirs = plain_commit(&rival, 3, "theirs");
    seed(&b, &[pr(9, "item-2-b", &theirs, PrState::Open)]);
    let (code, claims) = gate_as(&b, Some("s1"), 10, &mine, "main");
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
    assert!(claims["text"].as_str().unwrap_or_default().contains("item-2-b"), "{claims}");
}

/// An edit in a worktree that was moved still holds: it can land from its new place.
#[test]
fn an_edit_in_a_moved_worktree_still_holds() {
    let b = Bench::new("moved-worktree");
    let now = super::hooks::NOW;
    let two = b.repo.branch("item-2-b", "main");
    assert_eq!(b.write_at(now, "s2", &two, "theirs", &super::bench::id()), None);
    let moved = two.with_file_name(format!("{}-moved", two.file_name().unwrap().to_string_lossy()));
    git(&b.repo.root, &["worktree", "move", two.to_str().unwrap(), moved.to_str().unwrap()]);
    let one = b.repo.branch("item-1-a", "main");
    assert!(b.write_at(now, "s1", &one, "mine", &super::bench::id()).is_some(), "moved: still held");
}

/// An edit committed with plain git before its worktree was removed still holds: its branch carries it.
#[test]
fn a_removed_worktree_whose_branch_carries_the_edit_still_holds() {
    let b = Bench::new("gone-worktree-committed");
    let now = super::hooks::NOW;
    let two = b.repo.branch("item-2-b", "main");
    assert_eq!(b.write_at(now, "s2", &two, "theirs", &super::bench::id()), None);
    super::repo::commit(&two, "theirs");
    git(&b.repo.root, &["worktree", "remove", "--force", two.to_str().unwrap()]);
    let one = b.repo.branch("item-1-a", "main");
    assert!(b.write_at(now, "s1", &one, "mine", &super::bench::id()).is_some(), "its branch has it: still held");
}

/// An edit in a worktree that was removed can never land, so it holds nothing.
#[test]
fn an_edit_in_a_removed_worktree_holds_nothing() {
    let b = Bench::new("gone-worktree");
    let now = super::hooks::NOW;
    let two = b.repo.branch("item-2-b", "main");
    assert_eq!(b.write_at(now, "s2", &two, "theirs", &super::bench::id()), None);
    let one = b.repo.branch("item-1-a", "main");
    assert!(b.write_at(now, "s1", &one, "mine", &super::bench::id()).is_some(), "while it exists: refused");
    git(&b.repo.root, &["worktree", "remove", "--force", two.to_str().unwrap()]);
    assert_eq!(b.write_at(now, "s1", &one, "mine", &super::bench::id()), None, "removed: nothing holds it");
}

/// A rival whose branch is deleted is no rival, though its worktree is still checked out at its commit: no branch
/// holds what it reserved, so nothing of it can land. It is one again once a live session works in that worktree.
#[test]
fn a_rival_whose_branch_is_deleted_is_no_conflict() {
    let b = Bench::new("gate-branch-gone");
    let two = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &two, 3, "theirs");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "while it exists: {claims}");
    git(&two, &["checkout", "-q", "--detach"]);
    git(&b.repo.root, &["branch", "-D", "item-2-b"]);
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "exit {code}: {claims}");
    let start = serde_json::json!({"session_id": "s3", "cwd": two, "source": "startup"});
    b.hook("hooks.json", "SessionStart", None, &start);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "someone works there: {claims}");
}

/// A rival branch rebased with plain git, outside the hooks, is judged at its new tip: it still conflicts.
#[test]
fn a_rival_rebased_outside_the_hooks_still_conflicts() {
    let b = Bench::new("gate-rebased-outside");
    let two = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &two, 3, "theirs");
    std::fs::write(b.repo.root.join("README"), "moved\n").unwrap();
    git(&b.repo.root, &["add", "README"]);
    git(&b.repo.root, &["commit", "-q", "-m", "main moves"]);
    git(&two, &["rebase", "-q", "main"]);
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
}

/// Work committed on a detached HEAD is on no branch yet, and still conflicts: it can be pushed any time.
#[test]
fn detached_head_work_still_conflicts() {
    let b = Bench::new("gate-detached-work");
    let two = b.repo.branch("item-2-b", "main");
    git(&two, &["checkout", "-q", "--detach"]);
    commit_line(&b, S2, &two, 3, "theirs");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
}

/// PR `n` into `base`, changing `files`.
fn pr_into(n: u32, head: &str, sha: &str, base: &str, files: &[&str]) -> Pr {
    let detail = PrDetail { files: files.iter().map(|f| f.to_string()).collect(), ..Default::default() };
    Pr { base: Some(base.into()), detail, ..pr(n, head, sha, PrState::Open) }
}

/// Adds the second file to `dir`'s branch with plain git.
fn add_other(dir: &Path) {
    std::fs::write(dir.join(OTHER), numbered(|_| None)).unwrap();
    git(dir, &["add", OTHER]);
    git(dir, &["commit", "-q", "-m", "other file"]);
}

/// Rewrites each `(path, line, text)` in `dir` and commits them through `who`'s hooks; the new head.
fn commit_lines(b: &Bench, who: super::bench::Who, dir: &Path, edits: &[(&str, usize, &str)]) -> String {
    for (path, n, text) in edits {
        std::fs::write(dir.join(path), with_line_of(dir, path, *n, text)).unwrap();
    }
    b.bash(who, dir, "git commit -qam change");
    git(dir, &["rev-parse", "HEAD"])
}

/// Cuts `name` from `from` in the main clone with one plain commit of `line` as `text`.
fn plain_branch(root: &Path, name: &str, from: &str, line: usize, text: &str) {
    git(root, &["checkout", "-q", "-b", name, from]);
    plain_commit(root, line, text);
    git(root, &["checkout", "-q", "main"]);
}

/// A rival PR into another branch never refuses a PR, though its tree carries that branch's difference from the
/// PR's base on the PR's file; the same branch with no PR may land anywhere, so it is judged.
#[test]
fn a_rival_pr_into_another_base_never_refuses_the_pr() {
    let b = Bench::new("gate-other-base");
    let root = b.repo.root.clone();
    add_other(&root);
    plain_branch(&root, "release", "main", 3, "release");
    plain_branch(&root, "patch-release", "main", 35, "patch");
    let two = b.repo.branch("item-2-b", "release");
    let theirs = commit_lines(&b, S2, &two, &[(OTHER, 30, "theirs")]);
    let one = b.repo.branch("item-1-a", "patch-release");
    let mine = commit_lines(&b, S1, &one, &[(FILE, 3, "mine"), (OTHER, 3, "mine")]);
    seed(&b, &[pr_into(10, "item-1-a", &mine, "patch-release", &[FILE, OTHER])]);
    let (code, claims) = gate_on(&b, 10, &mine, "patch-release");
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "no PR, lands anywhere: {claims}");
    seed(&b, &[pr_into(9, "item-2-b", &theirs, "release", &[OTHER])]);
    let (code, claims) = gate_on(&b, 10, &mine, "patch-release");
    assert!(claims.is_null(), "lands on release: exit {code}: {claims}");
}

/// A conflict on one base still refuses, and the `loom coord ack` its text offers is accepted and opens the gate.
#[test]
fn a_same_base_conflict_refuses_until_the_ack_it_offers() {
    let b = Bench::new("gate-ack");
    let two = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &two, 3, "theirs");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
    let text = claims["text"].as_str().unwrap_or_default();
    let ack = text.split('`').find(|s| s.starts_with("loom coord ack ")).unwrap_or_else(|| panic!("{text}"));
    let out = b.sh(None, &b.repo.root, &ack.replace("\"...\"", "\"item-1-a lands first\""));
    assert!(out.status.success(), "{ack}: {}", String::from_utf8_lossy(&out.stderr));
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "settled: exit {code}: {claims}");
}

/// A rival branch with no PR, far behind the base, is judged by its own change from its fork: the base's newer
/// line in the PR's file is no change of the rival's.
#[test]
fn a_rival_behind_the_base_is_charged_only_its_own_change() {
    let b = Bench::new("gate-rival-behind");
    add_other(&b.repo.root);
    let two = b.repo.branch("item-2-b", "main");
    commit_lines(&b, S2, &two, &[(OTHER, 30, "theirs")]);
    plain_commit(&b.repo.root, 3, "main moved on");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_lines(&b, S1, &one, &[(FILE, 3, "mine"), (OTHER, 3, "mine")]);
    seed(&b, &[pr_into(10, "item-1-a", &mine, "main", &[FILE, OTHER])]);
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "exit {code}: {claims}");
}

/// The gate with no `--base`: the PR's own base, when loom knows it.
fn gate_no_base(b: &Bench, n: u32, head: &str) -> (i32, serde_json::Value) {
    let mut c = Command::new(BIN);
    b.stand_in(&mut c);
    let url = format!("https://github.com/acme/acme-app/pull/{n}");
    c.current_dir(&b.repo.root).env("LOOM_NOW", b.clock.borrow().as_str());
    let out = c.args(["--json", "gate", "check", "--before", "merge", "--pr", &url, "--head", head]).output().unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
    (out.status.code().unwrap_or(-1), v["claims"].clone())
}

/// A rival stacked on another open PR lands where that stack lands: judged on the PR's base, passed over elsewhere.
#[test]
fn a_stacked_rival_lands_where_its_stack_lands() {
    let b = Bench::new("gate-stack-top");
    let root = b.repo.root.clone();
    plain_branch(&root, "item-0", "main", 30, "bottom");
    let bottom = git(&root, &["rev-parse", "item-0"]);
    plain_branch(&root, "item-2-b", "item-0", 3, "theirs");
    let top = git(&root, &["rev-parse", "item-2-b"]);
    seed(&b, &[pr_into(8, "item-0", &bottom, "main", &[FILE]), pr_into(9, "item-2-b", &top, "item-0", &[FILE])]);
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    let (code, claims) = gate(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "lands on main: {claims}");
    seed(&b, &[pr_into(8, "item-0", &bottom, "release", &[FILE])]);
    let (code, claims) = gate(&b, 10, &mine);
    assert!(claims.is_null(), "lands on release: exit {code}: {claims}");
}

/// `--base` may name the base in any ref form.
#[test]
fn the_gate_reads_the_base_in_any_ref_form() {
    let b = Bench::new("gate-ref-forms");
    let two = b.repo.branch("item-2-b", "main");
    let theirs = commit_line(&b, S2, &two, 3, "theirs");
    seed(&b, &[pr(9, "item-2-b", &theirs, PrState::Open)]);
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    for base in ["origin/main", "refs/heads/main", "refs/remotes/origin/main"] {
        let (code, claims) = gate_on(&b, 10, &mine, base);
        assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{base}: {claims}");
    }
}

/// A PR whose base loom doesn't know, with none given, is judged against every rival, wherever it lands.
#[test]
fn a_pr_with_no_known_base_is_judged_against_every_rival() {
    let b = Bench::new("gate-no-known-base");
    let two = b.repo.branch("item-2-b", "main");
    let theirs = commit_line(&b, S2, &two, 3, "theirs");
    seed(&b, &[pr_into(9, "item-2-b", &theirs, "release", &[FILE])]);
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[Pr { base: None, ..pr(10, "item-1-a", &mine, PrState::Open) }]);
    let (code, claims) = gate_no_base(&b, 10, &mine);
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
}

/// The gate's refusal is the PR owner's to settle: a third session that ran the gate can't ack the pair.
#[test]
fn a_gate_refusal_is_settled_by_the_prs_owner_not_whoever_ran_it() {
    let b = Bench::new("gate-ack-owner");
    let two = b.repo.branch("item-2-b", "main");
    commit_line(&b, S2, &two, 3, "theirs");
    let one = b.repo.branch("item-1-a", "main");
    let mine = commit_line(&b, S1, &one, 3, "mine");
    seed(&b, &[pr(10, "item-1-a", &mine, PrState::Open)]);
    claim_pr(&b, "s1", 10);
    let start = serde_json::json!({"session_id": "s3", "cwd": b.repo.root, "source": "startup"});
    b.hook("hooks.json", "SessionStart", None, &start);
    let (code, claims) = gate_as(&b, Some("s3"), 10, &mine, "main");
    assert_eq!((code, claims["reason"].as_str()), (5, Some("conflict")), "{claims}");
    let ack = |sid: &str| b.sh(Some(sid), &b.repo.root, "loom coord ack acme-app item-1-a item-2-b --why agreed");
    let third = ack("s3");
    assert_eq!(third.status.code(), Some(3), "{}", String::from_utf8_lossy(&third.stderr));
    let owner = ack("s1");
    assert!(owner.status.success(), "{}", String::from_utf8_lossy(&owner.stderr));
}
