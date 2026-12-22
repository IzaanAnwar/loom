//! How reservations end and what is judged after the fact (plan r7 §4's post-merge check, §6, §1): a merged PR no
//! gate judged, commit reservations that outlive branch renames and deletions but not their commits, a landed
//! reservation judged on its own branch, and Codex patches whose every op is placed or refused.

use std::path::Path;

use loom::domain::model::*;
use loom::store::Store;
use serde_json::json;

use super::bench::{S1, S2, id, sed};
use super::hooks::{Bench, NOW, denied};
use super::repo::{FILE, git};

pub(super) fn merged_pr(n: u32, head_branch: &str, head: &str, merge_sha: &str) -> Pr {
    let t = |s: &str| s.parse().unwrap();
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/acme-app/pull/{n}"),
        repo: "acme/acme-app".into(),
        number: n.into(),
        author_id: None,
        branch: Some(head_branch.into()),
        base: Some("main".into()),
        work_id: None,
        title: Some(format!("PR {n}")),
        state: PrState::Merged,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: serde_json::Value::Array(vec![]),
        head_sha: Some(head.into()),
        merge_sha: Some(merge_sha.into()),
        opened_at: Some(t("2026-11-06T08:00:00Z")),
        merged_at: Some(t("2026-11-06T09:01:00Z")),
        synced_at: t("2026-11-06T09:01:00Z"),
        detail: PrDetail { files: vec![FILE.into()], ..Default::default() },
    }
}

pub(super) fn seed(b: &Bench, p: &Pr) {
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    db.write(|tx| tx.upsert_pr(p)).unwrap();
}

/// T31 (Q10): a PR merged on the web, with no gate pass for its head, is judged afterwards against live rivals.
#[test]
fn a_merge_no_gate_judged_is_reported_late() {
    let b = Bench::new("settle-web-merge");
    let _two = b.rival_on_line3("item-2-b");
    let root = b.repo.root.clone();
    git(&root, &["checkout", "-q", "-b", "item-12-m"]);
    sed(&root, 3, "merged");
    git(&root, &["commit", "-q", "-am", "merged"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["checkout", "-q", "main"]);
    git(&root, &["merge", "-q", "--no-ff", "--no-edit", "item-12-m"]);
    let merge = git(&root, &["rev-parse", "HEAD"]);
    seed(&b, &merged_pr(12, "item-12-m", &head, &merge));
    b.bash(S1, &root, "true");
    b.at(2);
    b.stop("s1");
    let late = b.events("claim.late");
    assert!(late.iter().any(|e| e["pr"].as_str().is_some_and(|p| p.ends_with("/12"))), "{late:?}");
}

/// T31b (R11): a rebase-merged three-commit PR is judged on its whole change, from where it forked, not on its last
/// commit only.
#[test]
fn a_rebase_merge_is_judged_from_its_fork_point() {
    let b = Bench::new("settle-rebase-merge");
    let _two = b.rival_on_line3("item-2-b");
    let root = b.repo.root.clone();
    git(&root, &["checkout", "-q", "-b", "item-13-r"]);
    for (n, text) in [(3, "first"), (20, "second"), (30, "third")] {
        sed(&root, n, text);
        git(&root, &["commit", "-q", "-am", text]);
    }
    let head = git(&root, &["rev-parse", "HEAD"]);
    git(&root, &["checkout", "-q", "main"]);
    std::fs::write(root.join("other.md"), "other\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "other"]);
    git(&root, &["cherry-pick", "item-13-r~2", "item-13-r~1", "item-13-r"]);
    let merge = git(&root, &["rev-parse", "HEAD"]);
    seed(&b, &merged_pr(13, "item-13-r", &head, &merge));
    b.bash(S1, &root, "true");
    b.at(2);
    b.stop("s1");
    let late = b.events("claim.late");
    assert!(late.iter().any(|e| e["pr"].as_str().is_some_and(|p| p.ends_with("/13"))), "{late:?}");
}

/// T32 (P6, Q11): a commit reservation outlives a rename, a deleted stacked base and a branch recreated from the
/// remote; it ends once no ref holds its commit.
#[test]
fn a_commit_reservation_ends_only_with_its_commit() {
    let b = Bench::new("settle-p6");
    let one = b.repo.branch("item-1-a", "main");
    let two = b.repo.branch("item-2-b", "main");
    sed(&one, 3, "mine");
    b.bash(S1, &one, "git commit -qam mine");
    let mine = git(&one, &["rev-parse", "HEAD"]);
    git(&b.repo.root, &["branch", "stacked", &mine]);
    b.bash(S1, &one, "git branch -m item-1-a renamed-a && git branch -D stacked");
    b.at(2);
    b.stop("s1");
    let refused = b.write_at(&super::hooks::later(3), "s2", &two, "theirs", &id());
    assert!(refused.is_some_and(|r| r.contains("item-1-a") || r.contains("renamed-a")), "still reserved");
    b.bash(S1, &one, "git checkout -q --detach main && git branch -D renamed-a");
    git(&one, &["reflog", "expire", "--expire=now", "--all"]);
    b.at(5);
    b.stop("s1");
    let after = b.write_at(&super::hooks::later(6), "s2", &two, "theirs", &id());
    assert_eq!(after, None, "no ref holds the commit: it ended");
}

/// T33 (S25, P15): a landed commit reservation holds after its holder moves to another branch and edits there; two
/// detached checkouts are rivals.
#[test]
fn a_landed_reservation_is_judged_on_its_own_branch() {
    let b = Bench::new("settle-s25");
    let one = b.repo.branch("item-1-a", "main");
    let two = b.repo.branch("item-2-b", "main");
    sed(&two, 3, "theirs");
    b.bash(S2, &two, "git commit -qam theirs && git checkout -q -b next-b main");
    let notes = json!({"session_id": "s2", "cwd": two, "hook_event_name": "PreToolUse", "tool_name": "Write",
        "tool_use_id": id(), "tool_input": {"file_path": two.join("notes.md"), "content": "notes\n"}});
    assert_eq!(denied(&b.hook_at(&super::hooks::later(20), "hooks.json", "PreToolUse", Some("Write"), &notes)), None);
    let refused = b.write_at(&super::hooks::later(21), "s1", &one, "mine", &id());
    assert!(refused.is_some_and(|r| r.contains("item-2-b")), "still holds on its own branch");

    let three = b.repo.branch("item-3-c", "main");
    let four = b.repo.branch("item-4-d", "main");
    git(&three, &["checkout", "-q", "--detach"]);
    git(&four, &["checkout", "-q", "--detach"]);
    sed(&three, 20, "three");
    let _ = b.write_at(NOW, "s2", &three, "x", &id());
    let input = json!({"session_id": "s1", "cwd": four, "hook_event_name": "PreToolUse", "tool_name": "Write",
        "tool_use_id": id(), "tool_input": {"file_path": four.join(FILE), "content": super::repo::with_line(&four, 3, "y")}});
    let out = b.hook("hooks.json", "PreToolUse", Some("Write"), &input);
    assert!(denied(&out).is_some(), "two detached checkouts are rivals: {out}");
}

fn codex_patch(b: &Bench, sid: &str, dir: &Path, patch: &str) -> serde_json::Value {
    let input = json!({"session_id": sid, "cwd": dir, "hook_event_name": "PreToolUse", "tool_name": "apply_patch",
        "tool_use_id": id(), "turn_id": "t1", "tool_input": {"command": patch}});
    b.hook("codex-hooks.json", "PreToolUse", Some("apply_patch"), &input)
}

/// T34 (S8): every op of a Codex patch is placed or refused: an Add File over an existing file is an overwrite; an
/// op outside the worktree never decides the rest; an op loom can't place refuses the whole patch as unjudgeable.
#[test]
fn every_patch_op_is_placed_or_refused() {
    let b = Bench::new("settle-s8");
    let one = b.repo.branch("item-1-a", "main");
    b.rival_on_line3("item-2-b");
    let whole = super::repo::with_line(&one, 3, "mine");
    let body: String = whole.lines().map(|l| format!("+{l}\n")).collect();
    let add = format!("*** Begin Patch\n*** Add File: src/app.rs\n{body}*** End Patch");
    assert!(denied(&codex_patch(&b, "s1", &one, &add)).is_some_and(|r| r.contains("item-2-b")), "an overwrite");

    let outside = b.dir.join("elsewhere.txt");
    let mixed = format!(
        "*** Begin Patch\n*** Update File: src/app.rs\n@@\n line 2\n-line 3\n+mine\n*** Add File: {}\n+x\n*** End Patch",
        outside.display()
    );
    assert!(denied(&codex_patch(&b, "s1", &one, &mixed)).is_some_and(|r| r.contains("item-2-b")), "still judged");

    let missing = "*** Begin Patch\n*** Update File: src/app.rs\n@@\n-no such line\n+x\n*** End Patch";
    let out = codex_patch(&b, "s1", &one, missing);
    assert!(denied(&out).is_some_and(|r| r.contains("unjudgeable") || r.contains("can't place")), "{out}");

    std::fs::write(one.join("bin.dat"), [0xff, 0xfe, 0x00, 0x01]).unwrap();
    git(&one, &["add", "bin.dat"]);
    let non_utf8 = "*** Begin Patch\n*** Update File: bin.dat\n@@\n-x\n+y\n*** End Patch";
    let out = codex_patch(&b, "s1", &one, non_utf8);
    assert!(denied(&out).is_some(), "a file loom can't read as text refuses: {out}");
}

/// T35 (S28): the caller's own store reading another (a `clone --reference`) refuses as unreadable naming the
/// caller's store and what fixes it, not the rival.
#[test]
fn the_callers_own_alternates_are_named() {
    let b = Bench::new("settle-s28");
    let one = b.repo.branch("item-1-a", "main");
    b.rival_on_line3("item-2-b");
    let info = b.repo.root.join(".git/objects/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("alternates"), format!("{}\n", b.dir.join("nowhere/objects").display())).unwrap();
    let refused = b.write_at(NOW, "s1", &one, "mine", &id()).expect("refused");
    assert!(refused.contains("git repack -a -d"), "{refused}");
}
