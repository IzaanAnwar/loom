//! Claims before edits: a change git could not merge with a live rival's version of the same
//! file is refused before it is made, naming who holds the file and how to settle it; a change that merges goes
//! through and is reserved, atomically, so the next session's change is judged against it whether it has landed or
//! not. Each test is one row of the rule's table.

// The hook bench runs loom-hook.sh through bash with a ':'-joined PATH and sh scripts as git hooks and fake tools.
#[cfg(unix)]
mod bench;
#[path = "../common/mod.rs"]
mod common;
#[cfg(unix)]
mod cost;
#[cfg(unix)]
mod gate;
mod holds;
#[cfg(unix)]
mod hooks;
#[cfg(unix)]
mod notices;
#[cfg(unix)]
mod push;
#[cfg(unix)]
mod reflog;
mod repo;
#[cfg(unix)]
mod review17;
#[cfg(unix)]
mod settle;

use std::path::{Path, PathBuf};

use common::{Env, human, session};
use loom::cli::app::Caller;
use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::file_claim::{self, Budget, By, Content, Ledger, Proposal, Reason, Verdict, git, held, own};
use loom::domain::ops::{self, Ctx, overlap};
use loom::error::Result;
use loom::store::{EventQuery, Reader, Store, Tx};
use repo::{FILE, Repo, commit, git as run_git, with_line, write};

/// What happens between a change's judgement and its reservation.
type Between = Box<dyn FnMut(&mut Env)>;

const REPO: &str = "acme-app";

/// Two live sessions, each on its own branch of one clone: s1 on item-1-a, s2 on item-2-b.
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
    let mine = repo.branch("item-1-a", "main");
    let theirs = repo.branch("item-2-b", "main");
    Two { env, repo, mine, theirs }
}

/// The store as one caller's hook reaches it; `between` runs once, after the judging and before the first write,
/// where another session's hook could take its own reservation.
struct As<'a> {
    env: &'a mut Env,
    who: Caller,
    between: Option<Between>,
    writes: usize,
}

impl Ledger for As<'_> {
    fn read<T>(&mut self, f: impl FnOnce(&dyn Reader, &Ctx) -> Result<T>) -> Result<T> {
        let now = self.env.now();
        let (who, cfg) = (&self.who, &self.env.cfg);
        self.env.db.read(|r| {
            let ctx = who.resolve(r, cfg, now, Source::Hook)?;
            f(r, &ctx)
        })
    }

    fn write<T>(&mut self, f: impl FnOnce(&mut dyn Tx, &Ctx) -> Result<T>) -> Result<T> {
        self.writes += 1;
        if let Some(between) = self.between.as_mut() {
            between(self.env);
        }
        self.env.try_as(&self.who, Source::Hook, f)
    }
}

fn budget() -> Budget {
    Budget::new(file_claim::BUDGET_TIME, file_claim::BUDGET_BYTES)
}

fn proposal(dir: &Path, edits: &[(&str, Option<&str>, Content)], by: By, call: &str) -> Proposal {
    let b = budget();
    let at = git::worktree(dir, &b).unwrap().expect("a worktree");
    let edits: Vec<(String, Option<String>, Content)> =
        edits.iter().map(|(p, was, c)| (p.to_string(), was.map(str::to_string), c.clone())).collect();
    let tree = git::propose(at, &edits, &b).unwrap();
    Proposal { repo: REPO.into(), tree, by, tool_use: Some(call.into()) }
}

fn bytes(s: &str) -> Content {
    Content::Bytes(s.as_bytes().to_vec())
}

static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A new tool call's id.
fn call() -> String {
    format!("toolu_{}", CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Judges and reserves `p` as `sid` would in its hook.
fn claim(env: &mut Env, sid: &str, p: &Proposal) -> Verdict {
    file_claim::claim(&mut As { env, who: session(sid), between: None, writes: 0 }, p, &budget()).unwrap()
}

/// The tool ended: `sid`'s pending reservations for `call` land.
/// The tool call `call` ended and its edit of `FILE` landed.
fn landed(env: &mut Env, sid: &str, call: &str) {
    env.as_(&session(sid), |tx, ctx| {
        if let Some(res) = held::pending_by_key(&*tx, &held::take_key(call, FILE))? {
            held::settle(tx, ctx, &res, &file_claim::Settle::Land(None))?;
        }
        Ok(())
    });
}

/// Session `sid` edits line `n` of the file in its worktree, as an edit tool through its hooks: judged, reserved,
/// written when it goes through, and settled.
fn edit(env: &mut Env, sid: &str, dir: &Path, n: usize, text: &str) -> Verdict {
    let proposed = with_line(dir, n, text);
    let id = call();
    let p = proposal(dir, &[(FILE, None, bytes(&proposed))], By::Edit, &id);
    let verdict = claim(env, sid, &p);
    if verdict == Verdict::Free {
        write(dir, &proposed);
        landed(env, sid, &id);
    }
    verdict
}

fn events(env: &mut Env, kind: &str) -> Vec<Event> {
    env.db_read(|r| r.events(&EventQuery { kinds: vec![kind.into()], ..Default::default() }))
}

fn refused(v: &Verdict) -> &str {
    match v {
        Verdict::Refused { text, .. } => text,
        Verdict::Free => panic!("the change went through"),
    }
}

/// s2 edited line 3; s1's edit of line 3 would conflict: refused, naming s2's branch and how to settle it, recorded,
/// and nothing written.
#[test]
fn an_edit_that_would_conflict_with_a_live_reservation_is_refused() {
    let Two { mut env, mine, theirs, .. } = two("claims-conflict");
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "theirs"), Verdict::Free);
    commit(&theirs, "work");
    let v = edit(&mut env, "s1", &mine, 3, "mine");
    let text = refused(&v);
    for named in ["item-2-b", FILE, "git rebase item-2-b", "loom work order ITEM-1 --after ITEM-2", "loom coord ack"] {
        assert!(text.contains(named), "{named} in {text}");
    }
    let r = events(&mut env, ty::CLAIM_REFUSED);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].subject.as_deref(), Some("file:acme-app:src/app.rs"));
    assert_eq!(
        (r[0].data["reason"].as_str(), r[0].data["theirs"]["branch"].as_str()),
        (Some("conflict"), Some("item-2-b"))
    );
    assert!(!std::fs::read_to_string(mine.join(FILE)).unwrap().contains("mine"), "nothing was written");
}

/// The same file, other lines: git merges both, so the edit goes through and is reserved.
#[test]
fn an_edit_that_merges_cleanly_goes_through_and_is_reserved() {
    let Two { mut env, mine, theirs, .. } = two("claims-clean");
    edit(&mut env, "s2", &theirs, 3, "theirs");
    assert_eq!(edit(&mut env, "s1", &mine, 30, "mine"), Verdict::Free);
    let takes = events(&mut env, ty::CLAIM_TAKE);
    assert_eq!(takes.len(), 2);
    assert_eq!(takes[1].data["branch"], "item-1-a");
    assert_eq!(events(&mut env, ty::CLAIM_HELD).len(), 2, "both landed");
}

/// s2's edit is reserved but its tool has not finished (pending): s1's conflicting edit is judged against the
/// proposed version all the same, never the old bytes on disk (S1).
#[test]
fn a_pending_reservation_holds_its_lines_before_its_bytes_land() {
    let Two { mut env, mine, theirs, .. } = two("claims-pending");
    let proposed = with_line(&theirs, 3, "theirs");
    let p = proposal(&theirs, &[(FILE, None, bytes(&proposed))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &p), Verdict::Free);
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains("item-2-b"));
    assert_eq!(edit(&mut env, "s1", &mine, 20, "mine"), Verdict::Free, "other lines are free");
}

/// Two hooks race: s1 judged its edit while s2's conflicting reservation was taken between its judging and its
/// write. The write sees the rivals moved, judges s2's too, and refuses (S1).
#[test]
fn a_rival_reserved_while_an_edit_was_judged_is_judged_before_it_lands() {
    let Two { mut env, mine, theirs, .. } = two("claims-race");
    let p1 = proposal(&mine, &[(FILE, None, bytes(&with_line(&mine, 3, "mine")))], By::Edit, &call());
    let p2 = proposal(&theirs, &[(FILE, None, bytes(&with_line(&theirs, 3, "theirs")))], By::Edit, &call());
    let between = move |env: &mut Env| {
        let verdict = claim(env, "s2", &p2);
        assert_eq!(verdict, Verdict::Free, "s2 got in first");
    };
    let mut l = As { env: &mut env, who: session("s1"), between: Some(Box::new(once(between))), writes: 0 };
    let v = file_claim::claim(&mut l, &p1, &budget()).unwrap();
    drop(l);
    assert!(matches!(&v, Verdict::Refused { reason: Reason::Conflict, .. }), "{v:?}");
    assert_eq!(events(&mut env, ty::CLAIM_TAKE).len(), 1, "only s2's");
}

/// `f` the first time only.
fn once(f: impl FnOnce(&mut Env) + 'static) -> impl FnMut(&mut Env) {
    let mut f = Some(f);
    move |env| {
        if let Some(f) = f.take() {
            f(env)
        }
    }
}

/// Rivals keep changing the file while an edit is judged, more often than it retries: refused as busy with its own
/// reason, never let through unjudged.
#[test]
fn rivals_that_keep_moving_refuse_the_edit_as_busy() {
    let Two { mut env, repo, mine, .. } = two("claims-busy");
    let other = repo.branch("item-3-c", "main");
    env.start_session("s3");
    let p1 = proposal(&mine, &[(FILE, None, bytes(&with_line(&mine, 3, "mine")))], By::Edit, &call());
    let between = move |env: &mut Env| {
        let n = 30 + CALLS.load(std::sync::atomic::Ordering::Relaxed) as usize % 10;
        let p = proposal(&other, &[(FILE, None, bytes(&with_line(&other, n, "moving")))], By::Edit, &call());
        assert_eq!(claim(env, "s3", &p), Verdict::Free);
    };
    let mut l = As { env: &mut env, who: session("s1"), between: Some(Box::new(between)), writes: 0 };
    let v = file_claim::claim(&mut l, &p1, &budget()).unwrap();
    let Verdict::Refused { reason, text, .. } = &v else { panic!("let through: {v:?}") };
    assert_eq!(*reason, Reason::Busy);
    assert!(text.contains("busy") && text.contains("retry"), "{text}");
    assert_eq!(l.writes, file_claim::RETRIES + 2, "every retry, then the refusal");
    drop(l);
    let r = events(&mut env, ty::CLAIM_REFUSED);
    assert_eq!(r.last().unwrap().data["reason"], "busy");
}

/// A holder's own reservations never hold its next change, in any worktree.
#[test]
fn a_holders_own_reservations_never_hold_it() {
    let Two { mut env, mine, theirs, .. } = two("claims-own");
    edit(&mut env, "s1", &theirs, 3, "first");
    assert_eq!(edit(&mut env, "s1", &mine, 3, "second"), Verdict::Free);
}

/// Two clones of one repo, both on branch item-1-a, held by two sessions: same branch name, different versions of
/// the file, so the second is judged against the first (S9).
#[test]
fn another_checkout_of_the_same_branch_is_a_rival() {
    let mut env = Env::new("claims-two-clones");
    env.start_session("s1");
    env.start_session("s2");
    let one = Repo::at(&env.dir.join("one"));
    let two = Repo::cloned(&one, &env.dir.join("two"));
    let a = one.branch("item-1-a", "main");
    let b = two.branch("item-1-a", "main");
    assert_eq!(edit(&mut env, "s2", &b, 3, "theirs"), Verdict::Free);
    assert!(refused(&edit(&mut env, "s1", &a, 3, "mine")).contains("item-1-a"));
}

/// Refused, the sessions agree who lands first and record it: the pair is settled and the edit goes through.
#[test]
fn an_acknowledged_pair_edits_freely() {
    let Two { mut env, mine, theirs, .. } = two("claims-ack");
    edit(&mut env, "s2", &theirs, 3, "theirs");
    assert!(matches!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Refused { .. }));
    let acked =
        env.as_(&session("s1"), |tx, ctx| overlap::ack(tx, ctx, REPO, "item-1-a", "item-2-b", "s2 lands first"));
    assert!(acked);
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}

/// The work is ordered (mine lands after theirs): the later branch takes the conflict on its rebase.
#[test]
fn ordered_work_edits_freely() {
    let Two { mut env, mine, theirs, .. } = two("claims-ordered");
    let (one, other) = (env.work("invoices"), env.work("totals"));
    assert_eq!((one.as_str(), other.as_str()), ("ITEM-1", "ITEM-2"));
    edit(&mut env, "s2", &theirs, 3, "theirs");
    env.as_(&human(), |tx, ctx| ops::work::order(tx, ctx, "ITEM-1", Some("ITEM-2")));
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}

/// A session that ended holds nothing.
#[test]
fn an_ended_session_holds_nothing() {
    let Two { mut env, mine, theirs, .. } = two("claims-ended");
    edit(&mut env, "s2", &theirs, 3, "theirs");
    env.as_(&session("s2"), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None).map(drop));
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}

/// A reservation whose branch's PR merged holds nothing: the PR's change is in the base now.
#[test]
fn a_reservation_whose_pr_merged_holds_nothing() {
    let Two { mut env, mine, theirs, .. } = two("claims-merged");
    edit(&mut env, "s2", &theirs, 3, "theirs");
    let mut pr = pr("item-2-b", PrState::Merged, None);
    pr.merged_at = Some(env.now());
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}

fn pr(branch: &str, state: PrState, head: Option<String>) -> Pr {
    Pr {
        also_work: vec![],
        url: "https://github.com/acme/acme-app/pull/9".into(),
        repo: "acme/acme-app".into(),
        number: 9,
        author_id: None,
        branch: Some(branch.into()),
        base: Some("main".into()),
        work_id: None,
        title: Some("Teammate's change".into()),
        state,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: serde_json::Value::Array(vec![]),
        head_sha: head,
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: T0.parse().unwrap(),
        detail: PrDetail { files: vec![FILE.into()], ..Default::default() },
    }
}

const T0: &str = "2026-11-06T09:00:00Z";

/// A teammate's open PR changing line 3, its head in the clone: the PR holds the lines.
#[test]
fn a_teammates_open_pr_holds_its_lines() {
    let Two { mut env, repo, mine, .. } = two("claims-pr");
    let pr_dir = repo.branch("item-3-pr", "main");
    write(&pr_dir, &with_line(&pr_dir, 3, "teammate"));
    let head = commit(&pr_dir, "teammate's change");
    let mut open = pr("item-3-pr", PrState::Open, Some(head));
    open.synced_at = env.now();
    env.as_(&human(), |tx, _| tx.upsert_pr(&open));
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains("#9"));
}

/// git's own rules decide what conflicts: a deletion against a change, and two different binary versions, both
/// conflict; a file emptied on one side and changed elsewhere on the other is a change like any (S5).
#[test]
fn git_judges_deletions_and_binary_files_by_its_own_rules() {
    let Two { mut env, mine, theirs, .. } = two("claims-git-rules");
    let changed = proposal(&theirs, &[(FILE, None, bytes(&with_line(&theirs, 3, "theirs")))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &changed), Verdict::Free);
    let deleted = proposal(&mine, &[(FILE, None, Content::Deleted)], By::Edit, &call());
    assert!(matches!(claim(&mut env, "s1", &deleted), Verdict::Refused { reason: Reason::Conflict, .. }));

    let blob = "assets/logo.bin";
    let theirs_bin = proposal(&theirs, &[(blob, None, Content::Bytes(vec![0, 1, 2, 3]))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &theirs_bin), Verdict::Free);
    let mine_bin = proposal(&mine, &[(blob, None, Content::Bytes(vec![0, 9, 9, 9]))], By::Edit, &call());
    assert!(matches!(claim(&mut env, "s1", &mine_bin), Verdict::Refused { reason: Reason::Conflict, .. }));
    let same_bin = proposal(&mine, &[(blob, None, Content::Bytes(vec![0, 1, 2, 3]))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s1", &same_bin), Verdict::Free, "the same bytes merge");
}

/// A worktree that checks files out with CRLF: its bytes are normalised by the path's attributes as `git add`
/// would before they are compared, so disjoint edits merge (S6).
#[test]
fn worktree_line_endings_are_normalised_before_judging() {
    let Two { mut env, mine, theirs, .. } = two("claims-crlf");
    std::fs::write(mine.join(".gitattributes"), "*.rs text eol=crlf\n").unwrap();
    let crlf = |s: String| s.replace('\n', "\r\n");
    edit(&mut env, "s2", &theirs, 3, "theirs");
    let proposed = crlf(with_line(&mine, 30, "mine"));
    let p = proposal(&mine, &[(FILE, None, bytes(&proposed))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s1", &p), Verdict::Free);
}

/// A branch whose name carries shell syntax: every value in a suggested command is quoted (S10).
#[test]
fn a_refusals_commands_quote_every_value() {
    let Two { mut env, repo, mine, .. } = two("claims-quote");
    let odd = repo.branch("item-2-b;touch$(x)", "main");
    edit(&mut env, "s2", &odd, 3, "theirs");
    let text = refused(&edit(&mut env, "s1", &mine, 3, "mine")).to_string();
    assert!(text.contains("`git rebase 'item-2-b;touch$(x)'`"), "{text}");
    assert!(text.contains("loom coord ack acme-app item-1-a 'item-2-b;touch$(x)'"), "{text}");
}

/// The caller's own file is read the way git records it and nothing more: a symlink is its target, a FIFO is never
/// opened, a path through a symlinked folder or out of the worktree is not judged (S2).
#[cfg(unix)] // symlinks to /etc and a FIFO
#[test]
fn the_callers_file_is_read_as_git_records_it() {
    let Two { env: _env, mine, .. } = two("claims-own-read");
    std::os::unix::fs::symlink("/etc/hosts", mine.join("link")).unwrap();
    std::os::unix::fs::symlink("/etc", mine.join("etc")).unwrap();
    let fifo = mine.join("fifo");
    assert!(std::process::Command::new("mkfifo").arg(&fifo).status().unwrap().success());
    std::fs::write(mine.join("big"), vec![b'x'; 64]).unwrap();
    let rows: [(&str, &str); 6] = [
        ("link", "a link, by its target"),
        ("etc/hosts", "through a symlinked folder"),
        ("../outside", "out of the worktree"),
        ("fifo", "a FIFO"),
        ("big", "past the cap"),
        ("missing", "missing"),
    ];
    for (path, name) in rows {
        let got = own::read(&mine, path, 16);
        let want = match path {
            "link" => own::Own::Link { target: b"/etc/hosts".to_vec() },
            "missing" => own::Own::Missing,
            _ => match got {
                own::Own::Unjudgeable(_) => got.clone(),
                _ => panic!("{name}: {got:?}"),
            },
        };
        assert_eq!(got, want, "{name}");
    }
}

// Round 3 (PR #17 review r2): a claim is either enforced, or the guard says loudly that it isn't. Never silent.

/// Like `two`, with `files` (path, bytes) committed on main before the branches are cut.
fn two_with(name: &str, files: &[(&str, &[u8])]) -> Two {
    let mut env = Env::new(name);
    env.start_session("s1");
    env.start_session("s2");
    let repo = Repo::new(&env.dir);
    for (path, bytes) in files {
        let at = repo.root.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    }
    run_git(&repo.root, &["add", "-A"]);
    run_git(&repo.root, &["commit", "-q", "-m", "files"]);
    let mine = repo.branch("item-1-a", "main");
    let theirs = repo.branch("item-2-b", "main");
    Two { env, repo, mine, theirs }
}

fn reason_of(env: &mut Env) -> String {
    events(env, ty::CLAIM_REFUSED)
        .last()
        .map(|e| e.data["reason"].as_str().unwrap_or_default().to_string())
        .unwrap_or_default()
}

/// s1's HEAD holds a regular file whose bytes are the target of the symlink s2 reserved at that path: the same blob,
/// another type. That is not s2's change in s1's history, so git judges it, and s1's edit conflicts (S16).
#[test]
fn the_same_bytes_as_another_type_are_judged_by_git() {
    let Two { mut env, mine, theirs, .. } = two_with("claims-type", &[("l", b"base")]);
    std::fs::write(mine.join("l"), "target").unwrap();
    run_git(&mine, &["commit", "-q", "-am", "same bytes, a file"]);
    let link = proposal(&theirs, &[("l", None, Content::Link(b"target".to_vec()))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &link), Verdict::Free);
    let p = proposal(&mine, &[("l", None, bytes("mine"))], By::Edit, &call());
    assert!(matches!(claim(&mut env, "s1", &p), Verdict::Refused { reason: Reason::Conflict, .. }));
}

/// The clone that holds s2's reserved version lost its objects: s1's change can't be judged against it, so it is
/// refused under its own reason, naming the holder, until s2's session ends (S17).
#[test]
fn a_reservation_git_can_no_longer_read_refuses_until_its_holder_ends() {
    let mut env = Env::new("claims-gone-store");
    env.start_session("s1");
    env.start_session("s2");
    let one = Repo::at(&env.dir.join("one"));
    let two = Repo::cloned(&one, &env.dir.join("two"));
    let a = one.branch("item-1-a", "main");
    let b = two.branch("item-2-b", "main");
    assert_eq!(edit(&mut env, "s2", &b, 3, "theirs"), Verdict::Free);
    std::fs::rename(two.root.join(".git/objects"), env.dir.join("objects-gone")).unwrap();
    let text = refused(&edit(&mut env, "s1", &a, 30, "elsewhere")).to_string();
    assert_eq!(reason_of(&mut env), "unreadable");
    assert!(text.contains("can't read") && text.contains("item-2-b"), "{text}");
    env.as_(&session("s2"), |tx, ctx| ops::session::end(tx, ctx, "s2", "exit", None).map(drop));
    assert_eq!(edit(&mut env, "s1", &a, 30, "elsewhere"), Verdict::Free, "the holder ended");
}

/// A teammate's open PR whose head this clone lacks can't be judged: refused under its own reason, with the fetch
/// that lets loom judge it (S17: no change goes through unjudged).
#[test]
fn a_pr_head_the_clone_lacks_refuses_with_the_fetch_that_fixes_it() {
    let Two { mut env, mine, .. } = two("claims-unknown-pr");
    let mut open = pr("item-3-pr", PrState::Open, Some("f".repeat(40)));
    open.synced_at = env.now();
    env.as_(&human(), |tx, _| tx.upsert_pr(&open));
    let text = refused(&edit(&mut env, "s1", &mine, 3, "mine")).to_string();
    assert_eq!(reason_of(&mut env), "unreadable");
    assert!(text.contains("git fetch"), "{text}");
}

/// s2's edit of line 3 landed; its next edit (line 30) was reserved and its tool never reported back. The pending
/// one never hides the landed one, however long it waits (S19).
#[test]
fn a_pending_edit_never_hides_its_holders_landed_one() {
    let Two { mut env, mine, theirs, .. } = two("claims-pending-hides");
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "theirs"), Verdict::Free);
    let later = proposal(&theirs, &[(FILE, None, bytes(&with_line(&theirs, 30, "later")))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &later), Verdict::Free);
    env.advance(30);
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains("item-2-b"));
}

/// s2's tool wrote its reserved bytes and its post hook never came: the reservation still holds them (S19).
#[test]
fn a_change_whose_post_hook_never_came_still_holds() {
    let Two { mut env, mine, theirs, .. } = two("claims-no-post");
    let proposed = with_line(&theirs, 3, "theirs");
    let p = proposal(&theirs, &[(FILE, None, bytes(&proposed))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &p), Verdict::Free);
    write(&theirs, &proposed);
    env.advance(30);
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains("item-2-b"));
}

/// s2 discarded its landed change of line 3, then made another change: its next change settles its reservations
/// from its own checkout, so the one the checkout no longer has ends, and s1's edit of line 3 goes through (S12).
#[test]
fn a_change_the_holders_checkout_dropped_ends_at_its_next_change() {
    let Two { mut env, mine, theirs, .. } = two("claims-dropped");
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "theirs"), Verdict::Free);
    run_git(&theirs, &["checkout", "--", FILE]);
    let notes = proposal(&theirs, &[("notes.md", None, bytes("notes\n"))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &notes), Verdict::Free);
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}

/// A PR on s2's branch closed before s2 reserved the file says nothing of the new reservation (S12).
#[test]
fn a_pr_closed_before_the_reservation_does_not_end_it() {
    let Two { mut env, mine, theirs, .. } = two("claims-old-pr");
    let mut old = pr("item-2-b", PrState::Closed, None);
    old.detail.updated_at = Some(env.now().minus(std::time::Duration::from_secs(3600)));
    env.as_(&human(), |tx, _| tx.upsert_pr(&old));
    assert_eq!(edit(&mut env, "s2", &theirs, 3, "theirs"), Verdict::Free);
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains("item-2-b"));
}

/// s1 renamed the file first; s2's later deletion of the old path meets the rename's reservation of both names (S4).
#[test]
fn a_rename_reserved_first_holds_its_old_path() {
    let Two { mut env, mine, theirs, .. } = two("claims-rename-first");
    let content = std::fs::read_to_string(mine.join(FILE)).unwrap();
    let renamed = proposal(&mine, &[("src/core.rs", Some(FILE), bytes(&content))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s1", &renamed), Verdict::Free);
    let deleted = proposal(&theirs, &[(FILE, None, Content::Deleted)], By::Edit, &call());
    assert!(matches!(claim(&mut env, "s2", &deleted), Verdict::Refused { reason: Reason::Conflict, .. }));
}

/// A conflict in a file whose name has a tab is found: git's conflict records are read NUL-delimited (S4).
#[cfg(unix)] // Windows file names can't hold a tab
#[test]
fn a_conflict_in_a_name_with_a_tab_is_found() {
    let name = "src/a\tb.rs";
    let body = repo::numbered(|_| None);
    let Two { mut env, mine, theirs, .. } = two_with("claims-tab", &[(name, body.as_bytes())]);
    let line3 = |s: &str| repo::numbered(|n| (n == 3).then(|| s.to_string()));
    let theirs_p = proposal(&theirs, &[(name, None, bytes(&line3("theirs")))], By::Edit, &call());
    assert_eq!(claim(&mut env, "s2", &theirs_p), Verdict::Free);
    let mine_p = proposal(&mine, &[(name, None, bytes(&line3("mine")))], By::Edit, &call());
    assert!(matches!(claim(&mut env, "s1", &mine_p), Verdict::Refused { reason: Reason::Conflict, .. }));
}

/// A teammate's PR moved to a head that changes the same line between s1's judging and its write: the write sees
/// the PR's head changed and judges it before the reservation lands (S24).
#[test]
fn a_pr_that_moved_while_judged_is_judged_again() {
    let Two { mut env, repo, mine, .. } = two("claims-pr-moved");
    let pr_dir = repo.branch("item-3-pr", "main");
    write(&pr_dir, &with_line(&pr_dir, 30, "teammate elsewhere"));
    let first = commit(&pr_dir, "elsewhere");
    write(&pr_dir, &with_line(&pr_dir, 3, "teammate"));
    let moved = commit(&pr_dir, "the same line");
    let mut open = pr("item-3-pr", PrState::Open, Some(first));
    open.synced_at = env.now();
    env.as_(&human(), |tx, _| tx.upsert_pr(&open));
    let p = proposal(&mine, &[(FILE, None, bytes(&with_line(&mine, 3, "mine")))], By::Edit, &call());
    let between = move |env: &mut Env| {
        let mut synced = open.clone();
        synced.head_sha = Some(moved.clone());
        env.as_(&human(), |tx, _| tx.upsert_pr(&synced));
    };
    let mut l = As { env: &mut env, who: session("s1"), between: Some(Box::new(once(between))), writes: 0 };
    let v = file_claim::claim(&mut l, &p, &budget()).unwrap();
    assert!(matches!(&v, Verdict::Refused { reason: Reason::Conflict, .. }), "{v:?}");
}

/// A refused change leaves nothing in the caller's repo: its objects were only ever in the judging's scratch (S22).
#[test]
fn a_refused_change_writes_nothing_to_the_callers_repo() {
    let Two { mut env, repo, mine, theirs } = two("claims-no-objects");
    edit(&mut env, "s2", &theirs, 3, "theirs");
    let loose = || {
        let out = run_git(&repo.root, &["count-objects", "-v"]);
        out.lines().find_map(|l| l.strip_prefix("count: ")).unwrap().to_string()
    };
    let before = loose();
    let p = proposal(&mine, &[(FILE, None, bytes(&with_line(&mine, 3, "refused bytes")))], By::Edit, &call());
    assert!(matches!(claim(&mut env, "s1", &p), Verdict::Refused { .. }));
    assert_eq!(loose(), before, "no object of the refused change was written");
}

/// A subagent killed without any hook firing: loom judges its run lost by the rule it uses everywhere (its process
/// gone, or `runs.lost_after` without a heartbeat), and its reservations hold nothing from then on.
#[test]
fn a_holder_killed_without_a_hook_releases_once_judged_lost() {
    let Two { mut env, mine, theirs, .. } = two("claims-lost");
    let work = env.work("killed");
    let run = env.subagent("s2", "ag-killed", &work);
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    env.as_(&human(), |tx, _| ops::run::track_agent_process(tx, &run, pid));
    let proposed = with_line(&theirs, 3, "theirs");
    let p = proposal(&theirs, &[(FILE, None, bytes(&proposed))], By::Edit, &call());
    let who = Caller { run_id: Some(run.id.clone()), ..common::agent("s2", "ag-killed") };
    let v = file_claim::claim(&mut As { env: &mut env, who, between: None, writes: 0 }, &p, &budget()).unwrap();
    assert_eq!(v, Verdict::Free);
    assert!(refused(&edit(&mut env, "s1", &mine, 3, "mine")).contains("item-2-b"), "held while the run is live");
    env.as_(&human(), |tx, ctx| ops::run::sweep(tx, ctx).map(drop));
    assert_eq!(env.run(&run.id).exec_state, ExecState::Lost);
    assert_eq!(edit(&mut env, "s1", &mine, 3, "mine"), Verdict::Free);
}

/// A folder on the path is swapped for a symlink to a folder outside the worktree, again and again, while the file
/// is read: the read walks from the worktree's own folder handle without following a link, so it never returns the
/// outside file's bytes (S2).
#[cfg(unix)] // making a symlink needs admin rights on Windows
#[test]
fn a_folder_swapped_for_a_link_while_read_never_reads_outside() {
    let Two { env: _env, mine, .. } = two("claims-own-race");
    let outside = mine.parent().unwrap().join("outside-secret");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("f"), "SECRET").unwrap();
    std::fs::create_dir_all(mine.join("d")).unwrap();
    std::fs::write(mine.join("d/f"), "inside").unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let swapper = {
        let (stop, mine, outside) = (stop.clone(), mine.clone(), outside.clone());
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::fs::rename(mine.join("d"), mine.join("d-real")).unwrap();
                std::os::unix::fs::symlink(&outside, mine.join("d")).unwrap();
                std::fs::remove_file(mine.join("d")).unwrap();
                std::fs::rename(mine.join("d-real"), mine.join("d")).unwrap();
            }
        })
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut leaked = 0;
    while std::time::Instant::now() < until {
        if let own::Own::File { bytes, .. } = own::read(&mine, "d/f", 64)
            && bytes == b"SECRET"
        {
            leaked += 1;
        }
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    swapper.join().unwrap();
    assert_eq!(leaked, 0, "reads that returned the outside file");
}
