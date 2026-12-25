//! The whole sync (PRs, people's issues, deploys, tags), its health, the QA deploy before QA verified, the
//! write-back plan, session claims and the merge guard, and the home screen built from them.

mod common;

use std::path::Path;
use std::process::Command;

use common::*;
use loom::clock::Ts;
use loom::domain::input::EvidenceAdd;
use loom::domain::model::*;
use loom::domain::ops;
use loom::error::ErrorCode;
use loom::gh::{lineage, node, pipeline, writeback};
use loom::store::{IssueQuery, Store};

const REPOS: &str = include_str!("../fixtures/gh/graphql-repos.json");
const LINEAGE: &str = include_str!("../fixtures/gh/graphql-lineage.json");
const SHA: &str = "3f9a2c1d00";

fn merged_pr(work: &str, at: Ts) -> Pr {
    Pr {
        also_work: vec![],
        url: "https://github.com/acme/acme-app/pull/9".into(),
        repo: "acme/acme-app".into(),
        number: 9,
        author_id: Some("owner".into()),
        branch: Some("item-1-alerts".into()),
        base: Some("release".into()),
        work_id: Some(work.into()),
        title: Some("Alerts".into()),
        state: PrState::Merged,
        review: PrReview::Approved,
        awaiting: PrAwaiting::None,
        review_rounds: 1,
        ci: CiState::Success,
        checks: serde_json::json!([]),
        head_sha: Some("h3ad".into()),
        merge_sha: Some(SHA.into()),
        opened_at: Some(at),
        merged_at: Some(at),
        synced_at: at,
        detail: Default::default(),
    }
}

fn plan(env: &mut Env) -> pipeline::Plan {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db.read(|r| pipeline::plan(r, &cfg, now)).unwrap()
}

fn fetched(env: &Env, prs: Result<&str, &str>) -> pipeline::Fetched {
    pipeline::Fetched {
        renames: Default::default(),
        at: env.now(),
        prs: prs.map(|t| serde_json::from_str::<node::Response>(t).unwrap().into()).map_err(str::to_string),
        lineage: Some(Ok(serde_json::from_str::<lineage::Response>(LINEAGE).unwrap())),
        tags: vec![("acme/acme-app".into(), SHA.into(), Ok(vec!["rel-v0.3.26".into()]))],
        threads: vec![],
        contained: vec![],
        releases: vec![],
        required: vec![],
    }
}

fn sync(env: &mut Env, prs: Result<&str, &str>) -> pipeline::SyncAll {
    let mut p = plan(env);
    p.lineage.commits = vec![("acme/acme-app".into(), SHA.into())];
    p.lineage.people = vec!["CyOtherLogin".into()];
    let f = fetched(env, prs);
    env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &p, f)).unwrap()
}

fn qa(env: &mut Env, work: &str) -> loom::error::Result<Evidence> {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::QaVerified,
        proof_n: None,
        revision: None,
        reference: None,
        body_md: qa_body(SHA),
        ok: true,
        flags: vec![],
    };
    env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &input))
}

#[test]
fn a_sync_records_issues_deploys_tags_and_the_qa_deploy_then_qa_verified_can_pass() {
    let mut env = Env::new("lineage-sync");
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    let now = env.now();
    env.as_(&human(), |tx, _| tx.upsert_pr(&merged_pr(&w, now)));
    let refused = qa(&mut env, &w).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Refused, "no QA deploy seen yet: {}", refused.message);
    assert!(refused.message.contains("acme-app#9"), "{}", refused.message);

    let all = sync(&mut env, Ok(REPOS));
    assert!(all.prs.is_some() && all.health.ok_at.is_some() && !all.health.failing());
    assert_eq!(all.qa_deploys.len(), 1, "the passing Build and Deploy on release; not the running tag build");
    let again = sync(&mut env, Ok(REPOS));
    assert!(again.qa_deploys.is_empty(), "once per run");

    let issues = env.db.read(|r| r.issues(&IssueQuery::default())).unwrap();
    assert_eq!(issues.len(), 2);
    let deploys = env.db.read(|r| r.deploys("acme/acme-app", SHA)).unwrap();
    assert_eq!(deploys.len(), 2);

    let work = env.state(&w);
    let cfg = env.cfg.clone();
    let lin = env.db.read(|r| ops::lineage::for_work(r, &cfg, now, &work)).unwrap();
    let pr = &lin.prs[0];
    assert_eq!(pr.tags.as_ref().unwrap().tags, vec!["rel-v0.3.26".to_string()]);
    assert!(lin.stages.qa_deployed && !lin.stages.qa_verified && lin.stages.prs_merged == 1);
    assert_eq!(pr.prod.as_ref().unwrap().service, "app");

    qa(&mut env, &w).unwrap();
    assert_eq!(env.state(&w).state, WorkState::Done);
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn commit(dir: &Path, msg: &str) -> String {
    git(dir, &["commit", "-q", "--allow-empty", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A clone of acme-app under `root` where #10's merge contains #9's and #11 is on a side branch; works
/// ITEM-1..3 hold the merged PRs #9..#11.
fn three_merges(env: &mut Env, root: &Path) -> [(String, String); 3] {
    let clone = root.join("acme-app");
    std::fs::create_dir_all(&clone).unwrap();
    git(&clone, &["init", "-q", "-b", "release"]);
    git(&clone, &["config", "user.email", "t@example.com"]);
    git(&clone, &["config", "user.name", "t"]);
    commit(&clone, "first");
    let side = commit(&clone, "Merge pull request #11");
    git(&clone, &["reset", "-q", "--hard", "HEAD~1"]);
    let earlier = commit(&clone, "Merge pull request #9");
    let head = commit(&clone, "Merge pull request #10");
    let now = env.now();
    let mut out = Vec::new();
    for (n, sha) in [(9, earlier), (10, head), (11, side)] {
        let w = env.work(&format!("PR {n}"));
        let pr = Pr {
            also_work: vec![],
            url: format!("https://github.com/acme/acme-app/pull/{n}"),
            number: n,
            merge_sha: Some(sha.clone()),
            ..merged_pr(&w, now)
        };
        env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
        out.push((w, sha));
    }
    out.try_into().unwrap()
}

/// A sync where #10's merge is the only commit asked about and its QA deploy passed.
fn sync_head(env: &mut Env, head: &str) -> pipeline::SyncAll {
    let mut p = plan(env);
    p.lineage.commits = vec![("acme/acme-app".into(), head.into())];
    let resp: lineage::Response = serde_json::from_str(LINEAGE).unwrap();
    let contained = pipeline::contained(&p, &resp, env.now());
    let f = pipeline::Fetched {
        renames: Default::default(),
        at: env.now(),
        prs: Err("not asked in this test".into()),
        lineage: Some(Ok(resp)),
        tags: vec![],
        threads: vec![],
        contained,
        releases: vec![],
        required: vec![],
    };
    env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &p, f)).unwrap()
}

fn qa_on(env: &mut Env, work: &str, sha: &str) -> loom::error::Result<Evidence> {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::QaVerified,
        proof_n: None,
        revision: None,
        reference: None,
        body_md: qa_body(sha),
        ok: true,
        flags: vec![],
    };
    env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &input))
}

#[test]
fn a_qa_deploy_of_a_later_merge_deploys_the_earlier_merges_it_contains_only() {
    let mut env = Env::new("lineage-contained");
    env.start_session("s1");
    let root = env.dir.join("clones");
    env.cfg.gh.clones = Some(root.to_string_lossy().into_owned());
    let [(earlier, a), (head, x), (side, n)] = three_merges(&mut env, &root);

    let all = sync_head(&mut env, &x);
    assert_eq!(all.qa_deploys.len(), 2, "#10's own deploy and #9's, which it contains");
    let ev = env.db.read(|r| r.evidence(&earlier)).unwrap();
    let deploy = ev.iter().find(|e| e.kind == EvidenceKind::QaDeploy).unwrap();
    assert_eq!(deploy.revision.as_deref(), Some(a.as_str()));
    assert_eq!(deploy.reference.as_deref(), Some("https://github.com/acme/acme-app/actions/runs/101"));
    assert!(deploy.body_md.contains(&x[..10]) && deploy.body_md.contains("/pull/10"), "{}", deploy.body_md);

    qa_on(&mut env, &earlier, &a).unwrap();
    qa_on(&mut env, &head, &x).unwrap();
    let refused = qa_on(&mut env, &side, &n).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Refused, "#11 is not in the deployed commit");
    assert!(refused.message.contains("acme-app#11"), "{}", refused.message);

    assert!(sync_head(&mut env, &x).qa_deploys.is_empty(), "once per run");
}

#[test]
fn without_a_clone_only_the_deployed_merge_itself_is_credited() {
    let mut env = Env::new("lineage-contained-no-clone");
    env.start_session("s1");
    let root = env.dir.join("clones");
    let [(earlier, _), (_, x), _] = three_merges(&mut env, &root);
    env.cfg.gh.clones = Some(env.dir.join("elsewhere").to_string_lossy().into_owned());

    assert!(plan(&mut env).undeployed.is_empty());
    let all = sync_head(&mut env, &x);
    assert_eq!(all.qa_deploys.len(), 1);
    assert!(all.health.warnings.iter().all(|w| !w.starts_with("merges in")), "{:?}", all.health.warnings);
    let refused = qa(&mut env, &earlier).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Refused);
}

#[test]
fn a_failed_sync_is_recorded_and_its_recovery_too() {
    let mut env = Env::new("lineage-fail");
    let all = sync(&mut env, Err("gh api graphql failed: HTTP 502"));
    assert!(all.prs.is_none());
    assert!(all.health.failing());
    assert_eq!(all.health.error.as_deref(), Some("gh api graphql failed: HTTP 502"));
    let health = env.db.read(pipeline::SyncHealth::read).unwrap();
    assert!(health.failing(), "kept in the database for every panel");
    env.advance(2);
    let ok = sync(&mut env, Ok(REPOS));
    assert!(!ok.health.failing() && ok.health.error.is_none());
    let kinds: Vec<String> = env
        .db
        .read(|r| {
            r.events(&loom::store::EventQuery {
                kinds: vec!["sync.failed".into(), "sync.recovered".into()],
                ..Default::default()
            })
        })
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    assert_eq!(kinds, vec!["sync.failed", "sync.recovered"]);
}

#[test]
fn only_owner_linked_issues_are_written_back_once_done_then_released() {
    let mut env = Env::new("lineage-writeback");
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    let by_agent = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::issue::link(tx, ctx, &w, "acme/acme-app#12"));
    assert_eq!(by_agent.unwrap_err().code, ErrorCode::Refused);
    env.as_(&human(), |tx, ctx| ops::issue::link(tx, ctx, &w, "https://github.com/acme/acme-app/issues/12"));
    assert!(env.db.read(writeback::plan).unwrap().is_empty(), "nothing to say while in progress");

    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &w, WorkState::Done));
    let writes = env.db.read(writeback::plan).unwrap();
    assert_eq!((writes.len(), writes[0].step, writes[0].close), (1, "done", false));
    let wr = writes[0].clone();
    env.as_(&human(), |tx, ctx| writeback::record(tx, ctx, &wr, &Ok(())));
    assert!(env.db.read(writeback::plan).unwrap().is_empty(), "written once");

    env.as_(&human(), |tx, _| {
        let mut work = tx.work(&w)?.unwrap();
        work.released_in = Some("REL-1".into());
        tx.update_work(&work)
    });
    let writes = env.db.read(writeback::plan).unwrap();
    assert_eq!((writes[0].step, writes[0].close), ("released", true));
}

#[test]
fn an_issue_an_agent_linked_under_full_access_is_written_back() {
    let mut env = Env::new("lineage-writeback-granted");
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let link = env.as_(&session("s1"), |tx, ctx| ops::issue::link(tx, ctx, &w, "acme/acme-app#12"));
    assert_eq!(link.linked_by, "agent:main");
    env.as_(&human(), |tx, ctx| ops::work::move_to(tx, ctx, &w, WorkState::Done));
    let writes = env.db.read(writeback::plan).unwrap();
    assert_eq!((writes.len(), writes[0].step), (1, "done"), "the agent linked it for the owner");
}

#[test]
fn sessions_claim_their_work_and_another_session_cannot_merge_their_pr() {
    let mut env = Env::new("lineage-claims");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Navbar");
    env.builder("s1", &w).unwrap();
    let owner = env.db.read(|r| ops::claim::owner(r, T0.parse().unwrap(), ClaimKind::Work, &w)).unwrap().unwrap();
    assert_eq!(owner.claim.session_id, "s1");

    let url = "https://github.com/acme/acme-landing/pull/77";
    env.as_(&session("s1"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, url, ClaimHow::Auto, None));
    let mut pr = merged_pr(&w, env.now());
    pr.url = url.into();
    pr.state = PrState::Open;
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));

    let theirs = env
        .try_as(&session("s2"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(url), GateFor::Merge))
        .unwrap();
    assert!(!theirs.ok);
    assert_eq!(theirs.claimed_by.unwrap().claim.session_id, "s1");
    let mine = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(url), GateFor::Merge))
        .unwrap();
    assert!(mine.claimed_by.is_none(), "its own session's claim never stops it");
    let owner_says = env
        .try_as(&human(), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(url), GateFor::Merge))
        .unwrap();
    assert!(owner_says.claimed_by.is_none(), "the owner's own merge isn't blocked by a claim");

    env.as_(&human(), |tx, ctx| ops::grant::give(tx, ctx, None));
    let granted = env
        .try_as(&session("s2"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(url), GateFor::Merge))
        .unwrap();
    assert!(granted.claimed_by.is_some(), "full access doesn't lift the cross-session merge guard");
    let grab = env.try_as(&session("s2"), Source::Cli, |tx, ctx| {
        ops::claim::claim(tx, ctx, ClaimKind::Pr, url, ClaimHow::Explicit, None)
    });
    assert_eq!(grab.unwrap_err().code, ErrorCode::Refused);
    let free = env.try_as(&session("s2"), Source::Cli, |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Pr, url));
    assert_eq!(free.unwrap_err().code, ErrorCode::Refused, "nor lets an agent release another session's claim");
    let auto = env.as_(&session("s2"), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, url, ClaimHow::Auto, None));
    assert!(auto.is_none(), "an automatic claim never takes a live session's");

    env.as_(&human(), |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Pr, url));
    env.as_(&human(), |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Branch, "item-1-alerts"));
    let after = env
        .try_as(&session("s2"), Source::Cli, |tx, ctx| ops::gate::check(&*tx, ctx, None, Some(url), GateFor::Merge))
        .unwrap();
    assert!(after.claimed_by.is_none(), "released by the owner");

    env.as_(&session("s1"), |tx, ctx| ops::session::end(tx, ctx, "s1", "exit", None));
    let gone = env.db.read(|r| ops::claim::owner(r, T0.parse().unwrap(), ClaimKind::Work, &w)).unwrap();
    assert!(gone.is_none(), "an ended session holds nothing");
}

#[test]
fn home_puts_lost_runs_first_groups_sessions_and_says_why_work_waits() {
    let mut env = Env::new("lineage-home");
    env.start_session("s1");
    env.as_(&session("s1"), |tx, ctx| ops::claim::name_session(tx, ctx, None, "loom builder"));
    let a = env.work("Expiry alerts");
    let b = env.work("Digest");
    let c = env.work("Blocked one");
    env.as_(&human(), |tx, ctx| ops::work::block(tx, ctx, &c, "waits on the owner's copy"));
    let builder = env.subagent("s1", "agent-1", &a);
    env.as_(&session("s1"), |tx, ctx| ops::run::error(tx, ctx, &builder.id, "usage_limit", "limit reached", None));
    env.as_(&human(), |tx, _| {
        tx.insert_usage(&UsageSample {
            ts: T0.parse().unwrap(),
            window: "five_hour".into(),
            pct: 100.0,
            resets_at: Some("2026-11-03T15:00:00Z".parse().unwrap()),
            account: String::new(),
        })
    });

    let h = env.as_(&human(), |tx, ctx| ops::home::home(&*tx, ctx));
    let lane = &h.live.sessions[0];
    assert_eq!(lane.session.name.as_deref(), Some("loom builder"));
    assert!(lane.runs.iter().any(|r| r.run.id == builder.id));
    let stalled = h.live.attention.iter().find(|r| r.run.id == builder.id).unwrap();
    let stop = stalled.stop.as_ref().unwrap();
    assert_eq!(stop.why, "usage_limit");
    assert_eq!(stop.resets_at.map(|t| t.to_string()).as_deref(), Some("2026-11-03T15:00:00.000Z"));
    assert_eq!(stalled.resume_command.as_deref(), Some(format!("loom run resume {}", builder.id).as_str()));
    assert_eq!(h.live.teammates.len(), 3);

    let row = |id: &str| h.up_next.items.iter().find(|i| i.work_id == id).cloned();
    assert_eq!(row(&b).unwrap().status, "ready");
    let blocked = row(&c).unwrap();
    assert_eq!((blocked.status.as_str(), blocked.why.as_str()), ("blocked", "waits on the owner's copy"));
    assert!(row(&a).is_none(), "a busy item isn't up next");
}

#[test]
fn a_pr_synced_before_its_item_existed_is_linked_once_the_item_does() {
    let mut env = Env::new("lineage-relink");
    let at = env.now();
    let pr = Pr { work_id: None, ..merged_pr("ITEM-1", at) };
    env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
    let empty: node::Response = serde_json::from_str(r#"{"data": {"open": {"nodes": []}}}"#).unwrap();
    let sync_empty = |env: &mut Env| {
        env.advance(1);
        let at = env.now();
        env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &empty, &Default::default(), at, None))
    };
    assert_eq!(sync_empty(&mut env).events, 0, "nothing to link to yet");

    let w = env.work("Alerts");
    assert_eq!(w, "ITEM-1");
    assert_eq!(env.state(&w).state, WorkState::Todo);
    let report = sync_empty(&mut env);
    assert_eq!(report.events, 2, "opened and merged, as a first sight emits them");
    let linked = env.db.read(|r| r.pr(&pr.url)).unwrap().unwrap();
    assert_eq!(linked.work_id.as_deref(), Some("ITEM-1"));
    assert_eq!(linked.synced_at, pr.synced_at, "linking is not a fetch");
    assert_eq!(env.state(&w).state, WorkState::InReview);
    assert_eq!(sync_empty(&mut env).events, 0);
}

/// A check suite of a workflow run, as the lineage call answers it.
fn suite(id: u32, workflow: &str, ran_on: &str, conclusion: &str) -> serde_json::Value {
    serde_json::json!({
        "id": format!("CS_{id}"), "status": "COMPLETED", "conclusion": conclusion,
        "createdAt": "2026-11-03T10:05:00Z", "updatedAt": "2026-11-03T10:20:00Z", "branch": {"name": ran_on},
        "workflowRun": {"url": format!("https://github.com/acme/acme-app/actions/runs/{id}"),
                        "event": "push", "workflow": {"name": workflow}}
    })
}

/// A lineage answer with `commits` (index into the plan's commits, suites) and `history` for branch ask 0.
fn answer(commits: &[(usize, &str, Vec<serde_json::Value>)], history: &[(&str, Vec<serde_json::Value>)]) -> String {
    let mut data = serde_json::Map::new();
    for (i, sha, suites) in commits {
        data.insert(
            format!("c{i}"),
            serde_json::json!({"nameWithOwner": "acme/acme-app",
                               "object": {"oid": sha, "checkSuites": {"nodes": suites}}}),
        );
    }
    let nodes: Vec<_> =
        history.iter().map(|(sha, s)| serde_json::json!({"oid": sha, "checkSuites": {"nodes": s}})).collect();
    data.insert("h0".into(), serde_json::json!({"ref": {"target": {"history": {"nodes": nodes}}}}));
    serde_json::json!({ "data": data }).to_string()
}

fn sync_answer(env: &mut Env, p: &pipeline::Plan, resp: &str) -> pipeline::SyncAll {
    let resp: lineage::Response = serde_json::from_str(resp).unwrap();
    let contained = pipeline::contained(p, &resp, env.now());
    let f = pipeline::Fetched {
        renames: Default::default(),
        at: env.now(),
        prs: Err("not asked in this test".into()),
        lineage: Some(Ok(resp)),
        tags: vec![],
        threads: vec![],
        contained,
        releases: vec![],
        required: vec![],
    };
    let p = p.clone();
    env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &p, f)).unwrap()
}

#[test]
fn a_qa_deploy_on_a_later_branch_commit_credits_the_merges_it_contains_released_or_not() {
    let mut env = Env::new("lineage-branch-history");
    env.start_session("s1");
    let root = env.dir.join("clones");
    env.cfg.gh.clones = Some(root.to_string_lossy().into_owned());
    let [(earlier, a), (head, x), (side, n)] = three_merges(&mut env, &root);
    let later = commit(&root.join("acme-app"), "a push that is no PR's merge");
    env.as_(&human(), |tx, _| {
        let mut work = tx.work(&earlier)?.unwrap();
        work.released_in = Some("REL-1".into());
        tx.update_work(&work)
    });

    let p = plan(&mut env);
    let app = "acme/acme-app".to_string();
    for sha in [&a, &x, &n] {
        assert!(p.lineage.commits.contains(&(app.clone(), sha.clone())), "every undeployed merge is read again");
    }
    let undeployed: Vec<&str> = p.undeployed[0].merges.iter().map(|m| m.sha.as_str()).collect();
    assert_eq!(undeployed.len(), 3, "the released item's merge too: {undeployed:?}");
    assert_eq!(
        p.lineage.branches,
        vec![lineage::BranchAsk { repo: app.clone(), branch: "release".into(), since: env.now() }]
    );

    let failed = |id| vec![suite(id, "Build and Deploy", "release", "FAILURE")];
    let i = |sha: &str| p.lineage.commits.iter().position(|(_, s)| s == sha).unwrap();
    let resp = answer(
        &[(i(&a), &a, failed(1)), (i(&x), &x, failed(2))],
        &[
            (&later, vec![suite(3, "Build and Deploy", "release", "SUCCESS"), suite(4, "Lint", "release", "SUCCESS")]),
            (&x, failed(2)),
        ],
    );
    let all = sync_answer(&mut env, &p, &resp);
    assert_eq!(all.qa_deploys.len(), 2, "#9 and #10, which the later commit contains; not #11");
    assert!(env.db.read(|r| r.deploys(&app, &later)).unwrap().is_empty(), "branch commits aren't stored");
    let ev = env.db.read(|r| r.evidence(&earlier)).unwrap();
    let deploy = ev.iter().find(|e| e.kind == EvidenceKind::QaDeploy).unwrap();
    assert_eq!(deploy.revision.as_deref(), Some(a.as_str()));
    assert!(deploy.body_md.contains(&format!("`{}` (release)", &later[..10])), "{}", deploy.body_md);

    qa_on(&mut env, &earlier, &a).unwrap();
    qa_on(&mut env, &head, &x).unwrap();
    assert_eq!(qa_on(&mut env, &side, &n).unwrap_err().code, ErrorCode::Refused);

    let p = plan(&mut env);
    assert_eq!(p.undeployed[0].merges.len(), 1, "only #11 is still followed for a deploy");
    assert!(sync_answer(&mut env, &p, &resp).qa_deploys.is_empty(), "once per run");
}

#[test]
fn a_deploy_on_a_qa_tag_counts_and_one_on_a_prod_tag_does_not() {
    let mut env = Env::new("lineage-qa-tag");
    env.start_session("s1");
    let root = env.dir.join("clones");
    env.cfg.gh.clones = Some(root.to_string_lossy().into_owned());
    env.cfg.deploy.qa_tags.insert("app".into(), vec!["pre.v*".into()]);
    let [(earlier, a), (head, x), _] = three_merges(&mut env, &root);
    let later = commit(&root.join("acme-app"), "tagged");

    let p = plan(&mut env);
    let prod = answer(&[], &[(&later, vec![suite(5, "Build and Deploy", "rel.v0.8.34", "SUCCESS")])]);
    assert!(sync_answer(&mut env, &p, &prod).qa_deploys.is_empty(), "a prod tag doesn't deploy QA");

    let i = p.lineage.commits.iter().position(|(_, s)| *s == x).unwrap();
    let qa = answer(
        &[(i, &x, vec![suite(6, "Build and Deploy", "pre.v0.8.35", "SUCCESS")])],
        &[(&later, vec![suite(7, "Build and Deploy", "pre.v0.8.36", "SUCCESS")])],
    );
    let all = sync_answer(&mut env, &p, &qa);
    assert_eq!(all.qa_deploys.len(), 2, "#10 on its own QA tag, and #9 inside it");
    qa_on(&mut env, &earlier, &a).unwrap();
    qa_on(&mut env, &head, &x).unwrap();
}

#[test]
fn a_preprod_tag_outside_branch_history_deploys_the_merge_it_contains() {
    let mut env = Env::new("lineage-qa-tag-history");
    let root = env.dir.join("clones");
    env.cfg.deploy.qa_tags.insert("app".into(), vec!["pre.v*".into()]);
    let [(earlier, merge), ..] = three_merges(&mut env, &root);
    let later = commit(&root.join("acme-app"), "tagged outside the queried branch history");
    let p = plan(&mut env);
    let qa = tags_answer(&[("pre.v0.9.37", &later, "SUCCESS")]);
    let synced = sync_answer(&mut env, &p, &qa);
    assert!(!synced.qa_deploys.is_empty());
    qa_on(&mut env, &earlier, &merge).unwrap();
}

#[test]
fn a_merge_only_under_no_qa_paths_needs_no_qa_deploy() {
    let mut env = Env::new("lineage-no-qa");
    env.start_session("s1");
    env.cfg.deploy.no_qa.insert("app".into(), vec!["modules/landing_site/**".into(), "tests/landing_site_*".into()]);
    let pr_with = |env: &mut Env, n: i64, files: &[&str], changed: u32| {
        let w = env.work(&format!("PR {n}"));
        let mut pr = merged_pr(&w, env.now());
        pr.url = format!("https://github.com/acme/acme-app/pull/{n}");
        pr.number = n;
        pr.merge_sha = Some(format!("{n}0000000"));
        pr.detail.files = files.iter().map(|f| f.to_string()).collect();
        pr.detail.changed_files = Some(changed);
        env.as_(&human(), |tx, _| tx.upsert_pr(&pr));
        w
    };
    let front_door = ["modules/landing_site/main.tf", "tests/landing_site_unit_test.tftest.hcl"];
    let exempt = pr_with(&mut env, 186, &front_door, 2);
    let mixed = pr_with(&mut env, 187, &["modules/landing_site/main.tf", "modules/aks/main.tf"], 2);
    let cut_short = pr_with(&mut env, 188, &front_door, 150);

    qa(&mut env, &exempt).unwrap();
    for (w, n) in [(&mixed, 187), (&cut_short, 188)] {
        let refused = qa(&mut env, w).unwrap_err();
        assert!(refused.message.contains(&format!("acme-app#{n}")), "{}", refused.message);
        assert!(!refused.message.contains("#186"), "{}", refused.message);
    }
}

#[test]
fn a_quick_sync_rereads_an_undeployed_merge_whose_runs_all_finished() {
    let mut env = Env::new("lineage-reread");
    env.start_session("s1");
    let w = env.work("Expiry alerts");
    let now = env.now();
    env.as_(&human(), |tx, _| tx.upsert_pr(&merged_pr(&w, now)));
    let health = pipeline::SyncHealth { ok_at: Some(now), full_at: Some(now), ..Default::default() };
    env.as_(&human(), |tx, _| tx.set_meta(pipeline::HEALTH_KEY, &serde_json::to_string(&health).unwrap()));
    let run = Deploy {
        id: "CS_9".into(),
        repo: "acme/acme-app".into(),
        sha: SHA.into(),
        workflow: "Build and Deploy".into(),
        event: Some("push".into()),
        branch: Some("release".into()),
        status: "completed".into(),
        conclusion: Some("success".into()),
        url: None,
        created_at: None,
        updated_at: None,
        synced_at: now,
    };
    env.as_(&human(), |tx, _| tx.upsert_deploy(&run));
    let p = plan(&mut env);
    assert!(!p.full);
    assert_eq!(p.lineage.commits, vec![("acme/acme-app".to_string(), SHA.to_string())]);

    let deployed = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::QaDeploy,
        proof_n: None,
        revision: Some(SHA.into()),
        reference: Some("run 9".into()),
        body_md: "passed".into(),
        ok: true,
        flags: vec![],
    };
    env.as_(&human(), |tx, ctx| ops::evidence::add(tx, ctx, &deployed));
    assert!(plan(&mut env).lineage.commits.is_empty(), "deployed, with every run finished: nothing to re-read");
}

#[test]
fn a_red_run_on_a_merge_is_an_escaped_code_defect_until_a_rerun_of_that_commit_passes() {
    let mut env = Env::new("lineage-ci-defect");
    env.start_session("s1");
    let root = env.dir.join("clones");
    env.cfg.gh.clones = Some(root.to_string_lossy().into_owned());
    let [(_, a), _, _] = three_merges(&mut env, &root);
    let p = plan(&mut env);
    let i = p.lineage.commits.iter().position(|(_, s)| *s == a).unwrap();
    let cancelled = answer(&[(i, &a, vec![suite(20, "E2E", "release", "CANCELLED")])], &[]);
    sync_answer(&mut env, &p, &cancelled);
    let red = answer(&[(i, &a, vec![suite(21, "CI", "release", "FAILURE")])], &[]);
    sync_answer(&mut env, &p, &red);
    sync_answer(&mut env, &p, &red);
    let q = loom::store::MistakeQuery::default();
    let ms = env.db.read(|r| r.mistakes(&q)).unwrap();
    assert_eq!(ms.len(), 1, "one per red run, none for a cancelled one: {ms:?}");
    let m = &ms[0];
    assert_eq!((m.kind, m.outcome, m.provenance), (MistakeKind::CodeDefect, Outcome::Escaped, Provenance::Observed));
    assert_eq!(m.caused_by.as_deref(), Some("https://github.com/acme/acme-app/pull/9"));
    assert_eq!(m.repo.as_deref(), Some("acme-app"));

    let green = answer(&[(i, &a, vec![suite(21, "CI", "release", "SUCCESS")])], &[]);
    sync_answer(&mut env, &p, &green);
    sync_answer(&mut env, &p, &green);
    let flakes = env.db.read(|r| r.flakes()).unwrap();
    assert_eq!(flakes.len(), 1);
    assert_eq!((flakes[0].repo.as_str(), flakes[0].test.as_str()), ("acme-app", "CI"));
    assert_eq!(flakes[0].hits.len(), 1, "once per run");
    assert_eq!(flakes[0].hits[0].provenance, Provenance::Observed);
    let m = env.db.read(|r| r.mistake(&ms[0].id)).unwrap().unwrap();
    assert_eq!(m.kind, MistakeKind::FlakyTest, "the red run was the test, not the change");
}

/// A lineage answer listing tags of the plan's tag ask 0, each with one run of `workflow` on itself.
fn tags_answer(tags: &[(&str, &str, &str)]) -> String {
    let nodes: Vec<_> = tags
        .iter()
        .enumerate()
        .map(|(i, (name, sha, conclusion))| {
            serde_json::json!({"name": name, "target": {"oid": sha,
                "checkSuites": {"nodes": [suite(100 + i as u32, "Build and Deploy", name, conclusion)]}}})
        })
        .collect();
    serde_json::json!({"data": {"t0": {"refs": {"nodes": nodes}}}}).to_string()
}

/// `tags_answer` with the page info of a refs connection: `next` is the next page's cursor.
fn tags_page(tags: &[(&str, &str, &str)], next: Option<&str>) -> String {
    let mut v: serde_json::Value = serde_json::from_str(&tags_answer(tags)).unwrap();
    v["data"]["t0"]["refs"]["pageInfo"] = serde_json::json!({"hasNextPage": next.is_some(), "endCursor": next});
    v.to_string()
}

/// The fetch and apply of one sync whose lineage call answered `resp`.
fn sync_tags(env: &Env, p: &pipeline::Plan, resp: &str) -> (pipeline::Fetched, pipeline::Plan) {
    sync_pages(env, p, resp, &|q| panic!("asked for another tag page: {q}"))
}

/// `sync_tags`, where `more` answers each call for a next page of tags.
fn sync_pages(
    env: &Env,
    p: &pipeline::Plan,
    resp: &str,
    more: &dyn Fn(&str) -> Result<lineage::Response, String>,
) -> (pipeline::Fetched, pipeline::Plan) {
    let resp: lineage::Response = serde_json::from_str(resp).unwrap();
    let releases = pipeline::prod_releases(p, &resp, env.now(), more);
    let f = pipeline::Fetched {
        renames: Default::default(),
        at: env.now(),
        prs: Err("not asked in this test".into()),
        lineage: Some(Ok(resp)),
        tags: vec![],
        threads: vec![],
        contained: vec![],
        releases,
        required: vec![],
    };
    (f, p.clone())
}

fn apply(env: &mut Env, (f, p): (pipeline::Fetched, pipeline::Plan)) -> pipeline::SyncAll {
    env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &p, f)).unwrap()
}

fn record_by_hand(env: &mut Env, tag: &str, prev: &str) -> loom::gh::release::ReleaseRecorded {
    let clone = env.dir.join("clones").join("acme-app");
    let arg = loom::gh::release::parse_tag_arg(&env.cfg.gh, &format!("app={prev}..{tag}")).unwrap();
    let (prev, range) = loom::gh::release::read_range(&clone, &arg, &[]).unwrap();
    let shipped = loom::gh::release::Shipped {
        key: "app".into(),
        repo: "acme-app".into(),
        tag: tag.into(),
        prev,
        commits: range.commits,
        prs: range.prs.clone(),
        work_ids: vec![],
    };
    env.as_(&human(), |tx, ctx| loom::gh::release::record(tx, ctx, vec![shipped], &[range]))
}

/// The sync records a prod release once a new tag's deploy passed on it, with the work and PRs of its range,
/// marked as the sync's. It never flags older tags in an established family, QA tags or a failed
/// deploy; a tag recorded by hand before or after the sync sees it is recorded once.
#[test]
fn a_new_prod_tag_whose_deploy_passed_is_recorded_by_the_sync_once() {
    let mut env = Env::new("lineage-prod-tag");
    env.cfg.deploy.qa_tags.insert("app".into(), vec!["pre.v*".into()]);
    let root = env.dir.join("clones");
    let [(earlier, _), (head, _), _] = three_merges(&mut env, &root);
    let clone = root.join("acme-app");
    git(&clone, &["tag", "rel-v0.3.8", "HEAD~2"]);
    git(&clone, &["tag", "rel-v0.3.9", "HEAD~2"]);
    git(&clone, &["tag", "rel-v0.3.10", "HEAD"]);
    let next = commit(&clone, "Merge pull request #12");
    git(&clone, &["tag", "rel-v0.3.11", &next]);
    git(&clone, &["tag", "pre.v0.3.12", &next]);

    let unrecorded = plan(&mut env).lineage.tags;
    assert!(
        unrecorded.iter().any(|ask| ask.family == "rel-v") && !unrecorded.iter().any(|ask| ask.family.is_empty()),
        "no family recorded: the [coord] prod_tags globs are asked for by name, never every tag: {unrecorded:?}"
    );
    record_by_hand(&mut env, "rel-v0.3.9", "rel-v0.3.8");
    let p = plan(&mut env);
    assert!(p.lineage.tags.iter().any(|ask| ask.repo == "acme/acme-app" && ask.family == "rel-v"));

    let answer = tags_answer(&[
        ("pre.v0.3.12", &next, "SUCCESS"),
        ("rel-v0.3.11", &next, "FAILURE"),
        ("rel-v0.3.10", "c0ffee10", "SUCCESS"),
        ("rel-v0.3.8", "c0ffee08", "SUCCESS"),
    ]);
    let fetched = sync_tags(&env, &p, &answer);
    let all = apply(&mut env, fetched);
    assert_eq!(all.releases, vec!["REL-2"], "only the newer tag whose deploy passed: {:?}", all.health.warnings);
    let rel = env.db.read(|r| r.release("REL-2")).unwrap().unwrap();
    assert_eq!(rel.tags.get("app").map(String::as_str), Some("rel-v0.3.10"));
    assert_eq!(rel.work_ids, vec![earlier.clone(), head.clone()]);
    let ev = env
        .db
        .read(|r| r.events(&loom::store::EventQuery { kinds: vec!["release.recorded".into()], ..Default::default() }))
        .unwrap()
        .into_iter()
        .find(|e| e.subject.as_deref() == Some("REL-2"))
        .unwrap();
    assert_eq!((ev.source, ev.actor_id.starts_with("service:")), (Source::Sync, true), "marked as detected");
    assert_eq!(
        ev.data["prs"],
        serde_json::json!(["https://github.com/acme/acme-app/pull/10", "https://github.com/acme/acme-app/pull/9"])
    );

    let again = sync_tags(&env, &p, &answer);
    assert!(apply(&mut env, again).releases.is_empty(), "recorded once");
    let by_hand = record_by_hand(&mut env, "rel-v0.3.10", "rel-v0.3.9");
    assert!(by_hand.existing && by_hand.release.id == "REL-2", "a later `release record` joins the detected one");

    // The deploy of rel-v0.3.11 is re-run and passes; someone records it by hand before the sync applies.
    let p = plan(&mut env);
    let passed = tags_answer(&[("rel-v0.3.11", &next, "SUCCESS")]);
    let fetched = sync_tags(&env, &p, &passed);
    assert_eq!(fetched.0.releases.len(), 1);
    assert_eq!(record_by_hand(&mut env, "rel-v0.3.11", "rel-v0.3.10").release.id, "REL-3");
    assert!(apply(&mut env, fetched).releases.is_empty(), "the tag a person recorded meanwhile is not doubled");
    let ids: Vec<String> = env.db.read(|r| r.releases()).unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec!["REL-1", "REL-2", "REL-3"]);
}

/// A key with no release records its first prod tag matching `[coord] prod_tags`, with
/// the tag's whole history; an rc tag never counts, also one of the same prefix. A new family on a key that
/// has a release needs an earlier tag of its own to start from: it is never recorded with the whole history.
#[test]
fn a_first_prod_tag_matching_prod_tags_is_recorded_with_its_whole_history() {
    let mut env = Env::new("lineage-first-prod-tag");
    env.cfg.coord.prod_tags = vec!["rel-v*".into(), "edge.v*".into()];
    let root = env.dir.join("clones");
    let [(earlier, _), (head, head_sha), _] = three_merges(&mut env, &root);
    let clone = root.join("acme-app");
    git(&clone, &["tag", "rel-v1.0.0", "HEAD"]);
    // It matches rel-v*, and its version (1, of a family `rel-v1.0.0-rc`) sorts before rel-v1.0.0, so it would be
    // read first, while the key still has no release, and leave rel-v1.0.0 with no earlier tag of its family.
    git(&clone, &["tag", "rel-v1.0.0-rc1", "HEAD"]);

    let p = plan(&mut env);
    let asked: Vec<&str> = p.lineage.tags.iter().map(|ask| ask.family.as_str()).collect();
    assert_eq!(asked[..2], ["rel-v", "edge.v"], "the prod_tags globs are asked for by name");
    let answer = tags_answer(&[("rel-v1.0.0-rc1", &head_sha, "SUCCESS"), ("rel-v1.0.0", &head_sha, "SUCCESS")]);
    let fetched = sync_tags(&env, &p, &answer);
    let all = apply(&mut env, fetched);
    assert_eq!(all.releases, vec!["REL-1"], "the rc is no prod release: {:?}", all.health.warnings);
    let rel = env.db.read(|r| r.release("REL-1")).unwrap().unwrap();
    assert_eq!(rel.tags.get("app").map(String::as_str), Some("rel-v1.0.0"));
    assert_eq!(rel.work_ids, vec![earlier, head], "the first tag ships its whole history");

    let next = commit(&clone, "Merge pull request #12");
    git(&clone, &["tag", "edge.v0.1.0", &next]);
    let p = plan(&mut env);
    let edge = tags_answer(&[("edge.v0.1.0", &next, "SUCCESS")]);
    let fetched = sync_tags(&env, &p, &edge);
    let all = apply(&mut env, fetched);
    assert!(all.releases.is_empty(), "a new family of a released key has no range to read");
    let warned = all.health.warnings.iter().any(|w| w.contains("app=edge.v0.1.0") && w.contains("no earlier tag"));
    assert!(warned, "{:?}", all.health.warnings);
}

/// Newer tags sharing the `rel-v` prefix that are no prod release (rcs here)
/// fill the first page of the ask; the sync reads the next page after its cursor and records the prod tag behind
/// them.
#[test]
fn a_prod_tag_behind_a_page_of_rejected_tags_is_recorded() {
    let mut env = Env::new("lineage-prod-tag-pages");
    env.cfg.coord.prod_tags = vec!["rel-v*".into()];
    let root = env.dir.join("clones");
    let [(earlier, _), (head, head_sha), _] = three_merges(&mut env, &root);
    let clone = root.join("acme-app");
    git(&clone, &["tag", "rel-v1.0.0", "HEAD"]);

    let p = plan(&mut env);
    assert_eq!(p.lineage.tags[0].family, "rel-v");
    let rcs: Vec<String> = (1..=5).rev().map(|n| format!("rel-v1.1.0-rc{n}")).collect();
    let first: Vec<(&str, &str, &str)> = rcs.iter().map(|t| (t.as_str(), head_sha.as_str(), "SUCCESS")).collect();
    let first = tags_page(&first, Some("Y3Vyc29yOnY1"));
    let second = tags_page(&[("rel-v1.0.0", &head_sha, "SUCCESS")], None);
    let asked = std::cell::RefCell::new(Vec::new());
    let more = |q: &str| {
        asked.borrow_mut().push(q.to_string());
        Ok(serde_json::from_str::<lineage::Response>(&second).unwrap())
    };
    let fetched = sync_pages(&env, &p, &first, &more);
    let asked = asked.into_inner();
    assert_eq!(asked.len(), 1, "one more page, then it has no next: {asked:?}");
    assert!(asked[0].contains("query: \"rel-v\", after: \"Y3Vyc29yOnY1\", first: 5"), "{}", asked[0]);
    let all = apply(&mut env, fetched);
    assert_eq!(all.releases, vec!["REL-1"], "{:?}", all.health.warnings);
    let rel = env.db.read(|r| r.release("REL-1")).unwrap().unwrap();
    assert_eq!(rel.tags.get("app").map(String::as_str), Some("rel-v1.0.0"));
    assert_eq!(rel.work_ids, vec![earlier, head]);
}

/// A page past the first that cannot be read leaves the key unrecorded this sync, with
/// a warning: the tags already read would start at the clone's rel-v1.0.0 and hide that first prod tag for good. A
/// sync whose pages run out before a recorded tag says so.
#[test]
fn a_failed_tag_page_records_nothing_for_its_key_and_running_out_of_pages_warns() {
    let mut env = Env::new("lineage-prod-tag-page-failed");
    env.cfg.coord.prod_tags = vec!["rel-v*".into()];
    let root = env.dir.join("clones");
    let [(_, earlier_sha), (_, head_sha), _] = three_merges(&mut env, &root);
    let clone = root.join("acme-app");
    git(&clone, &["tag", "rel-v1.0.0", &earlier_sha]);
    git(&clone, &["tag", "rel-v1.0.1", "HEAD"]);

    let p = plan(&mut env);
    let mut first: Vec<(String, &str, &str)> =
        (1..=4).rev().map(|n| (format!("rel-v1.1.0-rc{n}"), head_sha.as_str(), "SUCCESS")).collect();
    first.push(("rel-v1.0.1".into(), head_sha.as_str(), "SUCCESS"));
    let first: Vec<(&str, &str, &str)> = first.iter().map(|(t, s, c)| (t.as_str(), *s, *c)).collect();
    let first = tags_page(&first, Some("Y3Vyc29yOnY1"));
    let fetched = sync_pages(&env, &p, &first, &|_| Err("gh api graphql failed: HTTP 502".into()));
    let all = apply(&mut env, fetched);
    assert!(all.releases.is_empty(), "rel-v1.0.1 is not recorded from rel-v1.0.0: {:?}", all.health.warnings);
    let warned = all.health.warnings.iter().any(|w| w.contains("rel-v* past its first page") && w.contains("HTTP 502"));
    assert!(warned, "{:?}", all.health.warnings);

    let rcs: Vec<String> = (1..=5).map(|n| format!("rel-v2.0.0-rc{n}")).collect();
    let page: Vec<(&str, &str, &str)> = rcs.iter().map(|t| (t.as_str(), head_sha.as_str(), "SUCCESS")).collect();
    let page = tags_page(&page, Some("Y3Vyc29yOnY2"));
    let calls = std::cell::Cell::new(0);
    let more = |_: &str| {
        calls.set(calls.get() + 1);
        Ok(serde_json::from_str::<lineage::Response>(&page).unwrap())
    };
    let fetched = sync_pages(&env, &p, &page, &more);
    assert_eq!(calls.get(), pipeline::MORE_TAG_PAGES);
    let warned = fetched.0.releases.iter().any(|(t, r)| t.contains("rel-v*") && r.as_ref().is_err_and(|e| e.contains("without reaching")));
    assert!(warned, "{:?}", fetched.0.releases);
}

/// The sync read a fresh key's first tag with its whole history; a release recorded for
/// the key by hand before the sync applies makes that range stale: it is not recorded, and the sync says why.
#[test]
fn a_release_recorded_meanwhile_stops_a_whole_history_range() {
    let mut env = Env::new("lineage-first-prod-tag-stale");
    env.cfg.coord.prod_tags = vec!["rel-v*".into()];
    let root = env.dir.join("clones");
    let [_, (_, head_sha), _] = three_merges(&mut env, &root);
    let clone = root.join("acme-app");
    git(&clone, &["tag", "rel-v1.0.0", "HEAD"]);
    git(&clone, &["tag", "edge.v0.1.0", "HEAD~2"]);
    git(&clone, &["tag", "edge.v0.2.0", "HEAD~1"]);

    let p = plan(&mut env);
    let fetched = sync_tags(&env, &p, &tags_answer(&[("rel-v1.0.0", &head_sha, "SUCCESS")]));
    assert!(
        matches!(&fetched.0.releases[..], [(_, Ok(d))] if d.shipped.prev.is_empty()),
        "read as the key's first release: {:?}",
        fetched.0.releases
    );
    assert_eq!(record_by_hand(&mut env, "edge.v0.2.0", "edge.v0.1.0").release.id, "REL-1");
    let all = apply(&mut env, fetched);
    assert!(all.releases.is_empty(), "the stale whole-history range is not recorded");
    let warned = all.health.warnings.iter().any(|w| w.contains("app=rel-v1.0.0") && w.contains("REL-1 was recorded for app"));
    assert!(warned, "{:?}", all.health.warnings);
    let ids: Vec<String> = env.db.read(|r| r.releases()).unwrap().into_iter().map(|r| r.id).collect();
    assert_eq!(ids, vec!["REL-1"]);
}

/// A reviewed head carries over each later head that only merges the base in, also when the same process
/// (a long-lived `loom serve`) already read the PR once: each new head is read from GitHub, so evidence is not re-asked.
#[test]
fn each_base_only_merge_head_carries_the_review_in_one_process() {
    let mut env = Env::new("lineage-carry-heads");
    let root = env.dir.join("clones");
    let origin = env.dir.join("origin.git");
    let work = env.dir.join("work");
    std::fs::create_dir_all(&root).unwrap();
    git(&env.dir, &["init", "-q", "--bare", "-b", "release", origin.to_str().unwrap()]);
    git(&env.dir, &["clone", "-q", origin.to_str().unwrap(), work.to_str().unwrap()]);
    for d in [&work] {
        git(d, &["config", "user.email", "t@example.com"]);
        git(d, &["config", "user.name", "t"]);
    }
    git(&work, &["checkout", "-q", "-b", "release"]);
    std::fs::write(work.join("a.txt"), "base\n").unwrap();
    git(&work, &["add", "."]);
    commit(&work, "base");
    git(&work, &["push", "-q", "origin", "release"]);
    git(&work, &["checkout", "-q", "-b", "item-1-x"]);
    std::fs::write(work.join("b.txt"), "change\n").unwrap();
    git(&work, &["add", "."]);
    let reviewed = commit(&work, "the change");
    git(&work, &["push", "-q", "origin", "HEAD:refs/pull/9/head"]);
    let clone = root.join("acme-app");
    git(&env.dir, &["clone", "-q", origin.to_str().unwrap(), clone.to_str().unwrap()]);

    let mut cfg = env.cfg.clone();
    cfg.gh.git_remote = Some(origin.to_string_lossy().into_owned());
    // The base tip is GitHub's, as a sync reads it.
    let now = env.now();
    let pr = |head: &str, base: &str| {
        let mut pr = Pr {
            state: PrState::Open,
            merge_sha: None,
            merged_at: None,
            head_sha: Some(head.into()),
            base: Some("release".into()),
            ..merged_pr("ITEM-1", now)
        };
        pr.detail.base_sha = Some(base.into());
        pr
    };
    let base = git(&work, &["rev-parse", "release"]);
    let mut carries = |head: &str, base: &str| {
        let pr = pr(head, base);
        env.db.read(|r| Ok(loom::gh::heads::PrCommits::of(r, &cfg, &pr).is_some_and(|c| c.carries(&reviewed)))).unwrap()
    };
    assert!(carries(&reviewed, &base));
    // Twice more the base moves and the PR merges it in ("update branch"): each new head is fetched and carries.
    for n in 0..2 {
        git(&work, &["checkout", "-q", "release"]);
        std::fs::write(work.join(format!("base{n}.txt")), "more\n").unwrap();
        git(&work, &["add", "."]);
        commit(&work, "base moves");
        git(&work, &["push", "-q", "origin", "release"]);
        let base = git(&work, &["rev-parse", "release"]);
        git(&work, &["checkout", "-q", "item-1-x"]);
        git(&work, &["merge", "-q", "--no-edit", "release"]);
        let head = git(&work, &["rev-parse", "HEAD"]);
        git(&work, &["push", "-q", "-f", "origin", "HEAD:refs/pull/9/head"]);
        assert!(carries(&head, &base), "merge head {n} carries the review on {reviewed}");
    }
}

/// The closed-PR search starts from the last search, so a single PR read since never moves it past a close.
#[test]
fn a_single_pr_read_never_moves_the_closed_pr_search_past_a_close() {
    let mut env = Env::new("lineage-done-window");
    let p = plan(&mut env);
    let f = read_in_full(fetched(&env, Ok(REPOS)));
    env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &p, f)).unwrap();
    let searched = env.now();
    env.advance(30);
    let read = Pr { state: PrState::Open, work_id: None, synced_at: env.now(), ..merged_pr("", env.now()) };
    env.as_(&human(), |tx, _| tx.upsert_pr(&read));
    env.advance(1);
    assert_eq!(done_since(&mut env), searched.minus(pipeline::OVERLAP));
}

/// The next search starts from when the last one was asked, not from when its answer was written down.
#[test]
fn the_closed_pr_search_starts_from_when_the_last_search_was_asked() {
    let mut env = Env::new("lineage-asked-at");
    let mut p = plan(&mut env);
    p.lineage.commits = vec![("acme/acme-app".into(), SHA.into())];
    let f = read_in_full(fetched(&env, Ok(REPOS)));
    let asked = env.now();
    env.advance(20);
    env.try_as(&human(), Source::Sync, |tx, ctx| pipeline::apply(tx, ctx, &p, f)).unwrap();
    assert_eq!(done_since(&mut env), asked.minus(pipeline::OVERLAP));
}

/// `f` with acme/acme-app's PRs read in full, as a repo's own list read marks it.
fn read_in_full(mut f: pipeline::Fetched) -> pipeline::Fetched {
    if let Ok(got) = f.prs.as_mut() {
        got.repos.insert("acme/acme-app".into(), Default::default());
    }
    f
}

/// Where the next sync's closed-PR list for acme/acme-app starts.
fn done_since(env: &mut Env) -> Ts {
    let p = plan(env);
    p.prs.repos.iter().find(|r| r.repo == "acme/acme-app").map(|r| r.done_since).unwrap()
}
