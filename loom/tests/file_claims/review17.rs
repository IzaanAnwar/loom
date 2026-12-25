//! Reviewer r7a's adversarial tests for PR #17, added as written but for two setup fixes: K1b's branch is `feat-z`
//! (the branch hook refuses a name for an item that doesn't exist), and K4 reads the gate's claims part (its exit
//! also says the seeded PR has no CI or review yet).

use std::path::Path;
use std::process::Command;

use loom::domain::model::*;
use loom::store::Store;

use super::bench::{S1, S2, context, sed};
use super::hooks::{BIN, Bench, denied};
use super::repo::{FILE, git};

fn head(dir: &Path) -> String {
    git(dir, &["rev-parse", "HEAD"])
}

/// K1: a builder removes its own worktree from inside it (`cd <main> && git worktree remove <wt>`), as builders
/// clean up. The watch its PreToolUse opened on that worktree's git dir is never closed: no check can resolve the
/// git dir any more.
#[test]
fn k1_a_removed_worktrees_watch_is_closed() {
    let b = Bench::new("r17-orphan-watch");
    let one = b.repo.branch("item-1-a", "main");
    let cmd = format!("cd {} && git worktree remove --force {}", b.repo.root.display(), one.display());
    b.bash(S1, &one, &cmd);
    assert!(!one.exists());
    b.stop("s1");
    b.session_end("s1");
    let left = b.watches();
    assert!(left.is_empty(), "watches left after the worktree went and the session ended: {left:?}");
}

/// K1 (consequence): the orphaned watch covers the next worktree git makes under the same git dir name, so another
/// session's commit there is held by the session that removed it.
#[test]
fn k1_a_recreated_worktrees_commit_is_its_makers() {
    let b = Bench::new("r17-orphan-steal");
    let one = b.repo.branch("item-1-a", "main");
    let cmd = format!("cd {} && git worktree remove --force {}", b.repo.root.display(), one.display());
    b.bash(S1, &one, &cmd);
    let add = format!(
        "git worktree add -q -b feat-z {p} main && cd {p} && sed -i.bak 's/^line 3$/s2/' src/app.rs && rm \
         src/app.rs.bak && git commit -qam s2",
        p = one.display()
    );
    b.bash(S2, &b.repo.root, &add);
    let takes = b.commit_takes();
    let mine: Vec<_> = takes.iter().filter(|t| t.branch.as_deref() == Some("feat-z")).collect();
    assert!(!mine.is_empty(), "s2's commit is reserved: {takes:?}");
    assert!(mine.iter().all(|t| t.session.as_deref() == Some("s2")), "held by s2, who made it: {takes:?}");
}

/// K2: a clone whose origin is written with an `insteadOf` alias. Edits there are judged (`git remote get-url`
/// expands the alias), but commits are not: `made::origin_of` reads the config file raw, finds no repo, and the
/// chain is never judged or reserved.
#[test]
fn k2_commits_in_a_clone_with_an_insteadof_origin_are_judged() {
    let b = Bench::new("r17-insteadof");
    let cfg = b.dir.join("gitconfig");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str("[url \"https://github.com/\"]\n\tinsteadOf = gh:\n");
    std::fs::write(&cfg, text).unwrap();
    git(&b.repo.root, &["remote", "set-url", "origin", "gh:acme/acme-app.git"]);
    let one = b.repo.branch("item-1-a", "main");
    b.rival_on_line3("item-2-b");
    assert!(!b.events("claim.take").is_empty(), "the rival's edit was judged and reserved");
    sed(&one, 3, "mine");
    let text = context(&b.bash(S1, &one, "git commit -qam mine"));
    assert!(text.contains("item-2-b"), "the commit conflicts with the rival: {text}");
}

/// K2 (push side): the same alias hides the repo from the push guard.
#[test]
fn k2_a_push_to_main_through_an_insteadof_origin_is_denied() {
    let b = Bench::new("r17-insteadof-push");
    let cfg = b.dir.join("gitconfig");
    let mut text = std::fs::read_to_string(&cfg).unwrap();
    text.push_str("[url \"https://github.com/\"]\n\tinsteadOf = gh:\n");
    std::fs::write(&cfg, text).unwrap();
    git(&b.repo.root, &["remote", "set-url", "origin", "gh:acme/acme-app.git"]);
    let one = b.repo.branch("item-1-a", "main");
    assert!(denied(&b.pre(S1, &one, "git push origin HEAD:main").1).is_some(), "push to main");
}

/// K3: a wildcard refspec pushes every branch, main among them.
#[test]
fn k3_a_wildcard_refspec_to_main_is_denied() {
    let b = Bench::new("r17-wildcard");
    let one = b.repo.branch("item-1-a", "main");
    for cmd in ["git push origin 'refs/heads/*:refs/heads/*'", "git push origin 'refs/heads/*'"] {
        assert!(denied(&b.pre(S1, &one, cmd).1).is_some(), "should be denied: {cmd}");
    }
}

fn pr(n: u32, head: &str, base: &str, sha: &str) -> Pr {
    let t = |s: &str| s.parse().unwrap();
    Pr {
        also_work: vec![],
        url: format!("https://github.com/acme/acme-app/pull/{n}"),
        repo: "acme/acme-app".into(),
        number: n.into(),
        author_id: None,
        branch: Some(head.into()),
        base: Some(base.into()),
        work_id: None,
        title: Some(format!("PR {n}")),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: serde_json::Value::Array(vec![]),
        head_sha: Some(sha.into()),
        merge_sha: None,
        opened_at: Some(t("2026-11-06T08:00:00Z")),
        merged_at: None,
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

fn gate(b: &Bench, n: u32, head: &str) -> (i32, serde_json::Value) {
    let mut c = Command::new(BIN);
    b.stand_in(&mut c);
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
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("the gate gave no answer ({e}): {}", String::from_utf8_lossy(&out.stderr)));
    assert!(v.get("ok").is_some_and(serde_json::Value::is_boolean), "the gate gave no verdict: {v}");
    (out.status.code().unwrap_or(-1), v)
}

/// K4: a stack. PR 20 (item-1-a into main) and PR 21 (item-2-b, cut from item-1-a, into item-1-a) both change line 3.
/// Once the bottom PR is amended (a review fix), the gate refuses to merge it with exit 5 because the PR stacked on
/// it conflicts with the amended version: a PR that can only land after this one is never a reason to stop it.
#[test]
fn k4_a_pr_stacked_on_this_one_never_stops_it() {
    let b = Bench::new("r17-stack-gate");
    let one = b.repo.branch("item-1-a", "main");
    sed(&one, 3, "a1");
    b.bash(S1, &one, "git commit -qam a1");
    let two = b.repo.branch("item-2-b", "item-1-a");
    sed(&two, 3, "b1");
    b.bash(S2, &two, "git commit -qam b1");
    let b1 = head(&two);
    sed(&one, 3, "a2");
    b.bash(S1, &one, "git commit -q --amend -am a2");
    let a2 = head(&one);
    seed(&b, &[pr(20, "item-1-a", "main", &a2), pr(21, "item-2-b", "item-1-a", &b1)]);
    // The claims part (exit 5 also means "not ready": this seeded PR has no CI or review yet).
    let (code, v) = gate(&b, 20, &a2);
    assert_eq!((code, &v["ok"]), (5, &serde_json::json!(false)), "not ready only for its missing CI: {v}");
    assert!(v["claims"].is_null(), "the PR stacked on it refused it: {}", v["claims"]);
}

/// K5: a commit made on a detached HEAD, then given a branch in the same command, is judged and reported as being
/// on no branch, and the recovery tells the agent not to push a commit its branch already holds.
#[test]
fn k5_a_detached_commit_given_a_branch_is_on_that_branch() {
    let b = Bench::new("r17-detached-branch");
    let one = b.repo.branch("item-1-a", "main");
    b.rival_on_line3("item-2-b");
    sed(&one, 3, "mine");
    let text =
        context(&b.bash(S1, &one, "git checkout -q --detach && git commit -qam mine && git checkout -q -b feat-z"));
    assert!(text.contains("item-2-b"), "{text}");
    assert!(!text.contains("on no branch"), "feat-z holds it: {text}");
}

/// K6: a `git worktree add` that fails leaves a planned watch no check ever resolves.
#[test]
fn k6_a_failed_worktree_add_leaves_no_watch() {
    let b = Bench::new("r17-planned-leak");
    let one = b.repo.branch("item-1-a", "main");
    let blocker = b.dir.join("blocker");
    std::fs::write(&blocker, "a file\n").unwrap();
    b.bash(S1, &one, &format!("git worktree add -q {} main 2>/dev/null; true", blocker.display()));
    b.stop("s1");
    b.session_end("s1");
    let left = b.watches();
    assert!(left.is_empty(), "{left:?}");
}

/// K7: a window git can't answer within the hook's budget (here: a vendoring commit whose `git log --raw` output is
/// past the 4 MiB cap) is never written down as `busy`: the check returns without moving the cursor or closing a
/// watch, so every later check re-runs the same failing git, and each call's watch is kept forever.
#[test]
fn k7_a_window_git_cannot_answer_does_not_wedge_the_worktree() {
    let b = Bench::new("r17-wedged");
    let one = b.repo.branch("item-1-a", "main");
    let big = one.join("vendor");
    std::fs::create_dir_all(&big).unwrap();
    for i in 0..45_000 {
        std::fs::write(big.join(format!("file-{i:06}.txt")), format!("{i}\n")).unwrap();
    }
    b.bash(S1, &one, "git add -A && git commit -qm vendor");
    for _ in 0..3 {
        b.bash(S1, &one, "true");
    }
    let w = b.watches();
    let kinds = b.unjudged_kinds();
    assert!(w.is_empty(), "watches of ended calls kept ({}), unjudged {kinds:?}", w.len());
    assert!(
        kinds.contains(&"busy".to_string()) || !b.commit_takes().is_empty(),
        "the commit is neither judged nor listed"
    );
}

/// K8: in a repo loom's config doesn't name, the refusal tells the agent to settle with `loom coord ack <owner/name>
/// …`; the ack is recorded under the repo's short name, but the claim looks for it under `owner/name`, so the pair
/// stays refused (and the gate stays shut) after the documented settle.
#[test]
fn k8_an_ack_settles_a_refusal_in_an_unconfigured_repo() {
    let b = Bench::new("r17-ack-unconfigured");
    git(&b.repo.root, &["remote", "set-url", "origin", "https://github.com/zzz/other.git"]);
    let one = b.repo.branch("item-1-a", "main");
    b.rival_on_line3("item-2-b");
    let why = b.write_at(super::hooks::NOW, "s1", &one, "mine", &super::bench::id()).expect("refused");
    assert!(why.contains("loom coord ack"), "{why}");
    let ack = why.split('`').find(|c| c.starts_with("loom coord ack")).unwrap().replace("\"...\"", "\"s2 first\"");
    let out = b.sh(Some("s1"), &one, &ack);
    assert!(out.status.success(), "{ack}: {}", String::from_utf8_lossy(&out.stderr));
    let again = b.write_at(super::hooks::NOW, "s1", &one, "mine", &super::bench::id());
    assert_eq!(again, None, "settled by `{ack}`");
}

/// K9: `made::window` finds the cursor with `reflog::locate` and then reads the entries with `reflog::tail`, each
/// opening the log afresh. An auto-gc that rewrites the log in between (`reflog expire`, new inode, old lines pruned)
/// leaves `tail` reading the new file at the old file's offset: the first entries past the cursor are skipped and the
/// cursor moves past them. Here the two calls are made as `window` makes them, with the rewrite between.
#[test]
fn k9_a_rewrite_between_locate_and_tail_loses_no_entry() {
    use loom::domain::ops::file_claim::reflog;
    let dir = super::common::temp_dir("r17-locate-tail");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("HEAD");
    let a = "1".repeat(40);
    let c = "2".repeat(40);
    let d = "3".repeat(40);
    let e = "4".repeat(40);
    let line = |o: &str, n: &str, ts: i64, m: &str| format!("{o} {n} t <t@example.com> {ts} +0000\t{m}\n");
    let old = line(&a, &c, 100, "commit: expired long ago");
    let cur = line(&c, &d, 200, "commit: judged");
    std::fs::write(&path, format!("{old}{cur}")).unwrap();
    let (pos, _) = reflog::end(&path).unwrap();
    let new1 = line(&d, &e, 300, "commit: the agent's new commit, written after the cursor");
    let new2 = line(&e, &d, 301, "reset: moving to HEAD~1");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(format!("{new1}{new2}").as_bytes())
        })
        .unwrap();
    let start = reflog::locate(&path, &pos).unwrap();
    // git's reflog expire: the expired line goes, the file is renamed into place under a new inode.
    let tmp = dir.join("HEAD.lock");
    std::fs::write(&tmp, format!("{cur}{new1}{new2}")).unwrap();
    std::fs::rename(&tmp, &path).unwrap();
    let (_, entries) = reflog::tail(&path, start).unwrap();
    let news: Vec<&str> = entries.iter().map(|x| x.new.as_str()).collect();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(news.contains(&e.as_str()), "the commit after the cursor was read: {news:?}");
}
