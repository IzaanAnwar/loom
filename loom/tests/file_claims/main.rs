//! Claims before edits (CER-901 step 1.3): an edit, or a commit, that git could not merge with another live
//! branch's change to the same file is refused before it is made, naming who holds the file and how to settle it;
//! anything that would merge cleanly goes through and claims the file. Each test is one row of the rule's table.

#[path = "../common/mod.rs"]
mod common;
mod repo;

use std::path::{Path, PathBuf};

use common::{Env, human, session};
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::file_claim::{By, Edit, Verdict};
use loom::domain::ops::{self, overlap};
use loom::store::EventQuery;
use repo::{FILE, Repo, commit, git, with_line, write};

const REPO: &str = "acme-app";

/// Two live sessions, each on its own branch of one clone: s1 on cer-1-a, s2 on cer-2-b.
struct Two {
    env: Env,
    repo: Repo,
    mine: PathBuf,
    theirs: PathBuf,
}

fn two(name: &str) -> Two {
    let mut env = Env::new(name);
    env.start_session("s1");
    env.start_session("s2");
    let repo = Repo::new(&env.dir);
    let mine = repo.branch("cer-1-a", "main");
    let theirs = repo.branch("cer-2-b", "main");
    Two { env, repo, mine, theirs }
}

fn edit_of(dir: &Path, branch: &str, proposed: String, by: By) -> Edit {
    Edit {
        repo: REPO.into(),
        dir: dir.to_path_buf(),
        branch: branch.into(),
        path: FILE.into(),
        proposed: Some(proposed),
        by,
    }
}

/// Session `sid` edits line `n` of the file in its worktree: judged, recorded, and written when it goes through.
fn edit(env: &mut Env, sid: &str, dir: &Path, branch: &str, n: usize, text: &str) -> Verdict {
    let proposed = with_line(dir, n, text);
    let e = edit_of(dir, branch, proposed.clone(), By::Edit);
    let verdict = judge(env, sid, &e);
    if verdict == Verdict::Free {
        write(dir, &proposed);
    }
    verdict
}

fn judge(env: &mut Env, sid: &str, e: &Edit) -> Verdict {
    env.as_(&session(sid), |tx, ctx| {
        let verdict = ops::file_claim::judge(&*tx, ctx, e)?;
        ops::file_claim::record(tx, ctx, e, &verdict)?;
        Ok(verdict)
    })
}

/// What the hooks record of a session's worktree after it commits: its branch's changed files and head.
fn committed(env: &mut Env, sid: &str, dir: &Path, branch: &str) {
    let head = commit(dir, "work");
    let b = overlap::LocalBranch {
        repo: REPO.into(),
        branch: branch.into(),
        base: Some("main".into()),
        files: vec![FILE.into()],
        session_id: Some(sid.into()),
        head: Some(head),
        at: env.now(),
    };
    env.as_(&human(), |tx, _| overlap::record_local(tx, &b));
}

fn events(env: &mut Env, kind: &str) -> Vec<Event> {
    env.db_read(|r| r.events(&EventQuery { kinds: vec![kind.into()], ..Default::default() }))
}

fn refused(v: &Verdict) -> &str {
    match v {
        Verdict::Refused { text, .. } => text,
        Verdict::Free => panic!("the edit went through"),
    }
}

/// s2 committed a change to line 3; s1's edit of line 3 would conflict: refused, naming s2's branch and how to
/// settle it, and recorded.
#[test]
fn an_edit_that_would_conflict_with_a_live_branch_is_refused() {
    let Two { mut env, mine, theirs, .. } = two("claims-conflict");
    assert_eq!(edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs"), Verdict::Free);
    committed(&mut env, "s2", &theirs, "cer-2-b");
    let v = edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine");
    let text = refused(&v);
    for named in ["cer-2-b", FILE, "git rebase cer-2-b", "loom work order CER-1 --after CER-2", "loom coord ack"] {
        assert!(text.contains(named), "{named} in {text}");
    }
    let r = events(&mut env, ty::CLAIM_REFUSED);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].subject.as_deref(), Some("file:acme-app:src/app.rs"));
    assert_eq!(r[0].data["theirs"]["branch"], "cer-2-b");
    assert!(!std::fs::read_to_string(mine.join(FILE)).unwrap().contains("mine"), "nothing was written");
}

/// The same file, other lines: git merges both, so the edit goes through and claims the file.
#[test]
fn an_edit_that_merges_cleanly_goes_through_and_claims_the_file() {
    let Two { mut env, mine, theirs, .. } = two("claims-clean");
    edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs");
    committed(&mut env, "s2", &theirs, "cer-2-b");
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 30, "mine"), Verdict::Free);
    let takes = events(&mut env, ty::CLAIM_TAKE);
    assert_eq!(takes.len(), 2, "one claim per session and file");
    assert_eq!(takes[1].data["branch"], "cer-1-a");
}

/// s2 has only edited line 3 in its worktree, nothing committed: its claim names the worktree, and s1's
/// conflicting edit is refused all the same.
#[test]
fn an_uncommitted_edit_in_another_worktree_holds_its_lines() {
    let Two { mut env, mine, theirs, .. } = two("claims-uncommitted");
    edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs");
    assert!(refused(&edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine")).contains("cer-2-b"));
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 20, "mine"), Verdict::Free, "other lines are free");
}

/// s1 rebased its branch onto s2's: their change is in its history, so changing those lines again is no conflict.
#[test]
fn a_branch_stacked_on_the_holder_edits_freely() {
    let Two { mut env, mine, theirs, .. } = two("claims-stacked");
    edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs");
    committed(&mut env, "s2", &theirs, "cer-2-b");
    git(&mine, &["rebase", "-q", "cer-2-b"]);
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine on theirs"), Verdict::Free);
}

/// One session's own two branches are its own series, not a collision.
#[test]
fn a_sessions_own_branches_never_hold_each_other() {
    let Two { mut env, mine, theirs, .. } = two("claims-own");
    edit(&mut env, "s1", &theirs, "cer-2-b", 3, "first");
    committed(&mut env, "s1", &theirs, "cer-2-b");
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 3, "second"), Verdict::Free);
}

/// Refused, the sessions agree who lands first and record it: the pair is settled and the edit goes through.
#[test]
fn an_acknowledged_pair_edits_freely() {
    let Two { mut env, mine, theirs, .. } = two("claims-ack");
    edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs");
    assert!(matches!(edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine"), Verdict::Refused { .. }));
    let acked = env.as_(&session("s1"), |tx, ctx| overlap::ack(tx, ctx, REPO, "cer-1-a", "cer-2-b", "s2 lands first"));
    assert!(acked);
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine"), Verdict::Free);
}

/// The work is ordered (mine lands after theirs): the later branch takes the conflict on its rebase.
#[test]
fn ordered_work_edits_freely() {
    let Two { mut env, mine, theirs, .. } = two("claims-ordered");
    let (one, other) = (env.work("invoices"), env.work("totals"));
    assert_eq!((one.as_str(), other.as_str()), ("CER-1", "CER-2"));
    edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs");
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, "CER-1", Some("CER-2")));
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine"), Verdict::Free);
}

/// A session that ended holds nothing: neither its claims nor its branch record.
#[test]
fn an_ended_session_holds_nothing() {
    let Two { mut env, mine, theirs, .. } = two("claims-ended");
    edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs");
    committed(&mut env, "s2", &theirs, "cer-2-b");
    env.as_(&session("s2"), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None).map(drop));
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine"), Verdict::Free);
}

/// A rival whose head this clone lacks (a teammate's PR not fetched) can't be judged, and an unjudged edit is never
/// refused.
#[test]
fn a_rival_git_cannot_read_never_refuses() {
    let Two { mut env, mine, .. } = two("claims-unknown");
    let b = overlap::LocalBranch {
        repo: REPO.into(),
        branch: "cer-2-b".into(),
        base: Some("main".into()),
        files: vec![FILE.into()],
        session_id: Some("s2".into()),
        head: Some("f".repeat(40)),
        at: env.now(),
    };
    env.as_(&human(), |tx, _| overlap::record_local(tx, &b));
    assert_eq!(edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine"), Verdict::Free);
}

/// A teammate's open PR changing line 3, its head in the clone: the PR holds the lines.
#[test]
fn a_teammates_open_pr_holds_its_lines() {
    let Two { mut env, repo, mine, .. } = two("claims-pr");
    let pr_dir = repo.branch("cer-3-pr", "main");
    write(&pr_dir, &with_line(&pr_dir, 3, "teammate"));
    let head = commit(&pr_dir, "teammate's change");
    let pr = Pr {
        also_work: vec![],
        url: "https://github.com/acme/acme-app/pull/9".into(),
        repo: "acme/acme-app".into(),
        number: 9,
        author_id: None,
        branch: Some("cer-3-pr".into()),
        base: Some("main".into()),
        work_id: None,
        title: Some("Teammate's change".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: serde_json::Value::Array(vec![]),
        head_sha: Some(head),
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: env.now(),
        detail: PrDetail { files: vec![FILE.into()], ..Default::default() },
    };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    assert!(refused(&edit(&mut env, "s1", &mine, "cer-1-a", 3, "mine")).contains("#9"));
}

/// Editing a file it already claims records no second claim.
#[test]
fn a_file_is_claimed_once_per_session_and_branch() {
    let Two { mut env, mine, .. } = two("claims-once");
    edit(&mut env, "s1", &mine, "cer-1-a", 3, "one");
    edit(&mut env, "s1", &mine, "cer-1-a", 4, "two");
    assert_eq!(events(&mut env, ty::CLAIM_TAKE).len(), 1);
}

/// The commit backstop: content staged by any means (here a plain write, as a shell edit does) that would conflict
/// is refused at the commit, before it can be pushed.
#[test]
fn a_commit_that_would_conflict_is_refused() {
    let Two { mut env, mine, theirs, .. } = two("claims-commit");
    edit(&mut env, "s2", &theirs, "cer-2-b", 3, "theirs");
    committed(&mut env, "s2", &theirs, "cer-2-b");
    write(&mine, &with_line(&mine, 3, "by sed"));
    git(&mine, &["add", FILE]);
    let staged = git(&mine, &["show", &format!(":{FILE}")]) + "\n";
    let v = judge(&mut env, "s1", &edit_of(&mine, "cer-1-a", staged, By::Commit));
    assert!(refused(&v).contains("commit"));
    assert_eq!(events(&mut env, ty::CLAIM_REFUSED)[0].data["by"], "commit");
}
