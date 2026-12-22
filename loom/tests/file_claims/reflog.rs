//! What an agent command made, judged right after it (plan r7 §2, with the r7 review's P1–P11): each worktree's HEAD
//! reflog says what that worktree did; a commit is new work only if nothing loom knew before the window reaches it;
//! an entry belongs to the calls open when it was written; and writers outside agents are judged late (§3). Every
//! test runs real git through the installed hooks, as an agent's runtime does.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::bench::{A1, S1, S2, Who, context, id, sed};
use super::hooks::Bench;
use super::repo::{FILE, git};

/// The quoted command in `text` that starts with `start`: what a recovery tells the agent to run.
fn quoted(text: &str, start: &str) -> Option<String> {
    text.split('`').enumerate().find(|(i, c)| i % 2 == 1 && c.starts_with(start)).map(|(_, c)| c.to_string())
}

fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

fn conflicts(b: &Bench) -> usize {
    b.events("claim.conflict").len()
}

/// s1's worktree on item-1-a, with s2's live reservation of line 3 on item-2-b.
fn rivalled(name: &str) -> (Bench, PathBuf) {
    let b = Bench::new(name);
    let one = b.repo.branch("item-1-a", "main");
    b.rival_on_line3("item-2-b");
    (b, one)
}

/// T13 (Q1): `commit && push` on a rival's lines is reported in that PostToolUse, and the recovery puts the pushed
/// branch back with a lease.
#[test]
fn a_commit_pushed_in_the_same_command_is_reported_there() {
    let (b, one) = rivalled("reflog-commit-push");
    let bare = b.dir.join("work/pub.git");
    git(&b.repo.root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    git(&b.repo.root, &["remote", "set-url", "--push", "origin", bare.to_str().unwrap()]);
    sed(&one, 3, "mine");
    let text = context(&b.bash(S1, &one, "git commit -qam mine && git push -q -u origin HEAD:item-1-a"));
    assert!(text.contains("item-2-b") && text.contains(FILE), "{text}");
    assert!(text.contains("--force-with-lease"), "published, so the recovery leases: {text}");
    assert_eq!(conflicts(&b), 1);
}

/// T14 (Q2): `commit && checkout <other>` is judged on the branch the commit was made on.
#[test]
fn a_commit_then_a_checkout_is_judged_on_its_own_branch() {
    let b = Bench::new("reflog-commit-checkout");
    let one = b.repo.branch("item-1-a", "main");
    git(&b.repo.root, &["branch", "spare", "main"]);
    sed(&one, 3, "mine");
    b.bash(S1, &one, "git commit -qam mine && git checkout -q spare");
    let takes = b.commit_takes();
    assert_eq!(takes.len(), 1, "{takes:?}");
    assert_eq!((takes[0].path.as_str(), takes[0].branch.as_deref()), (FILE, Some("item-1-a")));
    assert_eq!((takes[0].session.as_deref(), takes[0].run.as_deref()), (Some("s1"), None));
}

/// T15 (Q3): rebasing onto, or merging, a sibling's branch takes none of the sibling's commits or paths.
#[test]
fn a_rebase_or_merge_of_a_siblings_branch_takes_only_its_own_work() {
    let b = Bench::new("reflog-sibling");
    let (one, two) = (b.repo.branch("item-1-a", "main"), b.repo.branch("item-2-b", "main"));
    sed(&two, 3, "theirs");
    std::fs::write(two.join("sib.md"), "sibling\n").unwrap();
    b.bash(S2, &two, "git add -A && git commit -qm theirs");
    let theirs = head(&two);
    sed(&one, 30, "mine");
    b.bash(S1, &one, "git commit -qam mine");
    b.bash(S1, &one, "git rebase -q item-2-b");
    let rebased = head(&one);
    let mine: Vec<_> = b.commit_takes().into_iter().filter(|t| t.session.as_deref() == Some("s1")).collect();
    assert!(mine.iter().all(|t| t.commit.as_deref() != Some(theirs.as_str())), "{mine:?}");
    assert!(mine.iter().all(|t| t.path != "sib.md"), "the sibling's file is not mine: {mine:?}");
    assert!(mine.iter().any(|t| t.commit.as_deref() == Some(rebased.as_str())), "my pick: {mine:?}");
    assert_eq!(b.fallbacks(), 0, "the move onto item-2-b is explained");
    assert_eq!(conflicts(&b), 0);

    let three = b.repo.branch("item-3-c", "main");
    sed(&three, 30, "third");
    b.bash(S1, &three, "git commit -qam third && git merge -q --no-edit item-2-b");
    let merged: Vec<_> = b.commit_takes().into_iter().filter(|t| t.branch.as_deref() == Some("item-3-c")).collect();
    assert!(merged.iter().all(|t| t.path != "sib.md"), "a merge reserves only paths both sides changed: {merged:?}");
}

/// T16 (Q3, P3): fetching into a new branch and checking it out, or fetching into a branch no worktree has, makes
/// nothing of this session's.
#[test]
fn fetched_work_is_nobodys_here() {
    let (b, one) = rivalled("reflog-fetch");
    let up = super::repo::Repo::cloned(&b.repo, &b.dir.join("work/up"));
    sed(&up.root, 3, "upstream");
    super::repo::commit(&up.root, "upstream");
    let url = format!("file://{}", up.root.display());
    b.bash(S1, &one, &format!("git fetch -q {url} main:pr5 && git checkout -q pr5"));
    b.bash(S1, &one, &format!("git fetch -q {url} main:side"));
    assert!(b.commit_takes().is_empty(), "{:?}", b.commit_takes());
    assert_eq!((conflicts(&b), b.fallbacks()), (0, 0));
    b.at(2);
    b.stop("s1");
    assert!(b.unjudged_kinds().iter().all(|k| k != "gap" && k != "unknown"), "{:?}", b.unjudged_kinds());
}

/// T17 (Q4, R15): a worktree the command itself adds, committed in, is judged; a worktree first seen at a call's
/// PreToolUse starts at that call: what was in it before is the baseline.
#[test]
fn a_new_worktree_is_judged_from_its_first_entry() {
    let b = Bench::new("reflog-first-sight");
    let one = b.repo.branch("item-1-a", "main");
    let five = b.dir.join("work/five");
    let cmd = format!(
        "git worktree add -q -b five-x {} main && cd {} && sed -i.bak 's/^line 3$/mine/' src/app.rs && rm \
         src/app.rs.bak && git commit -qam five",
        five.display(),
        five.display()
    );
    b.bash(S1, &one, &cmd);
    let takes = b.commit_takes();
    assert!(
        takes.iter().any(|t| t.branch.as_deref() == Some("five-x") && t.path == FILE),
        "the new worktree's commit: {takes:?}"
    );

    let six = b.repo.branch("item-6-y", "main");
    sed(&six, 20, "owner");
    assert!(b.sh(None, &six, "git commit -qam owner").status.success());
    sed(&six, 30, "agent");
    b.bash(S1, &six, "git commit -qam agent");
    let six_takes: Vec<_> = b.commit_takes().into_iter().filter(|t| t.branch.as_deref() == Some("item-6-y")).collect();
    assert_eq!(six_takes.len(), 1, "only the command's commit: {six_takes:?}");
    assert_eq!(six_takes[0].commit.as_deref(), Some(head(&six).as_str()));
    assert!(!b.unjudged_kinds().contains(&"outside".to_string()), "before loom saw it: baseline");
}

/// T17b (R15): an owner commit stamped in the same second as the call's start but made before its PreToolUse is
/// baseline, never the call's.
#[test]
fn an_owner_commit_just_before_a_call_is_baseline() {
    let b = Bench::new("reflog-same-second");
    let one = b.repo.branch("item-1-a", "main");
    b.bash(S1, &one, "true");
    sed(&one, 3, "owner");
    assert!(b.sh(None, &one, "git commit -qam owner").status.success());
    b.bash(S1, &one, "true");
    assert!(b.commit_takes().iter().all(|t| t.session.as_deref() != Some("s1")), "{:?}", b.commit_takes());
}

/// T18 (S3): a repo pre-commit hook that rewrites and re-stages a file: what git recorded is judged.
#[test]
fn a_commit_is_judged_on_what_git_recorded() {
    let (b, one) = rivalled("reflog-restaging");
    let hook = b.repo.root.join(".git/hooks/pre-commit");
    std::fs::write(
        &hook,
        "#!/bin/sh\nsed -i.bak 's/^line 3$/formatted/' src/app.rs && rm -f src/app.rs.bak\ngit add src/app.rs\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(one.join("notes.md"), "notes\n").unwrap();
    let text = context(&b.bash(S1, &one, "git add notes.md && git commit -qm notes"));
    assert!(text.contains("item-2-b"), "the line the repo hook staged: {text}");
    assert!(b.commit_takes().iter().any(|t| t.path == "notes.md"), "the clean path is reserved");
}

/// T19 (S27): commits made without `git commit`'s hooks or by plumbing are judged the same way; plumbing is found by
/// reachability alone, and counted.
#[test]
fn plumbing_and_no_verify_commits_are_judged() {
    let (b, one) = rivalled("reflog-plumbing");
    sed(&one, 3, "plumbing");
    let text = context(&b.bash(
        S1,
        &one,
        "git add -A && git update-ref HEAD $(git commit-tree -p HEAD -m ct $(git write-tree))",
    ));
    assert!(text.contains("item-2-b"), "{text}");
    assert_eq!(b.fallbacks(), 1);
    let hook = b.repo.root.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(&one, &["reset", "-q", "--hard", "main"]);
    sed(&one, 3, "no-verify");
    let text = context(&b.bash(S1, &one, "git commit -q --no-verify -am nv"));
    assert!(text.contains("item-2-b"), "{text}");
}

/// s1's subagent edits line `n` through its Write hooks.
fn agent_write(b: &Bench, who: Who, dir: &Path, content: &str) {
    let id = id();
    let mut input = json!({"session_id": who.sid, "agent_id": who.agent, "cwd": dir, "hook_event_name": "PreToolUse",
        "tool_name": "Write", "tool_use_id": id, "tool_input": {"file_path": dir.join(FILE), "content": content}});
    let out = b.hook("hooks.json", "PreToolUse", Some("Write"), &input);
    assert!(super::hooks::denied(&out).is_none(), "{out}");
    std::fs::write(dir.join(FILE), content).unwrap();
    input["hook_event_name"] = json!("PostToolUse");
    input["tool_response"] = json!({"success": true});
    b.hook("hooks.json", "PostToolUse", None, &input);
}

/// T20 (P5, P7, S26): a subagent's edit, a formatter's rewrite, the subagent's commit: held by the session, never its
/// own rival; with part of the edit left unstaged, that part stays reserved.
#[test]
fn a_subagents_formatted_commit_is_the_sessions() {
    let b = Bench::new("reflog-subagent");
    let one = b.repo.branch("item-1-a", "main");
    b.subagent_start(A1);
    let edited = super::repo::numbered(|n| match n {
        3 => Some("agent".into()),
        30 => Some("agent thirty".into()),
        _ => None,
    });
    agent_write(&b, A1, &one, &edited);
    sed(&one, 3, "agent  formatted");
    let partial = super::repo::numbered(|n| (n == 3).then(|| "agent  formatted".into()));
    let blob = {
        let tmp = b.dir.join("partial.rs");
        std::fs::write(&tmp, &partial).unwrap();
        git(&one, &["hash-object", "-w", tmp.to_str().unwrap()])
    };
    let cmd = format!("git update-index --cacheinfo 100644,{blob},{FILE} && git commit -qm part");
    let text = context(&b.bash(A1, &one, &cmd));
    assert!(!text.contains("conflict"), "never its own rival: {text}");
    let takes = b.commit_takes();
    assert!(takes.iter().any(|t| t.path == FILE && t.session.as_deref() == Some("s1") && t.run.is_none()), "{takes:?}");
    let two = b.repo.branch("item-2-b", "main");
    let two_thirty = super::repo::with_line(&two, 30, "theirs thirty");
    let input = json!({"session_id": "s2", "cwd": two, "hook_event_name": "PreToolUse", "tool_name": "Write",
        "tool_use_id": id(), "tool_input": {"file_path": two.join(FILE), "content": two_thirty}});
    let out = b.hook("hooks.json", "PreToolUse", Some("Write"), &input);
    assert!(super::hooks::denied(&out).is_some_and(|r| r.contains("item-1-a")), "the unstaged line 30 stays: {out}");
}

/// T21 (P2, V17): a merge whose resolution conflicts with a rival is reported; a file only upstream changed is
/// never reserved.
#[test]
fn a_merge_reserves_only_what_both_sides_changed() {
    let b = Bench::new("reflog-merge");
    let one = b.repo.branch("item-1-a", "main");
    let two = b.repo.branch("item-2-b", "main");
    assert_eq!(b.write_at(super::hooks::NOW, "s2", &two, "theirs", &id()), None);
    git(&b.repo.root, &["checkout", "-q", "-b", "up"]);
    std::fs::write(b.repo.root.join(FILE), super::repo::with_line(&b.repo.root, 20, "up")).unwrap();
    std::fs::write(b.repo.root.join("up.md"), "up\n").unwrap();
    git(&b.repo.root, &["add", "-A"]);
    git(&b.repo.root, &["commit", "-q", "-m", "up"]);
    git(&b.repo.root, &["checkout", "-q", "main"]);
    sed(&one, 20, "mine");
    b.bash(S1, &one, "git commit -qam mine");
    let _ = b.sh(Some("s1"), &one, "git merge -q --no-edit up");
    let resolved = super::repo::numbered(|n| match n {
        3 => Some("resolved".into()),
        20 => Some("mine and up".into()),
        _ => None,
    });
    std::fs::write(one.join(FILE), resolved).unwrap();
    let text = context(&b.bash(S1, &one, "git add -A && git commit -q --no-edit"));
    assert!(text.contains("item-2-b"), "the resolution changed line 3: {text}");
    assert!(b.commit_takes().iter().all(|t| t.path != "up.md"), "{:?}", b.commit_takes());
}

/// T22 (Q7): one clean and one conflicting path: the clean one is reserved, and the rival hears of the conflict at
/// its next call.
#[test]
fn a_conflict_reserves_the_clean_paths_and_reaches_the_rival() {
    let (b, one) = rivalled("reflog-partial-conflict");
    sed(&one, 3, "mine");
    std::fs::write(one.join("notes.md"), "notes\n").unwrap();
    b.bash(S1, &one, "git add -A && git commit -qm both");
    let paths: Vec<String> = b.commit_takes().into_iter().map(|t| t.path).collect();
    assert_eq!(paths, vec!["notes.md".to_string()]);
    assert_eq!(conflicts(&b), 1);
    let two = b.dir.join("work/clone-item-2-b");
    let heard = context(&b.bash(S2, &two, "true"));
    assert!(heard.contains("item-1-a"), "s2's next call hears of it: {heard}");
}

/// T23 (Q6): each printed recovery, run as printed, undoes exactly the judged commit.
#[test]
fn each_recovery_runs_as_printed() {
    let (b, one) = rivalled("reflog-recovery");
    let before = head(&one);
    sed(&one, 3, "mine");
    let text = context(&b.bash(S1, &one, "git commit -qam mine"));
    let undo = quoted(&text, "git reset --soft").expect(&text);
    assert!(b.sh(Some("s1"), &one, &undo).status.success());
    assert_eq!(head(&one), before);
    assert!(!git(&one, &["diff", "--cached", "--name-only"]).is_empty(), "the work is staged");

    git(&one, &["reset", "-q", "--hard", "main"]);
    sed(&one, 30, "clean");
    b.bash(S1, &one, "git commit -qam clean");
    let clean = head(&one);
    sed(&one, 3, "amended");
    let text = context(&b.bash(S1, &one, "git commit -q --amend -a --no-edit"));
    let undo = quoted(&text, "git reset --soft").expect(&text);
    assert!(b.sh(Some("s1"), &one, &undo).status.success());
    assert_eq!(head(&one), clean, "back to the commit before the amend");

    git(&one, &["reset", "-q", "--hard", &clean]);
    git(&b.repo.root, &["branch", "-f", "base3", "main"]);
    git(&b.repo.root, &["checkout", "-q", "base3"]);
    std::fs::write(b.repo.root.join("base.md"), "base\n").unwrap();
    git(&b.repo.root, &["add", "-A"]);
    git(&b.repo.root, &["commit", "-q", "-m", "base3"]);
    git(&b.repo.root, &["checkout", "-q", "main"]);
    sed(&one, 3, "on top");
    b.sh(Some("s1"), &one, "git commit -qam ontop");
    let ours = head(&one);
    let text = context(&b.bash(S1, &one, "git rebase -q base3"));
    let undo = quoted(&text, "git reset --keep").expect(&text);
    assert!(b.sh(Some("s1"), &one, &undo).status.success());
    assert_eq!(head(&one), ours, "the branch as it was before the rebase");
}

/// T24: a detached HEAD's commit, a background job's commit (found when the session stops) and a Codex shell's
/// commit are all judged.
#[test]
fn detached_background_and_codex_commits_are_judged() {
    let (b, one) = rivalled("reflog-detached");
    sed(&one, 3, "detached");
    let text = context(&b.bash(S1, &one, "git checkout -q --detach && git commit -qam detached"));
    assert!(text.contains("item-2-b"), "{text}");

    let bg = b.repo.branch("item-7-bg", "main");
    let job = b.start(S1, &bg, "./check.sh; git commit -qam bg");
    b.post_with(S1, &bg, "./check.sh; git commit -qam bg", &job, true, json!({"backgroundTaskId": "bg-1"}));
    std::fs::write(bg.join("bg.md"), "bg\n").unwrap();
    assert!(b.sh(Some("s1"), &bg, "git add -A && git commit -qm bg").status.success());
    b.stop("s1");
    assert!(b.commit_takes().iter().any(|t| t.path == "bg.md" && t.session.as_deref() == Some("s1")));

    let cx = b.repo.branch("item-8-cx", "main");
    sed(&cx, 3, "codex");
    let cmd = "git commit -qam codex";
    let input = json!({"session_id": "s1", "cwd": cx, "hook_event_name": "PreToolUse", "tool_name": "Bash",
        "tool_use_id": "call_cx", "turn_id": "t1", "tool_input": {"command": cmd}});
    b.hook("codex-hooks.json", "PreToolUse", Some("Bash"), &input);
    assert!(b.sh(Some("s1"), &cx, cmd).status.success());
    let mut post = input.clone();
    post["hook_event_name"] = json!("PostToolUse");
    post["tool_response"] = json!("");
    let out = b.hook("codex-hooks.json", "PostToolUse", None, &post);
    assert!(context(&out).contains("item-2-b") || out.to_string().contains("item-2-b"), "{out}");
}

/// Writes a git wrapper that exits 129 when asked for `merge-tree --merge-base` (git before 2.40) and passes
/// everything else to the real git; it goes first on every bench process's PATH.
fn old_git(b: &Bench) {
    let wrap = b.dir.join("oldgit");
    std::fs::create_dir_all(&wrap).unwrap();
    let real =
        String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout)
            .unwrap();
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --merge-base=*) echo 'error: unknown option' >&2; exit 129;; \
         esac; done\nexec '{}' \"$@\"\n",
        real.trim()
    );
    std::fs::write(wrap.join("git"), script).unwrap();
    std::fs::set_permissions(wrap.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    *b.path_front.borrow_mut() = Some(wrap);
}

/// T25 (Q12): a git that can't take `merge-tree --merge-base`: an edit with a rival refuses as unjudgeable, naming
/// the version it needs; a commit is reported once per session and worktree, and its paths are still reserved.
#[test]
fn an_old_git_is_named_not_guessed() {
    let (b, one) = rivalled("reflog-old-git");
    old_git(&b);
    let refused = b.write_at(super::hooks::NOW, "s1", &one, "mine", &id()).expect("refused");
    assert!(refused.contains("2.40"), "{refused}");
    sed(&one, 30, "mine");
    b.bash(S1, &one, "git commit -qam one");
    sed(&one, 31, "mine");
    b.bash(S1, &one, "git commit -qam two");
    let notes: Vec<_> = b.events("claim.unjudged").into_iter().filter(|e| e["why"] == "old_git").collect();
    assert_eq!(notes.len(), 1, "once per session and worktree: {notes:?}");
    assert!(b.commit_takes().iter().any(|t| t.path == FILE), "still reserved");
}

// R1: the holder rule. An entry belongs to the calls open in its worktree when it was written.

/// T26a: call A commits on a rival's lines and keeps running; the same session's subagent call B starts and ends
/// first. B's check holds A's commit for the session and A hears of the conflict in its own PostToolUse.
#[test]
fn a_commit_judged_by_another_calls_check_is_the_sessions() {
    let (b, one) = rivalled("reflog-r1-trace");
    b.subagent_start(A1);
    let a_cmd = "git commit -qam both && ./check.sh";
    let a = b.start(S1, &one, a_cmd);
    sed(&one, 3, "mine");
    std::fs::write(one.join("notes.md"), "notes\n").unwrap();
    assert!(b.sh(Some("s1"), &one, "git add -A && git commit -qm both").status.success());
    let before_tip = git(&one, &["rev-parse", "HEAD~1"]);
    let bid = b.start(A1, &one, "ls");
    let b_out = b.post(A1, &one, "ls", &bid, true);
    assert!(!context(&b_out).contains("item-2-b"), "B did not write it: {b_out}");
    let a_out = b.post(S1, &one, a_cmd, &a, true);
    let text = context(&a_out);
    assert!(text.contains("item-2-b"), "A hears of its conflict: {a_out}");
    assert_eq!(quoted(&text, "git reset --soft").as_deref(), Some(format!("git reset --soft {before_tip}").as_str()));
    let takes = b.commit_takes();
    assert!(takes.iter().any(|t| t.path == "notes.md" && t.session.as_deref() == Some("s1") && t.run.is_none()));
    assert!(!b.unjudged_kinds().contains(&"outside".to_string()), "{:?}", b.unjudged_kinds());
}

/// T26b: two PostToolUse checks of one worktree at once judge each entry once.
#[test]
fn parallel_checks_judge_each_entry_once() {
    let (b, one) = rivalled("reflog-parallel");
    let a = b.start(S1, &one, "git commit -qam both");
    let c = b.start(S1, &one, "ls");
    sed(&one, 3, "mine");
    std::fs::write(one.join("notes.md"), "notes\n").unwrap();
    assert!(b.sh(Some("s1"), &one, "git add -A && git commit -qm both").status.success());
    let input = |id: &str, cmd: &str| {
        json!({"session_id": "s1", "cwd": one, "hook_event_name": "PostToolUse", "tool_name": "Bash",
            "tool_use_id": id, "tool_input": {"command": cmd}, "tool_response": {"stdout": ""}})
    };
    let x = b.spawn_hook("hooks.json", "PostToolUse", None, &input(&a, "git commit -qam both"));
    let y = b.spawn_hook("hooks.json", "PostToolUse", None, &input(&c, "ls"));
    x.wait_with_output().unwrap();
    y.wait_with_output().unwrap();
    let notes: Vec<_> = b.commit_takes().into_iter().filter(|t| t.path == "notes.md").collect();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(conflicts(&b), 1);
}

/// T26c (P3): a call interrupted after its commit (no PostToolUse): a prompt's check holds the commit for the
/// session without closing the call; the session's Stop closes it; a subagent's stop closes its own.
#[test]
fn an_interrupted_calls_commit_is_held_and_its_watch_closed_at_stop() {
    let b = Bench::new("reflog-interrupted");
    let one = b.repo.branch("item-1-a", "main");
    b.start(S1, &one, "git commit -qam x && ./check.sh");
    sed(&one, 3, "mine");
    assert!(b.sh(Some("s1"), &one, "git commit -qam x").status.success());
    b.prompt("s1", "carry on");
    assert!(b.commit_takes().iter().any(|t| t.path == FILE && t.session.as_deref() == Some("s1")));
    assert!(!b.watches().is_empty(), "a prompt mid-turn closes no running call");
    b.stop("s1");
    assert!(b.watches().is_empty(), "{:?}", b.watches());

    b.subagent_start(A1);
    b.start(A1, &one, "git commit -qam y && ./check.sh");
    sed(&one, 4, "agent");
    assert!(b.sh(Some("s1"), &one, "git commit -qam y").status.success());
    b.subagent_stop(A1);
    assert!(b.watches().is_empty(), "{:?}", b.watches());
    let y = head(&one);
    assert!(
        b.commit_takes().iter().any(|t| t.commit.as_deref() == Some(y.as_str()) && t.session.as_deref() == Some("s1"))
    );
}

/// T26d: the parent's commit blocks in a pre-commit hook while a subagent's `ls` runs from start to end; once the
/// commit lands, the parent's PostToolUse holds and reports it.
#[test]
fn a_commit_slow_in_its_hook_is_its_callers() {
    let (b, one) = rivalled("reflog-slow-hook");
    b.subagent_start(A1);
    let fifo = b.dir.join("gate.fifo");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    let hook = b.repo.root.join(".git/hooks/pre-commit");
    std::fs::write(&hook, format!("#!/bin/sh\ncat '{}' >/dev/null\n", fifo.display())).unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    sed(&one, 3, "mine");
    let cmd = "git commit -qam slow";
    let a = b.start(S1, &one, cmd);
    let child = b.sh_spawn(Some("s1"), &one, cmd);
    let bid = b.start(A1, &one, "ls");
    b.post(A1, &one, "ls", &bid, true);
    std::fs::write(&fifo, "go\n").unwrap();
    assert!(child.wait_with_output().unwrap().status.success());
    let text = context(&b.post(S1, &one, cmd, &a, true));
    assert!(text.contains("item-2-b"), "{text}");
    assert!(!b.unjudged_kinds().contains(&"outside".to_string()));
}

/// T26e (V13): a command that commits and then rewrites the reflog (an expiry, as auto-gc runs) is judged in that
/// command, also while another call's watch waits to be relocated.
#[test]
fn a_reflog_rewritten_inside_the_command_is_read_through() {
    let (b, one) = rivalled("reflog-rewrite");
    let other = b.start(S1, &one, "./check.sh");
    sed(&one, 3, "mine");
    let text = context(&b.bash(S1, &one, "git commit -qam mine && git reflog expire --all"));
    assert!(text.contains("item-2-b"), "{text}");
    b.post(S1, &one, "./check.sh", &other, true);
    assert_eq!(conflicts(&b), 1, "judged once");
}

/// T26f: a background job's commit is held for its session at the next check, before the job ends; once its end is
/// read, an owner's commit there is outside.
#[test]
fn a_background_jobs_commits_are_held_until_it_ends() {
    let b = Bench::new("reflog-job");
    let one = b.repo.branch("item-1-a", "main");
    let cmd = "./long-job.sh";
    let job = b.start(S1, &one, cmd);
    b.post_with(S1, &one, cmd, &job, true, json!({"backgroundTaskId": "job-9"}));
    std::fs::write(one.join("job.md"), "job\n").unwrap();
    assert!(b.sh(Some("s1"), &one, "git add -A && git commit -qm job").status.success());
    b.bash(S1, &one, "ls");
    assert!(b.commit_takes().iter().any(|t| t.path == "job.md" && t.session.as_deref() == Some("s1")));
    b.post_tool(S1, &one, "BashOutput", json!({"bash_id": "job-9"}), json!({"status": "completed"}));
    assert!(b.watches().is_empty(), "{:?}", b.watches());
    std::fs::write(one.join("owner.md"), "owner\n").unwrap();
    assert!(b.sh(None, &one, "git add -A && git commit -qm owner").status.success());
    b.at(2);
    b.stop("s1");
    assert!(b.unjudged_kinds().contains(&"outside".to_string()), "{:?}", b.unjudged_kinds());
    assert!(b.commit_takes().iter().all(|t| t.path != "owner.md"));
}

/// T26g (S26): two sessions in one worktree: the covering call that runs git holds what it wrote.
#[test]
fn of_two_sessions_in_one_worktree_the_git_writer_holds() {
    let b = Bench::new("reflog-shared-worktree");
    let one = b.repo.branch("item-1-a", "main");
    let ls = b.start(S2, &one, "ls");
    let cmd = "git commit -qam s1";
    let c = b.start(S1, &one, cmd);
    sed(&one, 3, "s1");
    assert!(b.sh(Some("s1"), &one, cmd).status.success());
    b.post(S2, &one, "ls", &ls, true);
    b.post(S1, &one, cmd, &c, true);
    let takes = b.commit_takes();
    assert_eq!(takes.len(), 1, "{takes:?}");
    assert_eq!(takes[0].session.as_deref(), Some("s1"));
}

// R2: newness by reachability, not by message.

/// T40: commits made under a message that reads as a move are held, each found by reachability and counted.
#[test]
fn commits_under_move_messages_are_held() {
    let b = Bench::new("reflog-disguised");
    let one = b.repo.branch("item-1-a", "main");
    sed(&one, 3, "a");
    b.bash(S1, &one, "GIT_REFLOG_ACTION=checkout git commit -qam a");
    sed(&one, 4, "b");
    b.bash(S1, &one, "git add -A && git reset -q --hard $(git commit-tree -p HEAD -m ct $(git write-tree))");
    sed(&one, 5, "c");
    b.bash(S1, &one, "git add -A && git checkout -q -B moved-x $(git commit-tree -p HEAD -m ct2 $(git write-tree))");
    assert_eq!(b.fallbacks(), 3);
    let takes = b.commit_takes();
    assert_eq!(takes.iter().filter(|t| t.how.as_deref() == Some("fallback")).count(), 3, "{takes:?}");
    assert!(takes.iter().all(|t| t.session.as_deref() == Some("s1")));
}

/// T41 (R2, R3, R6): fast-forwards, whatever their message, reserve nothing, and a pull from a fork's URL runs no
/// fallback.
#[test]
fn fast_forwards_reserve_nothing() {
    let b = Bench::new("reflog-fast-forward");
    let (one, two) = (b.repo.branch("item-1-a", "main"), b.repo.branch("item-2-b", "main"));
    sed(&two, 3, "theirs");
    b.bash(S2, &two, "git commit -qam t1");
    sed(&two, 4, "theirs");
    b.bash(S2, &two, "git commit -qam t2");
    let before = b.commit_takes().len();
    b.bash(S1, &one, "GIT_REFLOG_ACTION=commit git merge -q --ff-only item-2-b~1");
    b.bash(S1, &one, "git cherry-pick --ff item-2-b");
    let fork = super::repo::Repo::cloned(&b.repo, &b.dir.join("work/fork"));
    git(&fork.root, &["merge", "-q", "--ff-only", "origin/main"]);
    sed(&fork.root, 20, "fork");
    super::repo::commit(&fork.root, "fork");
    let three = b.repo.branch("item-3-c", "main");
    b.bash(S1, &three, &format!("git pull -q --ff-only file://{} main", fork.root.display()));
    assert_eq!(b.commit_takes().len(), before, "{:?}", b.commit_takes());
    assert_eq!(b.fallbacks(), 0);
}

/// T42 (R5): zero values: renaming the checked-out branch, an orphan's first commit and a new worktree are no gap,
/// no fallback and no failed git call.
#[test]
fn zero_values_are_moves() {
    let b = Bench::new("reflog-zero");
    let one = b.repo.branch("item-1-a", "main");
    b.bash(S1, &one, "git branch -m item-1-a renamed-a");
    std::fs::write(one.join("orphan.md"), "orphan\n").unwrap();
    b.bash(S1, &one, "git checkout -q --orphan orphan-a && git add -A && git commit -qm orphan");
    let nine = b.dir.join("work/nine");
    b.bash(S1, &one, &format!("git worktree add -q -b nine-z {} main", nine.display()));
    assert_eq!(b.fallbacks(), 0);
    assert!(b.unjudged_kinds().is_empty(), "{:?}", b.unjudged_kinds());
    assert!(b.commit_takes().iter().any(|t| t.branch.as_deref() == Some("orphan-a")), "the orphan's commit");
}

/// T43 (R9): the branch and `<pre>` come from what loom knows exactly.
#[test]
fn the_branch_and_its_prior_value_are_exact() {
    let (b, one) = rivalled("reflog-branch-pre");
    sed(&one, 30, "mine");
    b.bash(S1, &one, "git commit -qam mine && git checkout -q -b feat-next");
    assert_eq!(b.commit_takes()[0].branch.as_deref(), Some("item-1-a"));
    git(&one, &["branch", "loom-keep/x", "HEAD"]);
    b.bash(S1, &one, "true");
    assert_eq!(b.commit_takes().len(), 1, "a keep branch at the tip changes nothing");

    let base = git(&one, &["rev-parse", "HEAD"]);
    for (n, line) in [(31, "c1"), (32, "c2"), (33, "c3")] {
        sed(&one, n, line);
        git(&one, &["commit", "-q", "-am", line]);
    }
    let three = head(&one);
    let _ = base;
    git(&b.repo.root, &["checkout", "-q", "-b", "nb", "main"]);
    std::fs::write(b.repo.root.join(FILE), super::repo::with_line(&b.repo.root, 3, "new base")).unwrap();
    git(&b.repo.root, &["commit", "-q", "-am", "nb"]);
    git(&b.repo.root, &["checkout", "-q", "main"]);
    git(&b.repo.root, &["branch", "-f", "nb2", "nb"]);
    let text = context(&b.bash(S1, &one, "git rebase -q nb2"));
    let undo = quoted(&text, "git reset --keep").expect(&text);
    assert_eq!(undo, format!("git reset --keep {three}"));
    assert!(b.sh(Some("s1"), &one, &undo).status.success());
    assert_eq!(head(&one), three, "all 3 commits back");
}

/// T44 (P1): what loom knew is a snapshot of each worktree's own window: a sibling's check while this worktree's
/// command still runs can't make this worktree's commit known.
#[test]
fn a_siblings_check_never_makes_my_commit_known() {
    let b = Bench::new("reflog-p1");
    let (one, two) = (b.repo.branch("item-1-a", "main"), b.repo.branch("item-2-b", "main"));
    b.bash(S1, &one, "true");
    let cmd = "git commit -qam mine && ./check.sh";
    let a = b.start(S1, &one, cmd);
    sed(&one, 3, "mine");
    assert!(b.sh(Some("s1"), &one, "git commit -qam mine").status.success());
    sed(&two, 30, "theirs");
    b.bash(S2, &two, "git commit -qam theirs && git push --dry-run -q . HEAD 2>/dev/null; true");
    b.bash(S2, &two, "git rebase -q item-1-a");
    b.post(S1, &one, cmd, &a, true);
    let mine = head(&one);
    let takes = b.commit_takes();
    assert!(
        takes.iter().any(|t| t.commit.as_deref() == Some(mine.as_str()) && t.session.as_deref() == Some("s1")),
        "{takes:?}"
    );
    assert!(!b.unjudged_kinds().contains(&"outside".to_string()));
}

/// T9b (R14): a worktree with no HEAD reflog: `commit && push` and `commit && checkout` are still judged, on the
/// branch the call started on.
#[test]
fn a_worktree_without_a_reflog_is_judged_from_tips() {
    let b = Bench::new("reflog-off");
    git(&b.repo.root, &["config", "core.logAllRefUpdates", "false"]);
    let one = b.repo.branch("item-1-a", "main");
    // The precondition, made explicit: this worktree keeps no HEAD log.
    let log = one.join(git(&one, &["rev-parse", "--git-path", "logs/HEAD"]));
    let _ = std::fs::remove_file(&log);
    assert!(!log.exists(), "{}", log.display());
    let two = b.repo.branch("item-2-b", "main");
    assert_eq!(b.write_at(super::hooks::NOW, "s2", &two, "theirs", &id()), None);
    let bare = b.dir.join("work/pub.git");
    git(&b.repo.root, &["init", "-q", "--bare", bare.to_str().unwrap()]);
    git(&b.repo.root, &["remote", "set-url", "--push", "origin", bare.to_str().unwrap()]);
    sed(&one, 3, "mine");
    let text = context(&b.bash(S1, &one, "git commit -qam mine && git push -q origin HEAD:item-1-a"));
    assert!(text.contains("item-2-b"), "{text}");
    git(&b.repo.root, &["branch", "spare2", "main"]);
    // A file no rival holds (the branch's src/app.rs still carries the conflicting line, reported again).
    std::fs::write(one.join("more.md"), "more\n").unwrap();
    b.bash(S1, &one, "git add -A && git commit -qm more && git checkout -q spare2");
    assert!(b.commit_takes().iter().any(|t| t.path == "more.md" && t.branch.as_deref() == Some("item-1-a")));
    assert_eq!(b.events("claim.unjudged").iter().filter(|e| e["why"] == "no_reflog").count(), 1);
}

/// T10b (R13): in a reftable repo, a linked worktree's detached commit is seen through its own stack (git 2.45+).
#[test]
fn a_reftable_worktree_is_read_through_its_own_stack() {
    let version = String::from_utf8(std::process::Command::new("git").arg("--version").output().unwrap().stdout)
        .unwrap_or_default();
    let minor: Vec<u32> =
        version.split_whitespace().nth(2).unwrap_or("0.0").split('.').take(2).filter_map(|p| p.parse().ok()).collect();
    if minor < vec![2, 45] {
        eprintln!("skipped: {version} has no reftable");
        return;
    }
    let b = Bench::new("reflog-reftable");
    let root = b.dir.join("work/rt");
    std::fs::create_dir_all(root.join("src")).unwrap();
    git(&root, &["init", "-q", "--ref-format=reftable", "-b", "main"]);
    git(&root, &["remote", "add", "origin", "https://github.com/acme/acme-app.git"]);
    std::fs::write(root.join(FILE), super::repo::numbered(|_| None)).unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "base"]);
    let wt = b.dir.join("work/rtwt");
    git(&root, &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()]);
    let wt = std::fs::canonicalize(wt).unwrap();
    sed(&wt, 3, "reftable");
    b.bash(S1, &wt, "git commit -qam rt");
    assert!(b.commit_takes().iter().any(|t| t.path == FILE), "{:?}", b.commit_takes());
}

/// T27 (Q5): an owner's terminal commit in the main checkout, with no move after it, reaches its rival late and
/// blocks nothing.
#[test]
fn an_owner_commit_is_reported_late() {
    let b = Bench::new("reflog-late");
    let _two = b.rival_on_line3("item-2-b");
    b.bash(S1, &b.repo.root, "true");
    sed(&b.repo.root, 3, "owner");
    assert!(b.sh(None, &b.repo.root, "git commit -qam owner").status.success());
    b.at(2);
    b.stop("s1");
    assert!(b.events("claim.late").is_empty(), "not before IN_FLIGHT");
    b.at(13);
    b.stop("s1");
    let late = b.events("claim.late");
    assert_eq!(late.len(), 1, "{late:?}");
    assert!(b.commit_takes().is_empty(), "nobody holds it");
}

/// T27b (R12): a sibling's ordinary commits are never a gap; a branch moved to a commit nothing knew is unknown;
/// a gap holding a commit already reported reports nothing again.
#[test]
fn the_sweep_explains_tips_before_it_reports() {
    let (b, one) = rivalled("reflog-sweep");
    let three = b.repo.branch("item-3-c", "main");
    sed(&three, 30, "sib");
    b.bash(S1, &three, "git commit -qam sib");
    b.at(2);
    b.stop("s1");
    assert!(b.unjudged_kinds().iter().all(|k| k != "gap"), "{:?}", b.unjudged_kinds());
    git(&b.repo.root, &["branch", "orphanish", "main"]);
    let tree = git(&b.repo.root, &["rev-parse", "main^{tree}"]);
    let made = git(&b.repo.root, &["commit-tree", "-p", "main", "-m", "x", &tree]);
    git(&b.repo.root, &["branch", "-f", "orphanish", &made]);
    b.at(4);
    b.stop("s1");
    assert!(b.unjudged_kinds().contains(&"unknown".to_string()), "{:?}", b.unjudged_kinds());

    sed(&one, 3, "mine");
    b.bash(S1, &one, "git commit -qam mine");
    let reported = conflicts(&b);
    let tip = head(&one);
    git(&b.repo.root, &["update-ref", "refs/heads/item-1-a", &format!("{tip}~1")]);
    git(&b.repo.root, &["update-ref", "refs/heads/item-1-a", &tip]);
    b.at(20);
    b.stop("s1");
    b.at(40);
    b.stop("s1");
    assert_eq!(conflicts(&b) + b.events("claim.late").len(), reported, "no second report of the same commit");
}

/// T37: an agent command that moved nothing spawns no git; a commit with no rival spawns at most 3.
#[test]
fn a_call_that_moved_nothing_runs_no_git() {
    let b = Bench::new("reflog-cost");
    let one = b.repo.branch("item-1-a", "main");
    b.bash(S1, &one, "true");
    let wrap = b.dir.join("gitcount");
    std::fs::create_dir_all(&wrap).unwrap();
    let log = b.dir.join("git-calls.log");
    let real =
        String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout)
            .unwrap();
    let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\nexec '{}' \"$@\"\n", log.display(), real.trim());
    std::fs::write(wrap.join("git"), script).unwrap();
    std::fs::set_permissions(wrap.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    *b.path_front.borrow_mut() = Some(wrap);
    let counted = |cmd: &str| {
        let _ = std::fs::remove_file(&log);
        let id = b.start(S1, &one, cmd);
        let n_pre = std::fs::read_to_string(&log).unwrap_or_default().lines().count();
        let _ = b.sh(Some("s1"), &one, cmd);
        let _ = std::fs::remove_file(&log);
        b.post(S1, &one, cmd, &id, true);
        (n_pre, std::fs::read_to_string(&log).unwrap_or_default())
    };
    let (pre, post) = counted("ls");
    assert_eq!((pre, post.lines().count()), (0, 0), "{post}");
    sed(&one, 3, "mine");
    let (_, post) = counted("git commit -qam mine");
    let claims: Vec<&str> =
        post.lines().filter(|l| ["for-each-ref", "log --stdin", "config"].iter().any(|w| l.contains(w))).collect();
    assert!(claims.len() <= 3, "{post}");
}

/// T38 (Q16): a session leaves no `hook.loom-*` key in any git config scope.
#[test]
fn no_git_hook_config_is_left() {
    let (b, one) = rivalled("reflog-no-hooks");
    sed(&one, 3, "mine");
    b.bash(S1, &one, "git commit -qam mine");
    b.session_end("s1");
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&one)
        .args(["config", "--show-origin", "--get-regexp", "^hook\\.loom"])
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).trim().is_empty());
}

/// T39 (Q13): a 200-commit rebase writes at most one reservation per path it changed.
#[test]
fn a_long_rebase_takes_one_reservation_per_path() {
    let b = Bench::new("reflog-200");
    let one = b.repo.branch("item-1-a", "main");
    for n in 0..200 {
        std::fs::write(one.join(format!("f{}.md", n % 50)), format!("{n}\n")).unwrap();
        git(&one, &["add", "-A"]);
        git(&one, &["commit", "-q", "-m", &format!("c{n}")]);
    }
    git(&b.repo.root, &["commit", "-q", "--allow-empty", "-m", "new base"]);
    b.bash(S1, &one, "git rebase -q main");
    let takes = b.commit_takes();
    assert!(takes.len() <= 50, "{} takes", takes.len());
    assert!(!takes.is_empty());
}

/// A git that gives no answer for the window's `git log` (as one past the hook's budget does), so the check takes its
/// busy path; everything else goes to the real git. It goes first on every bench process's PATH.
fn busy_git(b: &Bench) {
    let wrap = b.dir.join("busygit");
    std::fs::create_dir_all(&wrap).unwrap();
    let real =
        String::from_utf8(std::process::Command::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout)
            .unwrap();
    let script = format!(
        "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in log.showRoot=true) exit 1;; esac; done\nexec '{}' \"$@\"\n",
        real.trim()
    );
    std::fs::write(wrap.join("git"), script).unwrap();
    std::fs::set_permissions(wrap.join("git"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    *b.path_front.borrow_mut() = Some(wrap);
}

/// In a busy window, a rebase's start onto a tip another worktree holds (main moved on line 3) is upstream's change,
/// not this branch's (whose own commit adds notes.md): judged late, it would tell s2, who holds line 3, that
/// item-1-a conflicts with it.
#[test]
fn a_busy_rebase_onto_an_explained_tip_reports_nothing_false() {
    let b = Bench::new("reflog-busy-rebase");
    b.rival_on_line3("item-2-b");
    let one = b.repo.branch("item-1-a", "main");
    std::fs::write(one.join("notes.md"), "mine\n").unwrap();
    b.bash(S1, &one, "git add notes.md && git commit -qm mine");
    sed(&b.repo.root, 3, "upstream");
    git(&b.repo.root, &["commit", "-qam", "upstream"]);
    busy_git(&b);
    b.bash(S1, &one, "git rebase -q main");
    *b.path_front.borrow_mut() = None;
    assert!(b.unjudged_kinds().contains(&"busy".to_string()), "the window was busy: {:?}", b.unjudged_kinds());
    b.at(12);
    b.stop("s1");
    let late: Vec<_> = b.events("claim.late").into_iter().filter(|e| e["kind"] == "busy").collect();
    assert!(late.is_empty(), "upstream's change reported as item-1-a's: {late:?}");
}

/// Where a filesystem keeps no birth time, a git dir made again at the same path is told apart by when git wrote its
/// `commondir`; a checkout, which rewrites HEAD, keeps it.
#[test]
fn a_git_dir_made_again_is_told_apart_without_a_birth_time() {
    use loom::domain::ops::file_claim::reflog::made_at;
    let g = super::common::temp_dir("reflog-made-at").join("wt");
    let make = |secs: u64| {
        std::fs::create_dir_all(&g).unwrap();
        let f = std::fs::File::create(g.join("commondir")).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)).unwrap();
        std::fs::write(g.join("HEAD"), "ref: refs/heads/x\n").unwrap();
        made_at(&g)
    };
    let first = make(1_000);
    assert!(first.is_some());
    std::fs::write(g.join("HEAD"), "ref: refs/heads/y\n").unwrap();
    assert_eq!(made_at(&g), first, "a checkout keeps it");
    std::fs::remove_dir_all(&g).unwrap();
    assert_ne!(make(2_000), first, "made again");
}
