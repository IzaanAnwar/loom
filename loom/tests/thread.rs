//! The item thread: the GitHub conversation the sync stores, merged with loom comments and events; comments
//! edited, deleted and mirrored; the agent packet and `next --claim`.

mod common;

use common::*;
use loom::clock::Ts;
use loom::domain::model::*;
use loom::domain::ops;
use loom::error::ErrorCode;
use loom::gh::{pipeline, thread};
use loom::store::Store;

const THREAD: &str = include_str!("../fixtures/gh/graphql-thread.json");
const PR_URL: &str = "https://github.com/acme/acme-app/pull/412";
const ISSUE: &str = "acme/acme-app#31";

fn open_pr(work: &str, at: Ts) -> Pr {
    Pr {
        also_work: vec![],
        url: PR_URL.into(),
        repo: "acme/acme-app".into(),
        number: 412,
        author_id: Some("owner".into()),
        branch: Some("item-1-alerts".into()),
        base: Some("release".into()),
        work_id: Some(work.into()),
        title: Some("Alerts".into()),
        state: PrState::Open,
        review: PrReview::ChangesRequested,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Failure,
        checks: serde_json::json!([]),
        head_sha: Some("h3ad".into()),
        merge_sha: None,
        opened_at: Some(at),
        merged_at: None,
        synced_at: at,
        detail: PrDetail { updated_at: Some(at), ..Default::default() },
    }
}

/// An item with an open PR and a linked issue, and one thread sync of the fixture.
fn synced(name: &str) -> (Env, String) {
    let mut env = Env::new(name);
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    let now = env.now();
    env.as_(&human(), |tx, _| tx.upsert_pr(&open_pr(&w, now)));
    env.as_(&human(), |tx, ctx| ops::issue::link(tx, ctx, &w, ISSUE));
    let (cfg, now) = (env.cfg.clone(), env.now());
    let plan = env.db.read(|r| pipeline::plan(r, &cfg, now)).unwrap();
    let ask = plan.threads.iter().find(|a| a.name == "acme-app").expect("a thread call for the repo").clone();
    assert_eq!(ask.prs.iter().map(|i| i.number).collect::<Vec<_>>(), vec![412]);
    assert_eq!(ask.issues.iter().map(|i| i.parent.as_str()).collect::<Vec<_>>(), vec![ISSUE]);
    let f = pipeline::Fetched {
        renames: Default::default(),
        at: now,
        prs: Err("not asked in this test".into()),
        lineage: None,
        tags: vec![],
        threads: vec![(ask, Ok(serde_json::from_str::<thread::Response>(THREAD).unwrap()))],
        contained: vec![],
        releases: vec![],
        required: vec![],
    };
    let all = env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &plan, f)).unwrap();
    assert_eq!(all.thread, 11);
    (env, w)
}

#[test]
fn the_thread_merges_github_conversation_comments_and_events_oldest_first() {
    let (mut env, w) = synced("thread-merge");
    env.advance(5);
    env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &w, "Ship the 3-day reminder too.", false));
    let t = env.db.read(|r| ops::thread::for_work(r, &w)).unwrap();
    let kinds: Vec<&str> = t.iter().map(|e| e.kind.as_str()).collect();
    for k in ["issue_body", "issue_comment", "pr_body", "pr_comment", "review", "review_comment", "commit", "comment"] {
        assert!(kinds.contains(&k), "{k} in {kinds:?}");
    }
    assert!(kinds.contains(&"created") && kinds.contains(&"issue_linked"));
    assert!(t.windows(2).all(|p| p[0].at <= p[1].at), "oldest first");
    let rc = t.iter().find(|e| e.kind == "review_comment").unwrap();
    assert_eq!(rc.title, "commented on src/alerts/window.rs:42 in acme-app#412");
    assert_eq!(rc.source, ThreadSource::Pr);
    let changes = t.iter().find(|e| e.state.as_deref() == Some("changes_requested")).unwrap();
    assert_eq!(changes.title, "requested changes on acme-app#412");
    assert_eq!(changes.actor_kind, EntryActor::Human, "a teammate's login is their loom actor");
    let commit = t.iter().find(|e| e.kind == "commit" && e.actor.as_deref() == Some("loom builder")).unwrap();
    assert_eq!(commit.actor_kind, EntryActor::Github);
    let mine = t.iter().find(|e| e.kind == "comment").unwrap();
    assert_eq!((mine.source, mine.actor.as_deref()), (ThreadSource::Loom, Some("owner")));
    assert!(t.iter().all(|e| e.kind != "pr_opened"), "the PR body stands for its opening");
}

#[test]
fn comments_are_edited_and_deleted_in_loom_and_agents_touch_only_their_own() {
    let (mut env, w) = synced("thread-edit");
    let c = env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &w, "First take.", false));
    env.advance(1);
    let edited = env.as_(&human(), |tx, ctx| ops::comment::edit(tx, ctx, &c.id, "Second take."));
    assert_eq!((edited.body_md.as_str(), edited.edited_at.is_some()), ("Second take.", true));
    let by_agent = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::comment::edit(tx, ctx, &c.id, "mine now"));
    assert_eq!(by_agent.unwrap_err().code, ErrorCode::Refused);
    let own = env.as_(&session("s1"), |tx, ctx| ops::comment::add(tx, ctx, &w, "Agent note.", false));
    env.as_(&session("s1"), |tx, ctx| ops::comment::delete(tx, ctx, &own.id));
    env.as_(&human(), |tx, ctx| ops::comment::delete(tx, ctx, &c.id));
    let left = env.db.read(|r| r.comments(&w)).unwrap();
    assert!(left.is_empty(), "deleted comments leave the item");
    let again = env.try_as(&human(), Source::Cli, |tx, ctx| ops::comment::edit(tx, ctx, &c.id, "x"));
    assert_eq!(again.unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn a_mirrored_comment_waits_for_the_server_and_its_github_copy_shows_once() {
    let (mut env, w) = synced("thread-mirror");
    let c = env.as_(&human(), |tx, ctx| ops::comment::add(tx, ctx, &w, "QA deploy is green;", true));
    let m = c.mirror.clone().unwrap();
    assert_eq!((m.state, m.target.as_str()), (MirrorState::Pending, ISSUE), "the linked issue comes first");
    let jobs = env.db.read(ops::comment::pending_mirrors).unwrap();
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].body.starts_with("QA deploy is green;") && jobs[0].body.contains("From loom"));
    let url = "https://github.com/acme/acme-app/issues/31#issuecomment-9".to_string();
    env.try_as(&human(), Source::Sync, |tx, ctx| ops::comment::record_mirror(tx, ctx, &jobs[0], &Ok(url.clone())))
        .unwrap();
    assert!(env.db.read(ops::comment::pending_mirrors).unwrap().is_empty());
    let posted = env.db.read(|r| r.comment(&c.id)).unwrap().unwrap().mirror.unwrap();
    assert_eq!((posted.state, posted.url.as_deref()), (MirrorState::Posted, Some(url.as_str())));

    let now = env.now();
    env.as_(&human(), |tx, _| {
        tx.upsert_thread(&GhThread {
            id: "IC_copy".into(),
            work_id: Some(w.clone()),
            parent: ISSUE.into(),
            kind: ThreadKind::IssueComment,
            author: Some("owner-login".into()),
            body_md: jobs[0].body.clone(),
            state: None,
            path: None,
            line: None,
            url: Some(url.clone()),
            created_at: now,
            updated_at: now,
            synced_at: now,
        })
    });
    let t = env.db.read(|r| ops::thread::for_work(r, &w)).unwrap();
    assert!(t.iter().all(|e| e.id != "gh:IC_copy"), "the synced copy is the loom comment");
    assert_eq!(t.iter().filter(|e| e.comment_id.as_deref() == Some(c.id.as_str())).count(), 1);

    let bare = env.work("Nothing linked");
    let refused = env.try_as(&human(), Source::Cli, |tx, ctx| ops::comment::add(tx, ctx, &bare, "x", true));
    assert_eq!(refused.unwrap_err().exit, 2);
}

#[test]
fn the_brief_is_small_and_names_the_next_step() {
    let (mut env, w) = synced("thread-brief");
    let (now, cfg) = (env.now(), env.cfg.clone());
    let b = env.db.read(|r| ops::brief::packet(r, &cfg, &w, now)).unwrap();
    let size = serde_json::to_string(&b).unwrap().len();
    assert!(size < 2600, "{size} bytes");
    assert_eq!(b.recent.len(), 5);
    assert_eq!(b.next, "next: fix the failing checks on app#412");
    assert_eq!(b.prs[0].review, PrReview::ChangesRequested);
}

#[test]
fn next_claim_takes_the_first_startable_item_once() {
    let mut env = Env::new("thread-next");
    env.start_session("s1");
    env.start_session("s2");
    let a = env.work("First");
    let _b = env.work("Second");
    let c1 = env.as_(&session("s1"), |tx, ctx| ops::next::claim_next(tx, ctx, 3, &Default::default()));
    assert_eq!(c1.claimed.as_ref().map(|c| c.target.as_str()), Some(a.as_str()));
    let c2 = env.as_(&session("s2"), |tx, ctx| ops::next::claim_next(tx, ctx, 3, &Default::default()));
    let second = c2.claimed.map(|c| c.target);
    assert!(second.is_some() && second.as_deref() != Some(a.as_str()), "s2 skips s1's claim: {second:?}");
}
