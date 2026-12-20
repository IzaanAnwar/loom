//! What loom tells a rival after the fact: a merge from before claims began here is not judged, and a merged PR that
//! conflicts with a rival's reserved files is one notice per PR and rival branch, listing them, sent by loom itself.

use std::path::Path;

use serde_json::json;

use super::bench::{S1, id, sed};
use super::hooks::{Bench, NOW, denied};
use super::repo::{FILE, git, numbered};
use super::settle::merged_pr;

const OTHER: &str = "src/other.rs";

/// Session `sid` writes `content` to `path` in `dir` through its Write hooks, at the bench's start.
fn write_file(b: &Bench, sid: &str, dir: &Path, path: &str, content: &str) {
    let input = json!({"session_id": sid, "cwd": dir, "hook_event_name": "PreToolUse", "tool_name": "Write",
        "tool_use_id": id(), "tool_input": {"file_path": dir.join(path), "content": content}});
    let out = b.hook_at(NOW, "hooks.json", "PreToolUse", Some("Write"), &input);
    assert_eq!(denied(&out), None);
    std::fs::write(dir.join(path), content).unwrap();
    let mut post = input.clone();
    post["hook_event_name"] = json!("PostToolUse");
    post["tool_response"] = json!({"success": true});
    b.hook_at(NOW, "hooks.json", "PostToolUse", None, &post);
}

/// Merges `branch` (cut from main, `text` on line 3 of both files) into main: its head and the merge.
fn merge_branch(root: &Path, branch: &str, text: &str) -> (String, String) {
    git(root, &["checkout", "-q", "-b", branch]);
    sed(root, 3, text);
    std::fs::write(root.join(OTHER), super::repo::with_line_of(root, OTHER, 3, text)).unwrap();
    git(root, &["commit", "-q", "-am", text]);
    let head = git(root, &["rev-parse", "HEAD"]);
    git(root, &["checkout", "-q", "main"]);
    git(root, &["merge", "-q", "--no-ff", "--no-edit", branch]);
    (head, git(root, &["rev-parse", "HEAD"]))
}

#[test]
fn a_merged_pr_is_one_notice_per_rival_branch_from_loom_and_older_merges_are_not_judged() {
    let b = Bench::new("notices-merged");
    let root = b.repo.root.clone();
    std::fs::write(root.join(OTHER), numbered(|_| None)).unwrap();
    git(&root, &["add", OTHER]);
    git(&root, &["commit", "-q", "-m", "other"]);
    let two = b.repo.branch("item-2-b", "main");
    write_file(&b, "s2", &two, FILE, &super::repo::with_line(&two, 3, "theirs"));
    write_file(&b, "s2", &two, OTHER, &super::repo::with_line_of(&two, OTHER, 3, "theirs"));
    let (old_head, old_merge) = merge_branch(&root, "item-11-old", "old");
    let mut old = merged_pr(11, "item-11-old", &old_head, &old_merge);
    old.merged_at = Some("2026-11-06T08:00:00Z".parse().unwrap());
    let (head, merge) = merge_branch(&root, "item-12-m", "merged");
    for pr in [old, merged_pr(12, "item-12-m", &head, &merge)] {
        super::settle::seed(&b, &pr);
    }
    b.bash(S1, &root, "true");
    b.at(2);
    b.stop("s1");
    let late = b.events("claim.late");
    let of = |n: &str| late.iter().filter(|e| e["pr"].as_str().is_some_and(|p| p.ends_with(n))).collect::<Vec<_>>();
    assert!(of("/11").is_empty(), "a merge from before claims began is judged: {late:?}");
    let twelve = of("/12");
    assert_eq!(twelve.len(), 2, "{late:?}");
    assert!(twelve.iter().all(|e| e["_session"].is_null()), "recorded by loom, not s1: {twelve:?}");
    let told: Vec<_> =
        b.events("msg.sent").into_iter().filter(|m| m["text"].as_str().is_some_and(|t| t.contains("#12"))).collect();
    assert_eq!(told.len(), 1, "one notice for the PR and the rival branch: {told:?}");
    let text = told[0]["text"].as_str().unwrap();
    for named in [FILE, OTHER, "item-2-b", "item-12-m"] {
        assert!(text.contains(named), "{named} in {text}");
    }
    assert!(told[0]["_session"].is_null(), "sent by loom, not the session whose hook swept: {told:?}");
}
