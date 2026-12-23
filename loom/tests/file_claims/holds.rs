//! Where a hold stands now: a branch that already has a hold's version is settled with it however that hold's branch
//! was rebased since, one session's own branches for one item settle, and every live file hold is listed with an id
//! its holder or the owner drops it by.

use super::*;
use common::agent;

/// Judges and reserves `p` as `who` would in its hook.
fn claim_as(env: &mut Env, who: loom::cli::app::Caller, p: &Proposal) -> Verdict {
    file_claim::claim(&mut As { env, who, between: None, writes: 0 }, p, &budget()).unwrap()
}

/// Edits line `n` as `who`, through the hooks.
fn edit_as(env: &mut Env, who: loom::cli::app::Caller, dir: &Path, n: usize, text: &str) -> Verdict {
    let proposed = with_line(dir, n, text);
    let id = call();
    let p = proposal(dir, &[(FILE, None, bytes(&proposed))], By::Edit, &id);
    let sid = who.session_id.clone().unwrap();
    let v = claim_as(env, who, &p);
    if v == Verdict::Free {
        write(dir, &proposed);
        landed(env, &sid, &id);
    }
    v
}

/// s2 lands line 3 on item-2-b; main then moves on another file and item-2-b is rebased onto it, so its commits are
/// new ones and its hold's base is left behind. s1's item-1-a is cut from the rebased item-2-b, a stack with no PR.
fn rebased_stack(name: &str) -> (Env, Repo, PathBuf, PathBuf) {
    let mut env = Env::new(name);
    env.start_session("s1");
    env.start_session("s2");
    let repo = Repo::new(&env.dir);
    let theirs = repo.branch("item-2-b", "main");
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "theirs"), Verdict::Free);
    commit(&theirs, "theirs");
    std::fs::write(repo.root.join("README"), "moved\n").unwrap();
    run_git(&repo.root, &["add", "README"]);
    run_git(&repo.root, &["-c", "user.email=t@example.com", "-c", "user.name=t", "commit", "-q", "-m", "main moves"]);
    run_git(&theirs, &["rebase", "-q", "main"]);
    let mine = repo.branch("item-1-a", "item-2-b");
    (env, repo, mine, theirs)
}

/// A published branch's case: a branch that already holds the hold's version of the file edits it freely, though the
/// hold's branch was rebased since; a sibling cut from main without it is still refused.
#[test]
fn a_branch_holding_a_holds_version_edits_it_after_a_rebase() {
    let (mut env, repo, mine, _) = rebased_stack("claims-rebased-stack");
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
    env.start_session("s3");
    let sibling = repo.branch("item-3-c", "main");
    assert!(refused(&edit(&mut env, "s3", &sibling, 3, "sibling")).contains("item-2-b"));
}

/// The stacked branch changed the file since (its own commit), so its head no longer has the hold's blob: the hold is
/// judged at its branch's tip, which still has it, not at the base it was made on.
#[test]
fn a_hold_is_judged_at_its_branchs_tip_not_its_old_base() {
    let (mut env, _repo, mine, _) = rebased_stack("claims-rebased-tip");
    assert_eq!(edit(&mut env, "s1", &mine, 10, "mine first"), Verdict::Free);
    commit(&mine, "mine first");
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}

/// One session's main agent and its subagent, on two branches for one item, settle: the session stacks them itself.
/// Another session on the same item still meets them.
#[test]
fn one_sessions_branches_for_one_item_settle() {
    let mut env = Env::new("claims-one-session");
    env.start_session("s1");
    env.start_session("s2");
    let item = env.work("invoices");
    env.subagent("s1", "agent-b1", &item);
    let repo = Repo::new(&env.dir);
    let a = repo.branch("item-1-a", "main");
    let b = repo.branch("item-1-b", "main");
    let c = repo.branch("item-1-c", "main");
    assert_eq!(edit(&mut env, "s1", &a, 3, "main agent"), Verdict::Free);
    assert_eq!(edit_as(&mut env, agent("s1", "agent-b1"), &b, 3, "subagent"), Verdict::Free);
    assert!(refused(&edit(&mut env, "s2", &c, 3, "other session")).contains("item-1-"));
}

/// Two subagents of one session, on two items, still meet at an edit: only one item's branches are its own series.
#[test]
fn one_sessions_subagents_on_two_items_still_meet() {
    let mut env = Env::new("claims-sibling-items");
    env.start_session("s1");
    let first = env.work("invoices");
    let second = env.work("refunds");
    env.subagent("s1", "agent-b1", &first);
    env.subagent("s1", "agent-b2", &second);
    let repo = Repo::new(&env.dir);
    let a = repo.branch("item-1-a", "main");
    let b = repo.branch("item-2-b", "main");
    assert_eq!(edit_as(&mut env, agent("s1", "agent-b1"), &a, 3, "first"), Verdict::Free);
    assert!(refused(&edit_as(&mut env, agent("s1", "agent-b2"), &b, 3, "second")).contains("item-1-a"));
}

/// Every live file hold is in `loom coord` with its id, path, branch and holder, the caller's own included. Another
/// session can't drop it; its holder can, and so can the owner; the refusal names the id.
#[test]
fn file_holds_are_listed_and_dropped_by_id() {
    let Two { mut env, mine, theirs, repo } = two("claims-hold-list");
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "theirs"), Verdict::Free);
    let view = |env: &mut Env, sid: &str| env.as_(&session(sid), |tx, ctx| ops::coord::view(&*tx, ctx, vec![]));
    for sid in ["s1", "s2"] {
        let files = view(&mut env, sid).files;
        assert_eq!(files.len(), 1, "{sid}: {files:?}");
        let f = &files[0];
        assert!(f.id.starts_with("FH-"), "{f:?}");
        assert_eq!((f.path.as_str(), f.branch.as_deref(), f.holder.as_str()), (FILE, Some("item-2-b"), "s2"));
    }
    let id = view(&mut env, "s1").files[0].id.clone();
    let text = refused(&edit(&mut env, "s1", &mine, 3, "mine")).to_string();
    assert!(text.contains(&format!("loom claim drop {id}")), "{text}");
    let theirs_drop = env.try_as(&session("s1"), Source::Cli, |tx, ctx| held::drop(tx, ctx, &id, None));
    assert_eq!(theirs_drop.expect_err("another session drops it").code, loom::error::ErrorCode::Refused);
    env.as_(&session("s2"), |tx, ctx| held::drop(tx, ctx, &id, Some("stale")));
    assert!(view(&mut env, "s1").files.is_empty());
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);

    env.start_session("s3");
    let third = repo.branch("item-3-c", "main");
    assert!(matches!(edit(&mut env, "s3", &third, 3, "third"), Verdict::Refused { .. }));
    let held_by_s1 = view(&mut env, "s3").files[0].id.clone();
    env.as_(&human(), |tx, ctx| held::drop(tx, ctx, &held_by_s1, Some("owner")));
    assert_eq!(edit(&mut env, "s3", &third, 3, "third"), Verdict::Free);
}

/// A branch whose PR merged, with no open PR of it now, holds nothing while its worktree sits on the merged head: a
/// squash merge leaves that head out of the base, so a leftover worktree's edits made after the merge would collide
/// with every later change. A new PR of the branch makes them hold again.
#[test]
fn a_merged_branchs_leftover_worktree_holds_nothing() {
    let Two { mut env, mine, theirs, .. } = two("claims-merged-leftover");
    let mut merged = pr("item-2-b", PrState::Merged, Some(super::repo::git(&theirs, &["rev-parse", "HEAD"])));
    merged.merged_at = Some(env.now().minus(std::time::Duration::from_secs(3600)));
    env.as_(&human(), |tx, _| tx.upsert_pr(&merged));
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "leftover"), Verdict::Free);
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
    let mut again = pr("item-2-b", PrState::Open, None);
    (again.url, again.number) = ("https://github.com/acme/acme-app/pull/10".into(), 10);
    env.as_(&human(), |tx, _| tx.upsert_pr(&again));
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine again")).contains("item-2-b"));
}

/// A branch that goes on past its merged head is new work, though its PR merged and none is open: a long-lived or
/// reused branch's later edits hold, so a rival's clash with them is refused, not passed and missed at merge.
#[test]
fn a_branch_that_commits_after_its_merge_still_holds() {
    let Two { mut env, mine, theirs, .. } = two("claims-merged-goes-on");
    let mut merged = pr("item-2-b", PrState::Merged, Some(super::repo::git(&theirs, &["rev-parse", "HEAD"])));
    merged.merged_at = Some(env.now().minus(std::time::Duration::from_secs(3600)));
    env.as_(&human(), |tx, _| tx.upsert_pr(&merged));
    super::repo::git(&theirs, &["commit", "--allow-empty", "-m", "more after the merge"]);
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "after the merge"), Verdict::Free);
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains("item-2-b"));
}

/// A branch named with an item's label after a rekey is that item (its created id): work ordered by the ids stays
/// settled.
#[test]
fn a_branch_named_with_a_rekeyed_label_is_its_item() {
    let mut env = Env::new("claims-rekeyed");
    env.start_session("s1");
    env.start_session("s2");
    let (one, other) = (env.work("invoices"), env.work("totals"));
    let project = loom::config::ProjectConfig { key: "OPS".into(), repos: vec![REPO.into()] };
    env.cfg.work.projects.insert("app".into(), project);
    let ids = [other.clone()];
    let moved = env.as_(&human(), |tx, ctx| ops::rekey::rekey(tx, ctx, ops::rekey::Rekey::Items(&ids), "OPS", false));
    let label = moved.moves[0].to.to_ascii_lowercase();
    let repo = Repo::new(&env.dir);
    let mine = repo.branch("item-1-a", "main");
    let theirs = repo.branch(&format!("{label}-b"), "main");
    edit(&mut env, "s2", &theirs, 3, "theirs");
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains(&format!("{label}-b")));
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, &one, Some(other.as_str())));
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}
