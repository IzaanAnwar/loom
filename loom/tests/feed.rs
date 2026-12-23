//! The feed of commits, PRs, CI, deploys and releases; the weekly progress; one identity per person.

mod common;

use common::*;
use loom::config::Config;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

use loom::domain::event::ty;
use loom::domain::model::*;
use loom::domain::ops::{self, feed::FeedFilter};
use loom::gh::node::Response;
use loom::store::{PrQuery, Store};
use serde_json::{Value, json};

const APP: &str = "acme/acme-app";
const ENG: &str = "acme/acme-engineering";

fn url(repo: &str, n: i64) -> String {
    format!("https://github.com/{repo}/pull/{n}")
}

fn cfg_with_alias() -> Config {
    let text = TEST_CONFIG.replace(
        r#"{ id = "cy", name = "Cy", gh_login = "cy-gh" },"#,
        r#"{ id = "cy", name = "Cy", gh_login = "cy-gh", aliases = ["CyOtherLogin"] },"#,
    );
    assert_ne!(text, TEST_CONFIG, "loom.toml lists Cy as the test expects");
    Config::parse(&text, "test").unwrap()
}

struct PrSpec<'a> {
    repo: &'a str,
    n: i64,
    branch: &'a str,
    author: &'a str,
    head: &'a str,
    /// (sha, author login, committed at)
    commits: Vec<(&'a str, &'a str, String)>,
    /// (name, conclusion)
    checks: Vec<(&'a str, &'a str)>,
    merged: Option<(&'a str, String)>,
}

impl PrSpec<'_> {
    fn node(&self) -> Value {
        let rollup = if self.checks.is_empty() {
            Value::Null
        } else {
            let failed = self.checks.iter().any(|(_, c)| *c == "FAILURE");
            let pending = self.checks.iter().any(|(_, c)| c.is_empty());
            let state = if pending {
                "PENDING"
            } else if failed {
                "FAILURE"
            } else {
                "SUCCESS"
            };
            let nodes: Vec<Value> = self
                .checks
                .iter()
                .map(|(name, c)| {
                    json!({"name": name, "status": "COMPLETED",
                    "conclusion": if c.is_empty() { Value::Null } else { json!(c) },
                    "startedAt": "2026-11-03T09:00:00Z", "completedAt": "2026-11-03T09:05:00Z"})
                })
                .collect();
            json!({"state": state, "contexts": {"nodes": nodes}})
        };
        let commits: Vec<Value> = self
            .commits
            .iter()
            .map(|(sha, login, at)| {
                json!({"commit": {"oid": sha, "messageHeadline": format!("commit {sha}"),
                "committedDate": at, "author": {"name": login, "user": {"login": login}}}})
            })
            .collect();
        json!({
            "repository": {"nameWithOwner": self.repo},
            "number": self.n, "title": format!("{}: change", self.branch.to_uppercase().get(..5).unwrap_or("X")),
            "url": url(self.repo, self.n),
            "state": if self.merged.is_some() { "MERGED" } else { "OPEN" }, "isDraft": false,
            "createdAt": "2026-11-03T08:00:00Z",
            "mergedAt": self.merged.as_ref().map(|(_, at)| at.clone()), "closedAt": null, "body": "",
            "headRefName": self.branch, "headRefOid": self.head, "baseRefName": "release",
            "author": {"login": self.author, "__typename": "User"},
            "mergeCommit": self.merged.as_ref().map(|(sha, _)| json!({"oid": sha})),
            "reviewDecision": null, "reviews": {"nodes": []},
            "commits": {"nodes": [{"commit": {"oid": self.head, "statusCheckRollup": rollup}}]},
            "recent": {"totalCount": self.commits.len(), "nodes": commits},
            "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
            "files": {"nodes": [{"path": "src/x.ts"}]}, "updatedAt": "2026-11-03T09:00:00Z", "changedFiles": 1
        })
    }
}

fn sync(env: &mut Env, specs: &[&PrSpec]) {
    let nodes: Vec<Value> = specs.iter().map(|s| s.node()).collect();
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": nodes}}})).unwrap();
    let at = env.now();
    env.as_(&human(), |tx, ctx| {
        ops::people::reconcile(tx, ctx.cfg)?;
        loom::gh::sync::apply(tx, ctx, &resp, &Default::default(), at, None)
    });
}

fn events(env: &mut Env, kind: &str) -> Vec<Event> {
    let q = loom::store::EventQuery { kinds: vec![kind.into()], ..Default::default() };
    env.db.read(|r| r.events(&q)).unwrap()
}

fn feed(env: &mut Env, f: FeedFilter) -> ops::feed::Feed {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::feed::page(r, &ctx, &f)
        })
        .unwrap()
}

fn texts(f: &ops::feed::Feed) -> Vec<String> {
    f.rows.iter().map(|r| r.text.clone()).collect()
}

fn at(mins: i64) -> String {
    let t0: loom::clock::Ts = T0.parse().unwrap();
    loom::clock::Ts::from_unix_ms(t0.unix_ms() + mins * 60_000).to_string()
}

#[test]
fn every_login_of_a_person_is_one_identity() {
    let mut env = Env::new("feed-identity");
    env.cfg = cfg_with_alias();
    // An older sync made an actor of the login the config didn't know yet, with a PR and an item on it.
    env.as_(&human(), |tx, _| {
        tx.upsert_actor(&Actor {
            id: "cy-gh".into(),
            kind: ActorKind::Human,
            name: None,
            gh_login: Some("cy-gh".into()),
            linear_id: None,
            is_self: false,
        })
    });
    let old = PrSpec {
        repo: APP,
        n: 770,
        branch: "dnssec",
        author: "cy-gh",
        head: "aaa1111",
        commits: vec![],
        checks: vec![],
        merged: Some(("m770", at(-60))),
    };
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [old.node()]}}})).unwrap();
    let now = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &Default::default(), now, None));
    let alias = PrSpec { n: 771, author: "CyOtherLogin", head: "bbb2222", merged: Some(("m771", at(-30))), ..old };
    env.advance(1);
    sync(&mut env, &[&alias]);

    let prs = env.db.read(|r| r.prs(&PrQuery::default())).unwrap();
    assert!(prs.iter().all(|p| p.author_id.as_deref() == Some("cy")), "{prs:?}");
    let actors = env.db.read(|r| r.actors()).unwrap();
    assert!(!actors.iter().any(|a| a.id == "cy-gh"), "the login's actor folded into the person");
    let me = actors.iter().find(|a| a.id == "cy").unwrap();
    assert_eq!(me.gh_login.as_deref(), Some("cy-gh"));

    let (cfg, now) = (env.cfg.clone(), env.now());
    let team = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::progress::team(r, &ctx, None)
        })
        .unwrap();
    let cy = team.people.iter().find(|p| p.id == "cy").unwrap();
    assert_eq!(cy.merged_count, 2, "Team counts merged PRs, both logins");
    assert!(team.people.iter().any(|p| p.id == "bo"), "Bo is on the team");
    let progress = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::progress::progress(r, &ctx, Some(2))
        })
        .unwrap();
    let flow = progress.people.iter().find(|p| p.id == "cy").unwrap();
    assert_eq!(flow.merged.iter().sum::<u32>(), 2, "Progress counts the same merges as Team");
}

#[test]
fn commits_and_ci_are_read_per_pr_head() {
    let mut env = Env::new("feed-ingest");
    let work = env.work("Feed");
    let branch = format!("{}-feed", work.to_lowercase());
    let mut spec = PrSpec {
        repo: APP,
        n: 504,
        branch: &branch,
        author: "owner-login",
        head: "c2c2c2c",
        commits: vec![("c1c1c1c", "owner-login", at(-20)), ("c2c2c2c", "OwnerAlias", at(-10))],
        checks: vec![("build", "SUCCESS"), ("e2e (chromium)", "SUCCESS"), ("e2e (webkit)", "FAILURE")],
        merged: None,
    };
    sync(&mut env, &[&spec]);
    assert_eq!(events(&mut env, ty::COMMIT_SEEN).len(), 2);
    let ci = events(&mut env, ty::PR_CI);
    assert_eq!(ci.len(), 1);
    assert_eq!(ci[0].outcome.as_deref(), Some("fail"));
    assert_eq!(ci[0].data["e2e"], json!({"passed": 1, "total": 2}));
    assert_eq!(ci[0].data["failed"], json!(["e2e (webkit)"]));

    env.advance(1);
    sync(&mut env, &[&spec]);
    assert_eq!(events(&mut env, ty::COMMIT_SEEN).len(), 2, "a rerun on the same head adds nothing");
    assert_eq!(events(&mut env, ty::PR_CI).len(), 1);

    // A re-run passes on the same head: a second CI record; then a new commit moves the head.
    spec.checks = vec![("build", "SUCCESS"), ("e2e (chromium)", "SUCCESS"), ("e2e (webkit)", "SUCCESS")];
    env.advance(1);
    sync(&mut env, &[&spec]);
    spec.commits.push(("c3c3c3c", "owner-login", at(5)));
    spec.head = "c3c3c3c";
    spec.checks = vec![("build", "")];
    env.advance(10);
    sync(&mut env, &[&spec]);
    assert_eq!(events(&mut env, ty::COMMIT_SEEN).len(), 3);
    let ci = events(&mut env, ty::PR_CI);
    assert_eq!(
        ci.iter().map(|e| e.outcome.clone().unwrap()).collect::<Vec<_>>(),
        ["fail", "ok"],
        "pending isn't a result"
    );

    let f = feed(&mut env, FeedFilter { kind: Some("ci".into()), ..Default::default() });
    assert_eq!(
        texts(&f),
        [
            "CI passed on app #504 at c2c2c2c: 3/3 checks · E2E 2/2",
            "CI failed on app #504 at c2c2c2c: e2e (webkit) · E2E 1/2 (2/3 passed)",
        ]
    );
    let pushes = feed(&mut env, FeedFilter { kind: Some("push".into()), ..Default::default() });
    assert_eq!(pushes.rows.len(), 1, "one person's commits close together are one line: {:?}", texts(&pushes));
    assert_eq!(pushes.rows[0].text, format!("Owner pushed 3 commits to {branch}"));
    assert_eq!(pushes.rows[0].person.as_deref(), Some("owner"), "the owner's other login is the owner");
    assert_eq!(pushes.rows[0].works.iter().map(|w| w.id.clone()).collect::<Vec<_>>(), std::slice::from_ref(&work));
}

#[test]
fn a_sessions_push_takes_the_commits_github_shows_and_its_pr() {
    let mut env = Env::new("feed-attribution");
    let work = env.work("Stages");
    let branch = format!("{}-stages", work.to_lowercase());
    env.start_session("s1");
    let session_name = env.db.read(|r| r.session("s1")).unwrap().map(|s| s.name.unwrap_or(s.id)).unwrap();
    env.advance(1);
    let b = branch.clone();
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_PUSH).subject(b.as_str()).data(json!({"refs": [b], "repo": ENG}))
    });
    let spec = PrSpec {
        repo: ENG,
        n: 52,
        branch: &branch,
        author: "owner-login",
        head: "d3",
        commits: vec![
            ("d1d1d1d", "owner-login", at(-5)),
            ("d2d2d2d", "owner-login", at(-4)),
            ("d3d3d3d", "owner-login", at(0)),
        ],
        checks: vec![],
        merged: None,
    };
    env.advance(1);
    sync(&mut env, &[&spec]);
    let f = feed(&mut env, FeedFilter { work: Some(work.clone()), ..Default::default() });
    let push = f.rows.iter().find(|r| r.kind == "push").expect("a push line");
    assert_eq!(push.text, format!("{session_name} pushed 3 commits to {branch}"));
    assert_eq!(push.session_id.as_deref(), Some("s1"));
    assert_eq!(push.pr.as_ref().map(|p| p.number), Some(52));
    let opened = f.rows.iter().find(|r| r.kind == "pr" && r.verb == "opened").expect("an opened line");
    assert_eq!(opened.session_id.as_deref(), Some("s1"), "the PR is the session's that pushed its branch");
    assert!(opened.text.starts_with(&format!("{session_name} opened engineering #52")), "{}", opened.text);
}

#[test]
fn a_merge_carries_its_qa_deploy_and_e2e_and_a_prod_tag_is_its_own_line() {
    let mut env = Env::new("feed-deploys");
    let a = env.work("A");
    let b = env.work("B");
    let branch = format!("{}-x", a.to_lowercase());
    let spec = PrSpec {
        repo: APP,
        n: 504,
        branch: &branch,
        author: "owner-login",
        head: "e1",
        commits: vec![],
        checks: vec![],
        merged: Some(("m504m504", at(0))),
    };
    let mut node = spec.node();
    node["title"] = json!(format!("{a}/{}: one PR, two items", b.trim_start_matches("ITEM-")));
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let now = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &Default::default(), now, None));
    let run = |workflow: &str, branch: &str, ok: bool| {
        json!({"repo": APP, "sha": "m504m504", "workflow": workflow, "branch": branch,
               "conclusion": if ok { "success" } else { "failure" }, "pr": url(APP, 504)})
    };
    for (n, (w, on, ok)) in [
        ("Build and Deploy", "release", true),
        ("Playwright E2E", "release", true),
        ("Build and Deploy", "rel-v0.3.40", true),
    ]
    .into_iter()
    .enumerate()
    {
        env.advance(1);
        let data = run(w, on, ok);
        env.emit(&human(), Source::Sync, |ctx| {
            ctx.event(ty::DEPLOY_FINISHED)
                .work(Some(&a))
                .subject(format!("https://github.com/x/runs/{n}"))
                .outcome(if ok { "ok" } else { "fail" })
                .data(data)
        });
    }
    let f = feed(&mut env, FeedFilter { kind: Some("pr,deploy".into()), ..Default::default() });
    let lines = texts(&f);
    let title = format!("{a}/{}: one PR, two items", b.trim_start_matches("ITEM-"));
    let merged_line = format!("app #504 merged into release → QA deploy ✓ → E2E run ✓: {title}");
    assert!(lines.contains(&merged_line), "{lines:?}");
    assert!(lines.contains(&"app rel-v0.3.40 deployed to prod ✓".to_string()), "{lines:?}");
    let merged = f.rows.iter().find(|r| r.verb == "merged").unwrap();
    let mut items: Vec<String> = merged.works.iter().map(|w| w.id.clone()).collect();
    items.sort();
    assert_eq!(items, [a.clone(), b.clone()], "one line for a PR that delivers two items");
    assert_eq!(f.rows.iter().filter(|r| r.verb == "merged").count(), 1);
}

#[test]
fn the_feed_filters_and_pages_without_loading_everything() {
    let mut env = Env::new("feed-filters");
    let a = env.work("A");
    let b = env.work("B");
    env.start_session("s1");
    for (i, (w, repo)) in [(&a, APP), (&b, ENG), (&a, APP)].into_iter().enumerate() {
        env.advance(1);
        let branch = format!("{}-{i}", w.to_lowercase());
        env.emit(&session("s1"), Source::Hook, |ctx| {
            ctx.event(ty::GIT_PUSH).work(Some(w)).subject(branch.as_str()).data(json!({"refs": [], "repo": repo}))
        });
    }
    let teammate = PrSpec {
        repo: ENG,
        n: 9,
        branch: "ana-fix",
        author: "ana-gh",
        head: "f1",
        commits: vec![("f1f1f1f", "ana-gh", at(1))],
        checks: vec![],
        merged: None,
    };
    env.advance(1);
    sync(&mut env, &[&teammate]);

    let only = |f: &ops::feed::Feed| f.rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    let all = feed(&mut env, FeedFilter::default());
    let by_work = feed(&mut env, FeedFilter { work: Some(a.clone()), ..Default::default() });
    assert!(by_work.rows.iter().all(|r| r.works.iter().any(|w| w.id == a)), "{:?}", only(&by_work));
    assert_eq!(by_work.rows.iter().filter(|r| r.kind == "push").count(), 2);
    let by_repo = feed(&mut env, FeedFilter { repo: Some("engineering".into()), ..Default::default() });
    assert!(by_repo.rows.iter().all(|r| r.repo.as_deref() == Some("engineering")), "{:?}", only(&by_repo));
    assert!(by_repo.rows.len() >= 2);
    let ana = feed(&mut env, FeedFilter { person: Some("ana".into()), ..Default::default() });
    assert!(!ana.rows.is_empty() && ana.rows.iter().all(|r| r.person.as_deref() == Some("ana")));
    let by_session =
        feed(&mut env, FeedFilter { session: Some("s1".into()), kind: Some("push".into()), ..Default::default() });
    assert_eq!(by_session.rows.len(), 3);
    assert!(feed_err(&mut env, FeedFilter { kind: Some("tool".into()), ..Default::default() }));

    let first = feed(&mut env, FeedFilter { limit: Some(2), ..Default::default() });
    assert_eq!(first.rows.len(), 2);
    let mut seen = only(&first);
    let mut next = first.next.clone();
    while let Some(cursor) = next {
        let page = feed(&mut env, FeedFilter { limit: Some(2), before: Some(cursor), ..Default::default() });
        seen.extend(only(&page));
        next = page.next;
    }
    assert_eq!(seen, only(&all), "pages are the whole feed, each line once, newest first");
    let cut: loom::clock::Ts = at(2).parse().unwrap();
    let recent = feed(&mut env, FeedFilter { since: Some(cut), limit: Some(2), ..Default::default() });
    let want: Vec<String> = all.rows.iter().filter(|r| r.at >= cut).map(|r| r.id.clone()).collect();
    assert!(want.len() > 2 && want.len() < all.rows.len(), "{want:?}");
    assert_eq!(only(&recent), want[..2], "the read stops at its time, newest first");
    let rest = feed(&mut env, FeedFilter { since: Some(cut), before: recent.next.clone(), ..Default::default() });
    assert_eq!([only(&recent), only(&rest)].concat(), want, "the next page keeps to the time");
    assert_eq!(rest.next, None);
    let latest = all.rows.iter().map(|r| r.upd_seq).max().unwrap();
    let changed = feed(&mut env, FeedFilter { changed_after: Some(latest), ..Default::default() });
    assert!(changed.rows.is_empty(), "nothing changed since the newest line");
}

fn feed_err(env: &mut Env, f: FeedFilter) -> bool {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            Ok(ops::feed::page(r, &ctx, &f).is_err())
        })
        .unwrap()
}

#[test]
fn progress_counts_each_week_and_the_time_in_each_stage() {
    let mut env = Env::new("feed-progress");
    // T0 is Tuesday 2026-11-03 10:00 UTC; an item starts, opens a PR 2 h later, merges after 4 h more.
    let a = env.work("A");
    env.builder("s1", &a).unwrap();
    env.advance(120);
    let spec = PrSpec {
        repo: ENG,
        n: 1,
        branch: "item-1-a",
        author: "owner-login",
        head: "a1",
        commits: vec![],
        checks: vec![],
        merged: None,
    };
    let mut node = spec.node();
    node["headRefName"] = json!(format!("{}-a", a.to_lowercase()));
    let open: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node.clone()]}}})).unwrap();
    let now = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &open, &Default::default(), now, None));
    env.advance(240);
    node["state"] = json!("MERGED");
    node["mergedAt"] = json!(env.now().to_string());
    node["mergeCommit"] = json!({"oid": "m1m1m1m1"});
    let merged: Response = serde_json::from_value(json!({"data": {"done": {"nodes": [node]}}})).unwrap();
    let now = env.now();
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &merged, &Default::default(), now, None));
    // A week later, engineering (no QA) is installed: in prod.
    env.advance(7 * 24 * 60);
    let w = a.clone();
    env.emit(&human(), Source::Cli, |ctx| {
        ctx.event(ty::INSTALL_RECORDED)
            .work(Some(&w))
            .subject("acme/acme-engineering@m1m1m1m1")
            .data(json!({"repo": ENG, "sha": "m1m1m1m1", "prs": [url(ENG, 1)]}))
    });
    assert_eq!(env.state(&a).stage, Stage::InProd);

    let (cfg, now) = (env.cfg.clone(), env.now());
    let p = env
        .db
        .read(|r| {
            let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
            ops::progress::progress(r, &ctx, Some(2))
        })
        .unwrap();
    assert_eq!(p.weeks.len(), 2);
    assert_eq!(p.weeks[0].start.to_string(), "2026-11-02T00:00:00.000Z");
    let w0 = &p.weeks[0];
    let w1 = &p.weeks[1];
    assert_eq!((w0.started, w0.merged, w0.shipped), (1, 1, 0));
    assert_eq!((w1.started, w1.merged, w1.shipped), (0, 0, 1));
    let hours = |s: Stage| p.stages.iter().find(|x| x.stage == s).unwrap().median_h;
    assert_eq!(hours(Stage::Building), Some(2.0), "building from the run's start to the PR");
    assert_eq!(hours(Stage::InPr), Some(4.0), "in PR from the PR to its merge");
    assert_eq!(hours(Stage::Merged), Some(7.0 * 24.0), "merged until it shipped");
    let me = p.people.iter().find(|x| x.id == "owner").unwrap();
    assert_eq!(me.merged, [1, 0]);
    assert!(p.people.iter().any(|x| x.id == "cy") && p.people[0].id == "owner", "config order, never ranked");
}

#[test]
fn a_replay_lands_on_the_same_feed_and_adds_no_stage_history_twice() {
    let mut env = Env::new("feed-rebuild");
    let a = env.work("A");
    env.start_session("s1");
    env.builder("s1", &a).unwrap();
    let branch = format!("{}-x", a.to_lowercase());
    let b = branch.clone();
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event(ty::GIT_PUSH).subject(b.as_str()).data(json!({"repo": APP}))
    });
    let spec = PrSpec {
        repo: APP,
        n: 7,
        branch: &branch,
        author: "owner-login",
        head: "z2",
        commits: vec![("z1z1z1z", "owner-login", at(-1))],
        checks: vec![("build", "SUCCESS")],
        merged: None,
    };
    env.advance(1);
    sync(&mut env, &[&spec]);
    let before = feed(&mut env, FeedFilter::default());
    let stages = events(&mut env, ty::WORK_STAGE_CHANGED).len();
    env.as_(&human(), |tx, ctx| ops::rebuild::rebuild(tx, ctx));
    let after = feed(&mut env, FeedFilter::default());
    assert_eq!(texts(&before), texts(&after));
    assert_eq!(events(&mut env, ty::WORK_STAGE_CHANGED).len(), stages, "live stage changes are not replayed again");
}
