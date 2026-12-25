//! Merging without asking: a PR is ready when its checks pass on its head, nobody approves it, and who presses
//! merge is the owner's setting per repo or one PR he hands over in his own words.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::input::{DecisionAsk, EvidenceAdd, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops;
use loom::domain::ops::merge::{GATES_GONE, LOOK, Pin, READY};
use loom::domain::ops::proven::Confirmation;
use loom::domain::ops::settings::Edit;
use loom::error::ErrorCode;
use loom::gh::node::Response;
use loom::store::{DecisionQuery, EventQuery, Store, Tx};
use serde_json::json;

const PR: &str = "https://github.com/acme/acme-app/pull/560";
const OTHER: &str = "https://github.com/acme/acme-app/pull/561";
const THIRD: &str = "https://github.com/acme/acme-app/pull/562";
const HEAD: &str = "1234567abcd";
/// The tree of `HEAD`.
const TREE: &str = "7ree0000aaaa";
/// GitHub's note on a job it refused to start.
const BILLING: &str = "The job was not started because recent account payments have failed or your spending limit \
                       needs to be increased. Please check the 'Billing & plans' section in your settings";
/// The tip of `main` every sync reads.
const BASE_OID: &str = "ba5e0000";
/// GitHub's ids for the repos the tests' PRs live in.
const APP_ID: i64 = 101;
const DOMAINS_ID: i64 = 102;

/// A PR row as loom stores one, for `url` in `repo`, with GitHub's `repo_id` for it.
fn pr_row(url: &str, repo: &str, repo_id: i64) -> Pr {
    let mut p: Pr = serde_json::from_value(json!({
        "url": url, "repo": repo, "number": 1, "author_id": null, "branch": null, "base": null, "work_id": null,
        "title": null, "state": "closed", "review": "none", "awaiting": "none", "review_rounds": 0, "ci": "success",
        "checks": [], "head_sha": null, "merge_sha": null, "opened_at": null, "merged_at": null,
        "synced_at": "2026-11-03T10:00:00.000Z", "detail": {}
    }))
    .unwrap();
    p.detail.repo_id = Some(repo_id);
    p
}

/// loom has synced a PR of each test repo, so it knows GitHub's ids for them.
fn seen_repos(env: &mut Env) {
    env.as_(&human(), |tx, _| {
        tx.upsert_pr(&pr_row("https://github.com/acme/acme-app/pull/1", "acme/acme-app", APP_ID))?;
        tx.upsert_pr(&pr_row("https://github.com/acme/acme-domains/pull/1", "acme/acme-domains", DOMAINS_ID))
    });
}

/// What one sync reads about a PR: open, by the owner, on a branch naming `work`, into `main`.
#[derive(Clone, Copy)]
struct Pull<'a> {
    url: &'a str,
    head: &'a str,
    /// The head's checks; empty: none ran.
    rollup: &'a str,
    files: &'a [&'a str],
    /// Of `files`, those GitHub lists as COPIED.
    copied: &'a [&'a str],
    /// Of `files`, those GitHub lists as RENAMED, each with the old path its REST list gives.
    renamed: &'a [(&'a str, &'a str)],
    /// Checks that failed on the head, by name, each with its own link (`check_link`).
    failed: &'a [&'a str],
    /// Checks still running on the head, by name, each with its own link.
    running: &'a [&'a str],
    /// Workflow jobs GitHub refused to start on the head, in its own words (`BILLING`), by name.
    refused: &'a [&'a str],
    /// Workflow jobs that failed with no step run but no word from GitHub why, by name.
    stepless: &'a [&'a str],
    /// Workflow jobs GitHub cancelled, by name.
    cancelled: &'a [&'a str],
    /// The head commit's tree.
    tree: &'a str,
    /// GitHub's node id for the PR; empty: `PR_<number>`.
    pr_id: &'a str,
    opened_at: &'a str,
    state: &'a str,
    author: &'a str,
    /// `main` requires branches to be up to date (None: GitHub didn't say).
    strict: Option<bool>,
    /// When the PR was last reopened or marked ready; empty: never.
    restarted: &'a str,
    /// The base branch's tip as GitHub shows it.
    base: &'a str,
}

impl Pull<'static> {
    const DEFAULT: Pull<'static> = Pull {
        url: PR,
        head: HEAD,
        rollup: "SUCCESS",
        files: &["src/lib/payments/invoice.ts"],
        copied: &[],
        renamed: &[],
        failed: &[],
        running: &[],
        refused: &[],
        stepless: &[],
        cancelled: &[],
        tree: TREE,
        pr_id: "",
        opened_at: "2026-11-03T09:00:00Z",
        state: "OPEN",
        author: "owner-login",
        strict: None,
        restarted: "",
        base: BASE_OID,
    };
}

impl Default for Pull<'_> {
    fn default() -> Self {
        Pull::DEFAULT
    }
}

fn sync(env: &mut Env, work: &str, p: Pull) -> loom::gh::SyncReport {
    env.advance(1);
    let at = env.now().to_string();
    let number: u32 = p.url.rsplit('/').next().unwrap().parse().unwrap();
    let merged = p.state == "MERGED";
    let rollup = match p.rollup {
        "" => json!(null),
        state => {
            let job = |name: &str, status: &str, conclusion: Option<&str>, steps: u32, link: String, note: &str| {
                json!({"name": name, "status": status, "conclusion": conclusion, "detailsUrl": link,
                    "steps": {"totalCount": steps}, "annotations": {"nodes": [{"message": note}]},
                    "checkSuite": {"app": {"slug": "github-actions"}}})
            };
            let ran = |kind: &'static str, status: &'static str, conclusion, steps, note: &'static str| {
                move |(i, n): (usize, &&str)| job(n, status, conclusion, steps, check_link(kind, i), note)
            };
            let failed = p.failed.iter().enumerate().map(ran("run", "COMPLETED", Some("FAILURE"), 4, "exit code 1"));
            let running = p.running.iter().enumerate().map(ran("live", "IN_PROGRESS", None, 1, ""));
            let refused = p.refused.iter().enumerate().map(ran("job", "COMPLETED", Some("FAILURE"), 0, BILLING));
            let stepless = p.stepless.iter().enumerate().map(ran("none", "COMPLETED", Some("FAILURE"), 0, ""));
            let cancelled = p.cancelled.iter().enumerate().map(ran("stop", "COMPLETED", Some("CANCELLED"), 1, ""));
            // A green head shows a check of its own, as GitHub's rollup always does.
            let passed =
                (state == "SUCCESS").then(|| job("build", "COMPLETED", Some("SUCCESS"), 4, check_link("ok", 0), ""));
            let checks = failed.chain(running).chain(refused).chain(stepless).chain(cancelled);
            let nodes: Vec<_> = passed.into_iter().chain(checks).collect();
            json!({"state": state, "contexts": {"nodes": nodes, "pageInfo": {"hasNextPage": false}}})
        }
    };
    let files: Vec<_> = p
        .files
        .iter()
        .map(|f| {
            let change = match (p.copied.contains(f), p.renamed.iter().any(|(new, _)| new == f)) {
                (true, _) => "COPIED",
                (_, true) => "RENAMED",
                _ => "MODIFIED",
            };
            json!({"path": f, "changeType": change})
        })
        .collect();
    let pr_id = if p.pr_id.is_empty() { format!("PR_{number}") } else { p.pr_id.to_string() };
    let node = json!({
        "repository": {"nameWithOwner": "acme/acme-app", "databaseId": APP_ID},
        "id": pr_id, "baseRefOid": p.base,
        "number": number, "title": "feat: invoices", "url": p.url, "state": p.state, "isDraft": false,
        "createdAt": p.opened_at, "mergedAt": if merged { json!(at) } else { json!(null) },
        "closedAt": if p.state == "OPEN" { json!(null) } else { json!(at) }, "body": "",
        "headRefName": format!("{}-invoices-{number}", work.to_lowercase()), "headRefOid": p.head, "baseRefName": "main",
        "author": {"login": p.author, "__typename": "User"},
        "mergeCommit": if merged { json!({"oid": "m3rg3d0000"}) } else { json!(null) }, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": p.head, "tree": {"oid": p.tree}, "statusCheckRollup": rollup}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": files},
        "baseRef": {"branchProtectionRule": p.strict.map(|s| json!({"requiresStrictStatusChecks": s}))},
        "restarts": {"nodes": if p.restarted.is_empty() { json!([]) } else { json!([{"createdAt": p.restarted}]) }},
        "updatedAt": at, "changedFiles": p.files.len()
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    let mut renames = loom::gh::sync::prefetch(&env.cfg.me.logins(), &resp, at);
    if !p.renamed.is_empty() {
        renames.remember(p.url, p.head, BASE_OID, p.renamed.iter().map(|(_, old)| old.to_string()).collect());
    }
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &renames, at, Some(p.url)))
}

/// The link of the `i`th failed (`run`) or running (`live`) check: each check its own run, as GitHub links them.
fn check_link(kind: &str, i: usize) -> String {
    format!("https://ci.example/{kind}/{i}")
}

fn evidence(env: &mut Env, work: &str, head: &str, flags: &[&str]) {
    let input = EvidenceAdd {
        kind: if flags.is_empty() { EvidenceKind::Review } else { EvidenceKind::Manual },
        revision: Some(head.into()),
        flags: flags.iter().map(|f| f.to_string()).collect(),
        ..review(work)
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

/// A passing review of `PR` at `HEAD` on `work`.
fn review(work: &str) -> EvidenceAdd {
    EvidenceAdd {
        work_id: work.into(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(HEAD.into()),
        reference: Some(PR.into()),
        body_md: "two reviewers, no findings".into(),
        ok: true,
        flags: Vec::new(),
    }
}

fn check_as(env: &mut Env, who: &Caller, url: &str) -> GateCheck {
    check_pinned(env, who, url, &Pin::default())
}

fn check_pinned(env: &mut Env, who: &Caller, url: &str, pin: &Pin) -> GateCheck {
    let (cfg, now, who, url) = (env.cfg.clone(), env.now(), who.clone(), url.to_string());
    env.db
        .read(|r| {
            let ctx = who.resolve(r, &cfg, now, Source::Cli)?;
            ops::gate::check_merge(r, &ctx, &url, pin)
        })
        .unwrap()
}

fn lines(env: &mut Env, what: &str, state: DecisionState) -> Vec<Decision> {
    let q = DecisionQuery { states: vec![state], ..Default::default() };
    env.db.read(|r| r.decisions(&q)).unwrap().into_iter().filter(|d| d.what.starts_with(what)).collect()
}

/// The owner gives agents `repos`, having been shown exactly what that does.
fn agents_merge(env: &mut Env, repos: &str) {
    seen_repos(env);
    let c = grant_confirmation(env, repos, no_github);
    set_grant(env, &human(), repos, &c, None, no_github).unwrap();
}

/// `who` sets who merges to `repos` with the owner's confirmation `c` (and his proof `proven` of an agent's
/// command), GitHub's ids read again after it: the synced PRs', else `ask_github`'s.
fn set_grant(
    env: &mut Env,
    who: &Caller,
    repos: &str,
    c: &Confirmation,
    proven: Option<&ops::proven::Proven>,
    ask_github: impl Fn(&str) -> loom::error::Result<i64>,
) -> loom::error::Result<ops::settings::Setting> {
    set_repo_grant(env, ops::merge::AGENT_REPOS, who, repos, c, proven, ask_github)
}

/// `who` sets the owner's repo grant `key` to `repos`, as `set_grant` does for who merges.
fn set_repo_grant(
    env: &mut Env,
    key: &str,
    who: &Caller,
    repos: &str,
    c: &Confirmation,
    proven: Option<&ops::proven::Proven>,
    ask_github: impl Fn(&str) -> loom::error::Result<i64>,
) -> loom::error::Result<ops::settings::Setting> {
    edit_repo_grant(env, key, who, Edit::To(Some(repos)), c, proven, ask_github)
}

/// `who` makes `edit` to the owner's repo grant `key` with his confirmation `c`, as `set_grant` does.
fn edit_repo_grant(
    env: &mut Env,
    key: &str,
    who: &Caller,
    edit: Edit,
    c: &Confirmation,
    proven: Option<&ops::proven::Proven>,
    ask_github: impl Fn(&str) -> loom::error::Result<i64>,
) -> loom::error::Result<ops::settings::Setting> {
    let cfg = env.cfg.clone();
    let ids_after = env.db_read(|r| ops::settings::grant_ids(r, &cfg, key, edit)).complete(ask_github)?;
    let confirmed = ops::settings::Confirmed { confirmation: c, proven, ids_after: &ids_after };
    env.try_as(who, Source::Ui, |tx, ctx| ops::settings::set_confirmed(tx, ctx, key, edit, None, &confirmed))
}

/// What the owner confirms to give agents `repos`, with `ask_github` for a repo loom synced no PR of.
fn grant_confirmation(
    env: &mut Env,
    repos: &str,
    ask_github: impl Fn(&str) -> loom::error::Result<i64>,
) -> Confirmation {
    repo_grant_confirmation(env, ops::merge::AGENT_REPOS, repos, ask_github)
}

/// What the owner confirms to set the repo grant `key` to `repos`.
fn repo_grant_confirmation(
    env: &mut Env,
    key: &str,
    repos: &str,
    ask_github: impl Fn(&str) -> loom::error::Result<i64>,
) -> Confirmation {
    edit_confirmation(env, key, Edit::To(Some(repos)), ask_github).unwrap().expect("a change")
}

/// What the owner confirms to make `edit` to the repo grant `key`; None when nothing changes.
fn edit_confirmation(
    env: &mut Env,
    key: &str,
    edit: Edit,
    ask_github: impl Fn(&str) -> loom::error::Result<i64>,
) -> loom::error::Result<Option<Confirmation>> {
    let cfg = env.cfg.clone();
    let ids = env.db_read(|r| ops::settings::grant_ids(r, &cfg, key, edit)).complete(ask_github)?;
    env.db.read(|r| ops::settings::confirmation(r, &cfg, key, edit, &ids))
}

fn no_github(full: &str) -> loom::error::Result<i64> {
    panic!("asked GitHub for the id of {full}, which loom synced")
}

/// A ready PR on `work`: synced green at `HEAD` with an independent review of that head.
fn ready_pr(env: &mut Env, work: &str) {
    sync(env, work, Pull::default());
    evidence(env, work, HEAD, &[]);
}

#[test]
fn no_merge_question_is_ever_opened() {
    let mut env = Env::new("merge-no-question");
    env.start_session("s1");
    let w = env.work_with(WorkCreate {
        title: "Invoices".into(),
        areas: vec!["ui".into()],
        risk: Some(Risk::High),
        ..Default::default()
    });
    sync(
        &mut env,
        &w,
        Pull { files: &["src/lib/payments/a.ts", "src/auth/b.ts", "db/migrations/0042_x.sql"], ..Pull::default() },
    );
    let q = DecisionQuery { gate_for: Some(GateFor::Merge), ..Default::default() };
    assert!(
        env.db.read(|r| r.decisions(&q)).unwrap().is_empty(),
        "billing, auth, schema, UI and high risk ask nothing"
    );
    let ask = DecisionAsk {
        kind: DecisionKind::Approval,
        what: "Approve the screenshots".into(),
        ask: "Merge it?".into(),
        unblocks: "the merge".into(),
        options: vec!["Approve".into(), "Hold".into()],
        gate_for: Some(GateFor::Merge),
        work_id: Some(w.clone()),
    };
    let refused = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::ask(tx, ctx, &ask)).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Refused);
    assert!(refused.message.contains(GATES_GONE), "{}", refused.message);
}

#[test]
fn ready_needs_each_check_on_the_head_and_says_what_is_missing() {
    let mut env = Env::new("merge-ready-checks");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { rollup: "PENDING", ..Pull::default() });
    let c = check_as(&mut env, &human(), PR);
    let missing = c.ready.as_ref().unwrap().missing.join("\n");
    assert!(!c.ok && missing.contains("no review recorded for 1234567"), "{missing}");
    assert!(missing.contains("checks still running on 1234567"), "{missing}");

    evidence(&mut env, &w, HEAD, &[]);
    let c = check_as(&mut env, &human(), PR);
    let missing = c.ready.unwrap().missing;
    assert_eq!(missing.len(), 1, "the review counts; CI still runs: {missing:?}");

    sync(&mut env, &w, Pull::default());
    assert!(check_as(&mut env, &human(), PR).ok, "reviewed and green on its head");

    sync(&mut env, &w, Pull { head: "89abcdef0123", ..Pull::default() });
    let c = check_as(&mut env, &human(), PR);
    assert!(!c.ok, "a new head needs its own review");
    assert!(c.ready.unwrap().missing.iter().any(|m| m.contains("head is now 89abcde")));
}

#[test]
fn a_builders_own_review_never_makes_it_ready() {
    let mut env = Env::new("merge-builder-review");
    env.start_session("s1");
    let w = env.work("Invoices");
    let run = env.builder("s1", &w).unwrap();
    sync(&mut env, &w, Pull::default());
    let input = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(HEAD.into()),
        reference: Some(PR.into()),
        body_md: "looks fine to me".into(),
        ok: true,
        flags: vec![],
    };
    let builder = Caller { run_id: Some(run.id), ..session("s1") };
    env.as_(&builder, |tx, ctx| ops::evidence::add(tx, ctx, &input));
    let c = check_as(&mut env, &human(), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("recorded by its builder")));
}

#[test]
fn owner_mode_never_merges_by_an_agent_and_shows_one_ready_line() {
    let mut env = Env::new("merge-owner-mode");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { rollup: "PENDING", ..Pull::default() });
    assert!(lines(&mut env, READY, DecisionState::Open).is_empty(), "not ready: no line");
    ready_pr(&mut env, &w);
    sync(&mut env, &w, Pull::default());

    let open = lines(&mut env, READY, DecisionState::Open);
    assert_eq!(open.len(), 1, "one line, however many syncs");
    let line = &open[0];
    assert_eq!(
        (line.kind, line.gate_for, line.options.len()),
        (DecisionKind::Command, None, 0),
        "a task, not an approval"
    );
    assert!(line.what.starts_with("Ready to merge: app#560"), "{}", line.what);
    assert!(line.ask.contains("`loom pr merge app#560`") && line.ask.contains(PR), "{}", line.ask);

    let agent = check_as(&mut env, &session("s1"), PR);
    assert!(
        !agent.ok && agent.refused.as_deref().is_some_and(|r| r.contains("the owner merges acme/acme-app#560")),
        "{agent:?}"
    );
    assert!(check_as(&mut env, &human(), PR).ok, "the owner's own merge goes");

    sync(&mut env, &w, Pull { state: "MERGED", ..Pull::default() });
    assert!(lines(&mut env, READY, DecisionState::Open).is_empty(), "it goes away when the PR merges");
    assert_eq!(env.db_decision(&line.id).state, DecisionState::Done);
}

#[test]
fn a_ready_line_goes_when_the_pr_stops_being_ready_or_closes() {
    let mut env = Env::new("merge-line-truth");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let line = lines(&mut env, READY, DecisionState::Open).remove(0);
    sync(&mut env, &w, Pull { rollup: "FAILURE", ..Pull::default() });
    assert_eq!(env.db_decision(&line.id).state, DecisionState::Dropped, "a red head is not ready");
    sync(&mut env, &w, Pull::default());
    let again = lines(&mut env, READY, DecisionState::Open).remove(0);
    sync(&mut env, &w, Pull { state: "CLOSED", ..Pull::default() });
    assert_eq!(env.db_decision(&again.id).state, DecisionState::Dropped, "closed without merging");
}

#[test]
fn agent_mode_merges_and_asks_the_owner_nothing() {
    let mut env = Env::new("merge-agent-mode");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    ready_pr(&mut env, &w);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "its agent merges it");
    assert!(lines(&mut env, READY, DecisionState::Open).is_empty(), "nothing for the owner");

    agents_merge(&mut env, "domains");
    sync(&mut env, &w, Pull::default());
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "another repo given: the owner merges this one again");
    assert_eq!(lines(&mut env, READY, DecisionState::Open).len(), 1);
}

/// The owner's proof an agent's command got, for `words`.
fn confirmed(words: String) -> ops::proven::Proven {
    ops::proven::Proven::by(words, None, &|_| Ok(())).unwrap()
}

/// What the owner confirms when `who` hands over the PR at `url`.
fn handover(env: &mut Env, who: &Caller, url: &str) -> Confirmation {
    let (cfg, now, who, url) = (env.cfg.clone(), env.now(), who.clone(), url.to_string());
    env.db.read(|r| ops::merge::handover(r, &who.resolve(r, &cfg, now, Source::Cli)?, &url)).unwrap().confirmation
}

/// `who` hands the PR at `url` over with the owner's proof of exactly what `handover` shows.
fn hand_over(env: &mut Env, who: &str, url: &str) {
    let c = handover(env, &session(who), url);
    let p = confirmed(c.words.clone());
    env.as_(&session(who), |tx, ctx| ops::merge::hand_over(tx, ctx, url, "merge it", &c, Some(&p)));
}

fn handed_to(env: &mut Env, url: &str) -> Option<String> {
    env.db_read(|r| ops::merge::handed_to(r, &r.pr(url)?.unwrap()))
}

#[test]
fn a_relayed_handover_without_the_owners_confirmation_merges_nothing() {
    let mut env = Env::new("merge-handover-unconfirmed");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let words = "owner in chat 14:02: merge it";
    let c = handover(&mut env, &session("s1"), PR);
    let relayed =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::merge::hand_over(tx, ctx, PR, words, &c, None));
    let err = relayed.unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused, "relayed words alone never hand a PR over");
    assert!(err.message.contains("never relayed words"), "{}", err.message);
    let other = confirmed("Let s1 (session s1) merge acme/acme-app#561 when its checks pass".into());
    let wrong =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::merge::hand_over(tx, ctx, PR, words, &c, Some(&other)));
    assert_eq!(wrong.unwrap_err().code, ErrorCode::Refused, "a confirmation of other words counts for nothing");
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && c.refused.is_some(), "still the owner's to merge: {c:?}");
    assert_eq!(lines(&mut env, READY, DecisionState::Open).len(), 1, "his Ready line stays");
}

#[test]
fn a_confirmed_handover_merges_only_that_pr_whatever_comes_after() {
    let mut env = Env::new("merge-handover");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    sync(&mut env, &w, Pull { url: OTHER, ..Pull::default() });

    let c = handover(&mut env, &session("s1"), PR);
    assert_eq!(c.words, "Let s1 (session s1) merge acme/acme-app#560 when its checks pass", "who asks and which PR");
    let p = confirmed(c.words.clone());
    env.as_(&session("s1"), |tx, ctx| {
        ops::merge::hand_over(tx, ctx, PR, "owner in chat 14:02: merge it", &c, Some(&p))
    });
    let q = EventQuery { kinds: vec!["pr.handed_over".into()], ..Default::default() };
    let fact = env.db.read(|r| r.events(&q)).unwrap().remove(0);
    assert_eq!(fact.actor_id, "owner", "his confirmed act, not the agent's");

    assert!(check_as(&mut env, &session("s1"), PR).ok, "that PR merges by its agent");
    assert!(check_as(&mut env, &session("s1"), OTHER).refused.is_some(), "the other stays the owner's");
    assert!(lines(&mut env, READY, DecisionState::Open).iter().all(|d| !d.unblocks.ends_with(&format!("({PR})"))));

    sync(&mut env, &w, Pull { head: "89abcdef0123", ..Pull::default() });
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(c.refused.is_none() && !c.ok, "a push keeps his word; ready still has to hold on the new head");
    evidence(&mut env, &w, "89abcdef0123", &[]);
    assert!(check_as(&mut env, &session("s1"), PR).ok);
}

#[test]
fn someone_elses_pr_is_refused_in_both_modes() {
    let mut env = Env::new("merge-others-pr");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { author: "teammate-login", ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    seen_repos(&mut env);
    let none = edit_confirmation(&mut env, ops::merge::AGENT_REPOS, Edit::To(Some("")), no_github).unwrap();
    assert_eq!(none, None, "nothing to change: the owner merges every repo already");
    for mode in ["", "*"] {
        if !mode.is_empty() {
            agents_merge(&mut env, mode);
        }
        for who in [human(), session("s1")] {
            let c = check_as(&mut env, &who, PR);
            assert!(!c.ok && c.refused.as_deref().is_some_and(|r| r.contains("read-only here")), "{c:?}");
        }
    }
    let c = handover(&mut env, &session("s1"), PR);
    let p = confirmed(c.words.clone());
    let handed =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::merge::hand_over(tx, ctx, PR, "merge it", &c, Some(&p)));
    assert_eq!(handed.unwrap_err().code, ErrorCode::Refused, "his confirmation never makes another's PR his");
    assert!(lines(&mut env, READY, DecisionState::Open).is_empty());
}

#[test]
fn an_old_open_gate_is_dropped_by_loom_at_sync() {
    let mut env = Env::new("merge-old-gates");
    let w = env.work("Invoices");
    let now = env.now();
    let id = env
        .db
        .write(|tx: &mut dyn Tx| {
            let num = tx.max_decision_num()? + 1;
            let d = Decision {
                id: format!("D-{num}"),
                kind: DecisionKind::Approval,
                what: "Merge gate: app#560 changes billing paths".into(),
                ask: "Approve the billing change before merge".into(),
                unblocks: format!("{w} merge ({PR})"),
                options: vec!["Approve".into(), "Hold".into()],
                gate_for: Some(GateFor::Merge),
                work_id: Some(w.clone()),
                run_id: None,
                asked_by_session: None,
                asked_by: "service:gh".into(),
                opened_at: now,
                state: DecisionState::Open,
                answer: None,
                answered_by: None,
                answered_grant: None,
                answered_at: None,
                closed_at: None,
                stage: Some("awaiting_review".into()),
                reviewed_head: None,
                answer_from: None,
            };
            tx.insert_decision(&d, num)?;
            Ok(d.id)
        })
        .unwrap();
    sync(&mut env, &w, Pull::default());
    assert_eq!(env.db_decision(&id).state, DecisionState::Dropped);
    let q = EventQuery { decision_id: Some(id.clone()), kinds: vec!["decision.dropped".into()], ..Default::default() };
    let drop = env.db.read(|r| r.events(&q)).unwrap().remove(0);
    assert_eq!(drop.actor_id, "service:loom");
    assert_eq!(drop.data["reason"], GATES_GONE);
}

#[test]
fn customer_ui_waits_for_the_owners_look_only_when_an_agent_merges() {
    let mut env = Env::new("merge-ui-look");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    let ui = Pull { files: &["web/src/Pricing.svelte"], ..Pull::default() };
    sync(&mut env, &w, ui);
    evidence(&mut env, &w, HEAD, &[]);
    evidence(&mut env, &w, HEAD, &["ui_rubric"]);

    let line = lines(&mut env, READY, DecisionState::Open).remove(0);
    assert!(line.ask.starts_with("Look at the screenshots on"), "the owner looks when he merges: {}", line.ask);
    assert!(lines(&mut env, LOOK, DecisionState::Open).is_empty(), "one line per PR");
    assert!(check_as(&mut env, &human(), PR).ok);

    agents_merge(&mut env, "app");
    sync(&mut env, &w, Pull { files: &["web/src/Pricing.svelte"], ..Pull::default() });
    assert_eq!(env.db_decision(&line.id).state, DecisionState::Dropped);
    let look = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("UI customers see")));

    let relayed = ops::decide::How { relayed: true, context: Some("owner in chat: looks good".into()), head: None };
    let own = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::decide::answer_with(tx, ctx, &look.id, "Looks good", &relayed)
    });
    assert_eq!(own.unwrap_err().code, ErrorCode::Refused, "relayed words alone never pass the look");
    assert_eq!(env.db_decision(&look.id).state, DecisionState::Open);
    let c = look_confirmation(&mut env, &look.id);
    let p = confirmed(c.words.clone());
    env.as_(&session("s1"), |tx, ctx| ops::merge::answer_look(tx, ctx, &look.id, "Looks good", &c, &p)).unwrap();
    assert!(check_as(&mut env, &session("s1"), PR).ok, "his confirmed look passes it once, for any head");
}

/// The owner's look stops an agent's merge only once its line is open; while checks run there is nothing to wait on.
#[test]
fn the_owners_look_is_stuck_only_once_it_is_asked() {
    let mut env = Env::new("merge-look-stuck");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    agents_merge(&mut env, "app");
    let ui = &["web/src/Pricing.svelte"];
    sync(&mut env, &w, Pull { files: ui, rollup: "PENDING", running: &["build"], ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    evidence(&mut env, &w, HEAD, &["ui_rubric"]);
    let cfg = env.cfg.clone();
    let stuck = |env: &mut Env| {
        let cfg = cfg.clone();
        env.db.read(move |r| ops::merge::readiness(r, &cfg, &r.pr(PR)?.unwrap(), ops::merge::Merger::Agent, false, false)).unwrap()
    };
    assert!(lines(&mut env, LOOK, DecisionState::Open).is_empty(), "asked once the checks pass");
    let r = stuck(&mut env);
    assert!(!r.ready && r.stuck.is_empty(), "the checks are running, so waiting is the way: {r:?}");

    sync(&mut env, &w, Pull { files: ui, ..Pull::default() });
    let look = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    let r = stuck(&mut env);
    assert!(r.stuck.iter().any(|m| m.contains(&format!("his look, {}", look.id))), "{r:?}");
}

fn look_confirmation(env: &mut Env, id: &str) -> Confirmation {
    let d = env.db_decision(id);
    env.db_read(|r| ops::merge::look_confirmation(r, &d))
}

#[test]
fn the_owners_own_look_on_the_board_or_terminal_counts_without_a_proof_prompt() {
    let mut env = Env::new("merge-ui-look-owner");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    agents_merge(&mut env, "app");
    sync(&mut env, &w, Pull { files: &["web/src/Pricing.svelte"], ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    evidence(&mut env, &w, HEAD, &["ui_rubric"]);
    let look = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &look.id, "Looks good"));
    assert!(check_as(&mut env, &session("s1"), PR).ok);
}

#[test]
fn an_agent_changes_who_merges_only_with_the_owners_proof_of_those_words() {
    let mut env = Env::new("merge-setting-proof");
    env.start_session("s1");
    seen_repos(&mut env);
    let key = ops::merge::AGENT_REPOS;
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::settings::set(tx, ctx, key, Some("app"), None));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused);
    let app = grant_confirmation(&mut env, "app", no_github);
    assert_eq!(app.words, "Let agents merge ready PRs in acme/acme-app (you merge the rest)", "the exact repos");
    let other = confirmed(grant_confirmation(&mut env, "*", no_github).words);
    let set = |env: &mut Env, p: &ops::proven::Proven| set_grant(env, &session("s1"), "app", &app, Some(p), no_github);
    assert_eq!(set(&mut env, &other).unwrap_err().code, ErrorCode::Refused, "the proof was for other words");
    let s = set(&mut env, &confirmed(app.words.clone())).unwrap();
    assert_eq!((s.value.as_str(), s.set_by.as_deref()), ("acme/acme-app@101", Some("owner")), "name and GitHub id");
    let mut cfg = env.cfg.clone();
    cfg.settings.insert(key.into(), "*".into());
    let v = env.db.read(|r| ops::settings::get(r, &cfg, key)).unwrap();
    assert_eq!(v, "acme/acme-app@101", "a config file never sets it");
}

/// The owner's own channels show the exact repos too: a write that wasn't shown them changes nothing.
#[test]
fn the_owner_changes_who_merges_only_after_seeing_the_exact_repos() {
    let mut env = Env::new("merge-setting-shown");
    seen_repos(&mut env);
    let key = ops::merge::AGENT_REPOS;
    let unshown = env.try_as(&human(), Source::Ui, |tx, ctx| ops::settings::set(tx, ctx, key, Some("app"), None));
    assert_eq!(unshown.unwrap_err().code, ErrorCode::Refused, "the board must show the repos first");
    let stale = Confirmation {
        words: "Let agents merge ready PRs in app (you merge the rest)".into(),
        identity: "acme/acme-app@101".into(),
    };
    let other = set_grant(&mut env, &human(), "app", &stale, None, no_github);
    assert_eq!(
        other.unwrap_err().code,
        ErrorCode::Refused,
        "words that don't name the canonical repo count for nothing"
    );
    agents_merge(&mut env, "app");
}

/// The setting holds canonical `owner/name`s with GitHub's ids, resolved when the owner confirms: an alias repointed
/// later, another repo with the same name, or a new repo that took the name gets nothing.
#[test]
fn an_alias_changed_later_grants_nothing() {
    let mut env = Env::new("merge-setting-alias");
    agents_merge(&mut env, "app");
    let mut cfg = env.cfg.clone();
    cfg.gh.repos.insert("app".into(), "acme-domains".into());
    let pr = |repo: &str, id: i64| Pr { state: PrState::Open, ..pr_row(PR, repo, id) };
    let now = env.now();
    let mut by = |repo: &str, id: i64| env.db_read(|r| ops::merge::merger(r, &cfg, &pr(repo, id), now));
    assert_eq!(by("acme/acme-app", APP_ID), ops::merge::Merger::Agent);
    assert_eq!(by("acme/acme-domains", DOMAINS_ID), ops::merge::Merger::Owner, "the alias now names another repo");
    assert_eq!(by("other-org/acme-app", APP_ID), ops::merge::Merger::Owner, "the same name elsewhere");
    assert_eq!(by("acme/acme-app", 999), ops::merge::Merger::Owner, "another repo that took the name");
}

/// The owner is never shown words that don't say who asks: an unknown session gets no prompt at all.
#[test]
fn a_handover_names_who_asks_or_is_not_shown() {
    let mut env = Env::new("merge-handover-words");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let unknown = env.db.read(|r| {
        let ctx = session("ghost").resolve(r, &cfg, now, Source::Cli)?;
        ops::merge::handover(r, &ctx, PR)
    });
    let err = unknown.unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused);
    assert!(err.message.contains("can't tell which session would merge"), "{}", err.message);
    let missing = env.db.read(|r| {
        let ctx = session("s1").resolve(r, &cfg, now, Source::Cli)?;
        ops::merge::handover(r, &ctx, "https://github.com/acme/acme-app/pull/999")
    });
    assert!(missing.is_err(), "no PR, no words");
    let none_holds = env.db.read(|r| {
        let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
        ops::merge::handover(r, &ctx, PR)
    });
    assert!(none_holds.is_err(), "the owner's own handover binds the session holding the PR, and none does");
}

/// The verdict is for exactly the head and base the merge pins, from one read: any other is never ready.
#[test]
fn the_merge_is_judged_at_exactly_the_head_and_base_it_pins() {
    let mut env = Env::new("merge-pinned");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let pin = |head: &str, base: &str| Pin { head: Some(head.into()), base: Some(base.into()), ..Pin::default() };
    assert!(check_pinned(&mut env, &human(), PR, &pin(HEAD, "main")).ok);
    let other = check_pinned(&mut env, &human(), PR, &pin("bbbbbbb2222", "main"));
    assert!(!other.ok && other.ready.unwrap().missing.iter().any(|m| m.contains("pins bbbbbbb")), "another head");
    let base = check_pinned(&mut env, &human(), PR, &pin(HEAD, "release"));
    assert!(!base.ok && base.ready.unwrap().missing.iter().any(|m| m.contains("pins release")), "another base");
}

/// Ready needs green CI on the head: none ran is not green. Only the owner's own merge may waive it.
#[test]
fn no_ci_never_makes_a_pr_ready_for_an_agent() {
    let mut env = Env::new("merge-no-ci");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    sync(&mut env, &w, Pull { rollup: "", ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    let c = check_as(&mut env, &session("s1"), PR);
    let missing = c.ready.unwrap().missing;
    assert!(!c.ok && missing.iter().any(|m| m.contains("no checks ran on 1234567")));
    let how = "this repo runs no checks on pull requests: add one, or merge with the owner's approval";
    assert!(missing.iter().any(|m| m.contains(how)), "says how to clear it: {missing:?}");
    let waived = Pin { no_ci: true, ..Pin::default() };
    let agent = check_pinned(&mut env, &session("s1"), PR, &waived);
    assert!(!agent.ok && agent.refused.as_deref().is_some_and(|r| r.contains("never merges")), "{agent:?}");
    assert!(!check_as(&mut env, &human(), PR).ok);
    assert!(check_pinned(&mut env, &human(), PR, &waived).ok, "the owner's own --no-ci");
}

/// A review recorded by whoever committed to or pushed the PR's branch is no independent review, a top-level
/// session included; another subagent's is.
#[test]
fn a_review_by_the_session_that_pushed_the_pr_is_not_independent() {
    let mut env = Env::new("merge-pusher-review");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull::default());
    let branch = format!("{}-invoices-560", w.to_lowercase());
    let wid = w.clone();
    env.emit(&session("s1"), Source::Hook, |ctx| ctx.event("git.push").subject(branch).work(Some(&wid)));
    evidence(&mut env, &w, HEAD, &[]);
    let c = check_as(&mut env, &human(), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("recorded by its builder")), "the pusher");
    let mut start = common::start(&w);
    (start.kind, start.agent_id, start.enforce) = (RunKind::Reviewer, Some("reviewer-1".into()), false);
    let reviewer = env
        .as_(&Caller { actor_id: Some("agent:reviewer".into()), ..session("s1") }, |tx, ctx| {
            ops::run::start(tx, ctx, &start)
        })
        .unwrap();
    let input = EvidenceAdd {
        work_id: w.clone(),
        kind: EvidenceKind::Review,
        proof_n: None,
        revision: Some(HEAD.into()),
        reference: Some(PR.into()),
        body_md: "independent review".into(),
        ok: true,
        flags: vec![],
    };
    let who = Caller { run_id: Some(reviewer.id), ..session("s1") };
    env.advance(1);
    env.as_(&who, |tx, ctx| ops::evidence::add(tx, ctx, &input));
    let c = check_as(&mut env, &human(), PR);
    assert!(c.ok, "another subagent reviewed it: {:?}", c.ready.map(|r| r.missing));
}

/// A handover binds the session it named: another session can't use it.
#[test]
fn a_handover_binds_the_session_it_names() {
    let mut env = Env::new("merge-handover-bound");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    hand_over(&mut env, "s1", PR);
    let c = check_as(&mut env, &session("s2"), PR);
    assert!(!c.ok && c.refused.as_deref().is_some_and(|r| r.contains("another session (s1)")), "{c:?}");
    assert!(check_as(&mut env, &session("s1"), PR).ok);
}

/// A look counts only from the record loom made for that PR: a look-alike question or a copied answer never does.
#[test]
fn only_loom_made_looks_count_and_never_a_copy() {
    let mut env = Env::new("merge-look-record");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    agents_merge(&mut env, "app");
    let fake = DecisionAsk {
        kind: DecisionKind::Review,
        what: format!("{LOOK}app#560 (feat: invoices)"),
        ask: "Look at the screenshots".into(),
        unblocks: format!("{w} merge ({PR})"),
        options: vec!["Looks good".into(), "Not yet".into()],
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let fake = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &fake));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &fake.id, "Looks good"));
    sync(&mut env, &w, Pull { files: &["web/src/Pricing.svelte"], ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    evidence(&mut env, &w, HEAD, &["ui_rubric"]);
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "a look-alike an agent asked counts for nothing");
    let look = lines(&mut env, LOOK, DecisionState::Open).into_iter().find(|d| d.id != fake.id).unwrap();
    let copy = env.try_as(&human(), Source::Cli, |tx, ctx| {
        ops::decide::answer_from_twin(tx, ctx, &look.id, &fake.id, &Default::default())
    });
    assert_eq!(copy.unwrap_err().code, ErrorCode::Refused, "a copied answer never passes the look");
    assert!(!check_as(&mut env, &session("s1"), PR).ok);
}

/// The look follows the PR's files, not the item's area. A rename counts by its old path and its new one, a copy by its
/// new one; only a rename whose old path loom couldn't read counts as touching every path.
#[test]
fn the_look_follows_the_files_and_renames() {
    let mut env = Env::new("merge-look-files");
    env.start_session("s1");
    let w = env.work("Pricing");
    agents_merge(&mut env, "app");
    sync(&mut env, &w, Pull { files: &["src/routes/pricing/plans.svelte"], ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(c.ready.as_ref().unwrap().owner_look && !c.ok, "pricing UI on an item with no ui area");

    let copy = "https://github.com/acme/acme-app/pull/561";
    let w2 = env.work("Docs copy");
    sync(&mut env, &w2, Pull { url: copy, files: &["docs/copy.md"], copied: &["docs/copy.md"], ..Pull::default() });
    let looks = |env: &mut Env, url: &str| {
        let (cfg, now) = (env.cfg.clone(), env.now());
        env.db
            .read(|r| {
                let ctx = session("s1").resolve(r, &cfg, now, Source::Cli)?;
                ops::merge::readiness(r, ctx.cfg, &r.pr(url)?.unwrap(), ops::merge::Merger::Agent, false, false)
            })
            .unwrap()
            .owner_look
    };
    assert!(!looks(&mut env, copy), "a docs copy touches only its new path");
    let mut moved = env.db.read(|r| r.pr(copy)).unwrap().unwrap();
    moved.detail.previous_files = vec!["docs/old.md".into()];
    env.as_(&human(), |tx, _| tx.upsert_pr(&moved));
    assert!(!looks(&mut env, copy), "a docs-to-docs rename clears");
    moved.detail.previous_files = vec!["src/routes/pricing/old.svelte".into()];
    env.as_(&human(), |tx, _| tx.upsert_pr(&moved));
    assert!(looks(&mut env, copy), "a rename out of a protected path counts by its old path");
    moved.detail.previous_files.clear();
    moved.detail.renamed = true;
    env.as_(&human(), |tx, _| tx.upsert_pr(&moved));
    assert!(looks(&mut env, copy), "a rename whose old path loom couldn't read touches every path");
}

/// Old merge gates closed here are closed on the team hub too, once, and stay as they were here.
#[test]
fn old_closed_gates_are_closed_on_the_hub_once() {
    let mut env = Env::new("merge-hub-closed");
    let w = env.work("Invoices");
    let id = env.as_(&human(), |tx, ctx| {
        let num = tx.max_decision_num()? + 1;
        let d = Decision {
            id: format!("D-{num}"),
            kind: DecisionKind::Approval,
            what: "Merge gate: app#560 changes billing paths".into(),
            ask: "Approve".into(),
            unblocks: format!("{w} merge ({PR})"),
            options: vec!["Approve".into(), "Hold".into()],
            gate_for: Some(GateFor::Merge),
            work_id: Some(w.clone()),
            run_id: None,
            asked_by_session: None,
            asked_by: "service:gh".into(),
            opened_at: ctx.now,
            state: DecisionState::Answered,
            answer: Some("Approve".into()),
            answered_by: Some("agent:main".into()),
            answered_grant: None,
            answered_at: Some(ctx.now),
            closed_at: None,
            stage: None,
            reviewed_head: None,
            answer_from: None,
        };
        tx.insert_decision(&d, num)?;
        Ok(d.id)
    });
    sync(&mut env, &w, Pull::default());
    sync(&mut env, &w, Pull { head: "89abcdef0123", ..Pull::default() });
    let q = EventQuery { decision_id: Some(id.clone()), kinds: vec!["hub.gate_closed".into()], ..Default::default() };
    assert_eq!(env.db.read(|r| r.events(&q)).unwrap().len(), 1, "once");
    assert_eq!(env.db_decision(&id).state, DecisionState::Answered, "local history unchanged");
}

/// The Ready line's card warns from the PR as last synced when its base doesn't require branches to be up to date,
/// and stops once it does.
#[test]
fn the_ready_card_warns_when_the_base_can_move_under_the_merge() {
    let mut env = Env::new("merge-base-race");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let line = lines(&mut env, READY, DecisionState::Open).remove(0);
    let card = |env: &mut Env| {
        let (cfg, now, id) = (env.cfg.clone(), env.now(), line.id.clone());
        env.db.read(|r| ops::cockpit::card_for(r, &human().resolve(r, &cfg, now, Source::Cli)?, &id)).unwrap()
    };
    let warning = card(&mut env).merge.unwrap().base_warning.unwrap_or_default();
    assert!(warning.contains("main doesn't require branches to be up to date"), "{warning}");
    sync(&mut env, &w, Pull { strict: Some(true), ..Pull::default() });
    assert_eq!(lines(&mut env, READY, DecisionState::Open)[0].id, line.id, "the same line");
    assert_eq!(card(&mut env).merge.unwrap().base_warning, None, "drawn from the PR now, not the ask");
}

/// A fresh confirmation always wins: A, then B, then A again leaves A the one that merges.
#[test]
fn a_fresh_handover_always_wins() {
    let mut env = Env::new("merge-handover-again");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    for who in ["s1", "s2", "s1"] {
        hand_over(&mut env, who, PR);
    }
    assert_eq!(handed_to(&mut env, PR).as_deref(), Some("s1"));
    assert!(check_as(&mut env, &session("s1"), PR).ok);
    assert!(check_as(&mut env, &session("s2"), PR).refused.is_some());
}

/// The owner's own handover binds the session he confirmed, checked in the write: a claim that moved meanwhile
/// grants nothing.
#[test]
fn the_owners_handover_grants_only_the_session_he_confirmed() {
    let mut env = Env::new("merge-handover-owner");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let claim = |env: &mut Env, sid: &str| {
        env.as_(&session(sid), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, PR, ClaimHow::Explicit, None))
    };
    claim(&mut env, "s1");
    let seen = handover(&mut env, &human(), PR);
    assert!(seen.words.starts_with("Let s1 (session s1)"), "{}", seen.words);
    env.as_(&human(), |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Pr, PR));
    claim(&mut env, "s2");
    let moved =
        env.try_as(&human(), Source::Cli, |tx, ctx| ops::merge::hand_over(tx, ctx, PR, "merge it", &seen, None));
    assert!(moved.unwrap_err().message.contains("changed while the owner confirmed"));
    assert_eq!(handed_to(&mut env, PR), None, "nothing was granted");
}

/// An agent never merges before CI is green, `--early` or `--no-ci` alike, and is told the owner's own command; the
/// owner's own early merge goes over the checks still running or failed, and nothing asks him anything.
#[test]
fn only_the_owner_merges_before_ci_is_green() {
    let mut env = Env::new("merge-early");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    sync(&mut env, &w, Pull { rollup: "FAILURE", failed: &["lint"], running: &["build"], ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    let early = Pin { head: Some(HEAD.into()), early: true, ..Pin::default() };
    let no_ci = Pin { no_ci: true, ..Pin::default() };
    for pin in [&early, &no_ci] {
        let agent = check_pinned(&mut env, &session("s1"), PR, pin);
        let why = agent.refused.unwrap_or_default();
        assert!(why.contains("before CI is green") && why.contains("-- --owner-skip-ci"), "{why}");
    }
    assert!(!check_as(&mut env, &human(), PR).ok, "CI is not green");
    assert!(check_pinned(&mut env, &human(), PR, &early).ok, "the owner's own early merge");
    assert!(!check_pinned(&mut env, &human(), PR, &no_ci).ok, "--no-ci never covers checks that ran");
}

/// N6: only an entry that is exactly `*` means every repo; any other pattern is refused with what to write.
#[test]
fn a_grant_pattern_other_than_star_is_refused() {
    let mut env = Env::new("merge-grant-pattern");
    seen_repos(&mut env);
    let cfg = env.cfg.clone();
    let key = ops::merge::AGENT_REPOS;
    for pattern in ["acme/*", "app*", "acme/acme-ap?"] {
        let err = env.db_read(|r| Ok(ops::settings::grant_ids(r, &cfg, key, Edit::To(Some(pattern))))).unwrap_err();
        assert!(err.message.contains("write * alone for every repo"), "{pattern}: {}", err.message);
    }
}

/// An unknown setting is refused before anything else, a reset too: no panic.
#[test]
fn an_unknown_setting_is_refused_for_set_and_reset() {
    let mut env = Env::new("merge-setting-unknown");
    for value in [Some("1"), None] {
        let r = env.try_as(&human(), Source::Cli, |tx, ctx| ops::settings::set(tx, ctx, "no.such.key", value, None));
        assert_eq!(r.unwrap_err().code, ErrorCode::Usage, "{value:?}");
    }
}

/// A push recorded with no item, naming the PR's branch only among its other refs, still makes its session a builder.
#[test]
fn a_push_naming_the_branch_among_other_refs_makes_a_builder() {
    let mut env = Env::new("merge-pusher-refs");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull::default());
    let branch = format!("{}-invoices-560", w.to_lowercase());
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event("git.push").subject("release").data(json!({"refs": ["release", branch], "repo": "acme/acme-app"}))
    });
    evidence(&mut env, &w, HEAD, &[]);
    let c = check_as(&mut env, &human(), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("recorded by its builder")));
}

/// S3: the owner's grant binds the repo GitHub's id named when he confirmed: an id a sync read otherwise meanwhile
/// grants nothing, though the words stay the same.
#[test]
fn a_repo_id_that_changed_while_the_owner_confirmed_grants_nothing() {
    let mut env = Env::new("merge-setting-id-moved");
    seen_repos(&mut env);
    let c = grant_confirmation(&mut env, "app", no_github);
    assert_eq!(c.identity, format!("acme/acme-app@{APP_ID}"));
    let replaced = Pr {
        number: 2,
        synced_at: env.now(),
        ..pr_row("https://github.com/acme/acme-app/pull/2", "acme/acme-app", 999)
    };
    env.advance(1);
    env.as_(&human(), |tx, _| tx.upsert_pr(&replaced));
    let key = ops::merge::AGENT_REPOS;
    let err = set_grant(&mut env, &human(), "app", &c, None, no_github).unwrap_err();
    assert_eq!(err.code, ErrorCode::Refused, "{}", err.message);
    let cfg = env.cfg.clone();
    assert_eq!(env.db_read(|r| ops::settings::get(r, &cfg, key)), "", "nothing was granted");
}

/// S19: a repo loom synced no PR of yet gets GitHub's id from GitHub itself, before the owner confirms.
#[test]
fn a_repo_with_no_synced_pr_gets_its_id_from_github() {
    let mut env = Env::new("merge-setting-new-repo");
    let c = grant_confirmation(&mut env, "app", |full| {
        assert_eq!(full, "acme/acme-app");
        Ok(555)
    });
    assert_eq!(c.identity, "acme/acme-app@555");
    let s = set_grant(&mut env, &human(), "app", &c, None, |_| Ok(555)).unwrap();
    assert_eq!(s.value, "acme/acme-app@555");
    let moved = set_grant(&mut env, &human(), "app", &c, None, |_| Ok(556));
    assert_eq!(moved.unwrap_err().code, ErrorCode::Refused, "the write reads GitHub's id again, not the one confirmed");
    let pr = Pr { state: PrState::Open, ..pr_row(PR, "acme/acme-app", 555) };
    let (cfg, now) = (env.cfg.clone(), env.now());
    assert_eq!(env.db_read(|r| ops::merge::merger(r, &cfg, &pr, now)), ops::merge::Merger::Agent);
}

/// S4: the owner's handover binds the whole session id he confirmed, not the eight characters and the name he was
/// shown: another session that shows the same words gets nothing.
#[test]
fn a_handover_binds_the_whole_session_id_not_the_words_shown() {
    let mut env = Env::new("merge-handover-same-words");
    let (first, second) = ("019abcde-1111", "019abcde-2222");
    env.start_session(first);
    env.start_session(second);
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let claim = |env: &mut Env, sid: &str| {
        env.as_(&session(sid), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Pr, PR, ClaimHow::Explicit, None))
    };
    claim(&mut env, first);
    let seen = handover(&mut env, &human(), PR);
    env.as_(&human(), |tx, ctx| ops::claim::release(tx, ctx, ClaimKind::Pr, PR));
    claim(&mut env, second);
    assert_eq!(handover(&mut env, &human(), PR).words, seen.words, "both sessions show the same words");
    let moved =
        env.try_as(&human(), Source::Cli, |tx, ctx| ops::merge::hand_over(tx, ctx, PR, "merge it", &seen, None));
    assert_eq!(moved.unwrap_err().code, ErrorCode::Refused);
    assert_eq!(handed_to(&mut env, PR), None, "nothing was granted");
}

/// S18: a handover and a look bind the PR by GitHub's node id: another PR that takes its URL (a replacement repo
/// with the same name and number) gets neither, and loom asks the look again.
#[test]
fn a_pr_that_takes_the_url_gets_neither_the_handover_nor_the_look() {
    let mut env = Env::new("merge-pr-replaced");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    hand_over(&mut env, "s1", PR);
    assert!(check_as(&mut env, &session("s1"), PR).ok);
    sync(&mut env, &w, Pull { pr_id: "PR_replacement", ..Pull::default() });
    assert_eq!(handed_to(&mut env, PR), None);
    assert!(check_as(&mut env, &session("s1"), PR).refused.is_some(), "the owner's to merge again");

    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    agents_merge(&mut env, "app");
    let ui = |pr_id| Pull { url: OTHER, files: &["web/src/Pricing.svelte"], pr_id, ..Pull::default() };
    sync(&mut env, &w, ui("PR_first"));
    for flags in [vec![], vec!["ui_rubric".to_string()]] {
        let kind = if flags.is_empty() { EvidenceKind::Review } else { EvidenceKind::Manual };
        let input = EvidenceAdd { reference: Some(OTHER.into()), kind, flags, ..review(&w) };
        env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
    }
    let look = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &look.id, "Looks good"));
    assert!(check_as(&mut env, &session("s1"), OTHER).ok);
    sync(&mut env, &w, ui("PR_second"));
    let c = check_as(&mut env, &session("s1"), OTHER);
    assert!(
        !c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("UI customers see")),
        "his look was for the first"
    );
    let again = lines(&mut env, LOOK, DecisionState::Open);
    assert!(again.len() == 1 && again[0].id != look.id, "a new look for the PR there now");
}

/// S8: whoever pushed the PR's branch is its builder however long before the PR opened.
#[test]
fn a_push_long_before_the_pr_opened_still_makes_a_builder() {
    let mut env = Env::new("merge-pusher-old");
    env.start_session("s1");
    let w = env.work("Invoices");
    let branch = format!("{}-invoices-560", w.to_lowercase());
    env.emit(&session("s1"), Source::Hook, |ctx| {
        ctx.event("git.push").subject(branch).data(json!({"repo": "acme/acme-app"}))
    });
    sync(&mut env, &w, Pull { opened_at: "2027-03-01T09:00:00Z", ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    let c = check_as(&mut env, &human(), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("recorded by its builder")));
}

/// A ready UI PR its agent merges, synced at `head` with a review and the UI rubric there.
fn ui_pr_at(env: &mut Env, work: &str, head: &str) {
    sync(env, work, Pull { head, files: &["web/src/Pricing.svelte"], ..Pull::default() });
    evidence(env, work, head, &[]);
    evidence(env, work, head, &["ui_rubric"]);
}

/// F2: a look without the owner's yes counts as not asked once its head moved or it closed: "Not yet", a push, the
/// look again on the new head, then "Looks good" makes the PR ready. A look an agent dropped strands nothing, and the
/// owner's later yes to a "Not yet" replaces it.
#[test]
fn a_look_not_approved_is_asked_again_on_the_next_head() {
    let mut env = Env::new("merge-look-again");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    agents_merge(&mut env, "app");
    ui_pr_at(&mut env, &w, HEAD);
    let first = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &first.id, "Not yet"));
    sync(&mut env, &w, Pull { files: &["web/src/Pricing.svelte"], ..Pull::default() });
    assert!(lines(&mut env, LOOK, DecisionState::Open).is_empty(), "his \"Not yet\" holds on this head");

    let next = "89abcdef0123";
    ui_pr_at(&mut env, &w, next);
    assert_eq!(env.db_decision(&first.id).state, DecisionState::Done, "the old look closed with the head");
    let second = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    assert_ne!(second.id, first.id, "asked again on the new head");
    let done = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::decide::done(tx, ctx, &second.id));
    assert!(done.is_err(), "an agent never closes his look as done without an answer");
    env.as_(&session("s1"), |tx, ctx| ops::decide::drop(tx, ctx, &second.id, Some("asked twice")));
    sync(&mut env, &w, Pull { head: next, files: &["web/src/Pricing.svelte"], ..Pull::default() });
    let third = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    assert_ne!(third.id, second.id, "a look dropped without his yes is asked again: the PR is never stranded");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &third.id, "Not yet"));
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &third.id, "Looks good"));
    let q = EventQuery {
        decision_id: Some(third.id.clone()),
        kinds: vec!["decision.conflict".into()],
        ..Default::default()
    };
    assert!(env.db.read(|r| r.events(&q)).unwrap().is_empty(), "his later yes is no conflict");
    let pin = Pin { head: Some(next.into()), ..Pin::default() };
    assert!(check_pinned(&mut env, &session("s1"), PR, &pin).ok, "ready on the new head");
}

/// F3: the owner's proof of a look names the PR and what his yes does, and binds the look and the PR.
#[test]
fn a_look_confirmation_names_the_pr_not_a_session() {
    let mut env = Env::new("merge-look-words");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    agents_merge(&mut env, "app");
    ui_pr_at(&mut env, &w, HEAD);
    let look = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    let c = look_confirmation(&mut env, &look.id);
    assert_eq!(c.words, "It looks good: acme/acme-app#560 (feat: invoices) may merge once its checks pass");
    assert_eq!(c.identity, format!("look {} of PR PR_560", look.id));
}

/// F4: any grant naming `*` is every repo, in what is stored and in the owner's words.
#[test]
fn a_grant_with_a_star_is_every_repo() {
    let mut env = Env::new("merge-grant-star");
    seen_repos(&mut env);
    let c = grant_confirmation(&mut env, "app, *", no_github);
    assert_eq!((c.words.as_str(), c.identity.as_str()), ("Let agents merge ready PRs in every repo", "*"));
}

/// F6: a sync carries the old path of a RENAMED file it read before its transaction into the PR's files.
#[test]
fn a_sync_records_the_old_path_of_a_rename() {
    let mut env = Env::new("merge-sync-rename");
    let w = env.work("Pricing");
    let renamed = &[("docs/plans.md", "src/routes/pricing/plans.svelte")];
    sync(&mut env, &w, Pull { files: &["docs/plans.md"], renamed, ..Pull::default() });
    let pr = env.db.read(|r| r.pr(PR)).unwrap().unwrap();
    assert_eq!(pr.detail.previous_files, vec!["src/routes/pricing/plans.svelte".to_string()]);
    assert!(!pr.detail.renamed, "its old path was read");
}

/// F9: loom knows its lines by the mark on their asked fact: an agent's own "Ready to merge" decision is left alone.
#[test]
fn an_agents_own_ready_line_is_not_looms() {
    let mut env = Env::new("merge-line-mark");
    env.start_session("s1");
    let w = env.work("Invoices");
    let ask = DecisionAsk {
        kind: DecisionKind::Command,
        what: format!("{READY}app#560 (feat: invoices)"),
        ask: "Merge it".into(),
        unblocks: format!("{w} merge ({PR})"),
        options: Vec::new(),
        gate_for: None,
        work_id: Some(w.clone()),
    };
    let own = env.as_(&session("s1"), |tx, ctx| ops::decide::ask(tx, ctx, &ask));
    sync(&mut env, &w, Pull { rollup: "FAILURE", failed: &["lint"], ..Pull::default() });
    sync(&mut env, &w, Pull { state: "CLOSED", ..Pull::default() });
    assert_eq!(env.db_decision(&own.id).state, DecisionState::Open, "not dropped as loom's");
    let (cfg, d) = (env.cfg.clone(), env.db_decision(&own.id));
    assert!(env.db_read(|r| ops::ask_card::merge_facts(r, &cfg, &d)).is_none(), "no merge card for it");
}

/// F10: a relayed answer to the owner's look is refused before any dialog.
#[test]
fn a_relayed_look_answer_never_reaches_a_dialog() {
    let mut env = Env::new("merge-look-relayed");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    agents_merge(&mut env, "app");
    ui_pr_at(&mut env, &w, HEAD);
    let look = lines(&mut env, LOOK, DecisionState::Open).remove(0);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let (proof, guard) = env
        .db
        .read(|r| {
            let ctx = session("s1").resolve(r, &cfg, now, Source::Cli)?;
            let proof = ops::merge::look_needs_proof(r, &ctx, &look, "Looks good", true)?;
            Ok((proof, ops::merge::guard_look(r, &ctx, &look)))
        })
        .unwrap();
    assert!(!proof, "no proof dialog for a relayed yes");
    assert_eq!(guard.unwrap_err().code, ErrorCode::Refused);
}

/// n4: the owner's merge before CI was green leaves one failing CI fact on the PR's item, naming the head and the
/// checks still running or failed, so nothing later reads its CI as passed; a green merge leaves none.
#[test]
fn a_merge_before_ci_was_green_is_recorded_on_the_item() {
    let mut env = Env::new("merge-before-green");
    let w = env.work("Invoices");
    let red = Pull { rollup: "FAILURE", failed: &["lint"], running: &["build"], ..Pull::default() };
    sync(&mut env, &w, red);
    sync(
        &mut env,
        &w,
        Pull { state: "MERGED", rollup: "FAILURE", failed: &["lint"], running: &["build"], ..Pull::default() },
    );
    sync(
        &mut env,
        &w,
        Pull { state: "MERGED", rollup: "FAILURE", failed: &["lint"], running: &["build"], ..Pull::default() },
    );
    let flagged = |env: &mut Env, w: &str| -> Vec<Evidence> {
        let all = env.db.read(|r| r.evidence(w)).unwrap();
        all.into_iter().filter(|e| e.flags.iter().any(|f| f == ops::merge::MERGED_BEFORE_GREEN)).collect()
    };
    let facts = flagged(&mut env, &w);
    assert_eq!(facts.len(), 1, "once");
    let e = &facts[0];
    assert!(!e.ok && e.kind == EvidenceKind::Ci && e.revision.as_deref() == Some(HEAD));
    assert!(e.body_md.contains("Still running: build") && e.body_md.contains("Failed: lint"), "{}", e.body_md);

    let green = env.work("Reports");
    let url = "https://github.com/acme/acme-app/pull/561";
    sync(&mut env, &green, Pull { url, ..Pull::default() });
    sync(&mut env, &green, Pull { url, state: "MERGED", ..Pull::default() });
    assert!(flagged(&mut env, &green).is_empty(), "a green merge records nothing");
}

/// Where the checks' tools live, and the program every check here runs, by its full path on this platform.
#[cfg(not(windows))]
const TOOLS: &str = "/opt/tools";
#[cfg(not(windows))]
const CARGO: &str = "/opt/tools/bin/cargo";
#[cfg(windows)]
const TOOLS: &str = r"C:\tools";
#[cfg(windows)]
const CARGO: &str = r"C:\tools\bin\cargo.exe";
/// The check the owner names for both repos: `cargo test --locked` in `loom/`.
const TEST: &[&str] = &[CARGO, "test", "--locked"];

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// The one check the app repo's PRs need from a machine: `check` in `loom/`.
fn app_check(env: &mut Env, check: ops::local_proof::LocalCheck) {
    env.cfg.local_proof.insert("app".into(), vec![check]);
}

fn in_loom(words: &[&str]) -> ops::local_proof::LocalCheck {
    ops::local_proof::LocalCheck { dir: "loom".into(), argv: argv(words), ..Default::default() }
}

/// The owner names `TEST` as the app repo's check and the same for domains, then lets `repos` merge on local proof,
/// having been shown exactly which repos and checks.
fn local_proof_allowed(env: &mut Env, repos: &str) {
    seen_repos(env);
    app_check(env, in_loom(TEST));
    env.cfg.local_proof.insert("acme/acme-domains".into(), vec![in_loom(TEST)]);
    let key = ops::local_proof::LOCAL_PROOF_REPOS;
    let c = repo_grant_confirmation(env, key, repos, no_github);
    set_repo_grant(env, key, &human(), repos, &c, None, no_github).unwrap();
}

/// What `loom pr prove` records after running `words` in `dir` on `tree`, as one of the checks the owner allows for
/// `PR` now (none when he allows none).
fn ran(env: &mut Env, tree: &str, dir: &str, words: &[&str], exit: i32) {
    let check = ops::local_proof::LocalCheck { dir: dir.into(), argv: argv(words), ..Default::default() };
    ran_as(env, tree, &check, exit, false);
}

/// What `loom pr prove` records after running `check` on `tree`: its exit, and whether it changed files of the commit.
fn ran_as(env: &mut Env, tree: &str, check: &ops::local_proof::LocalCheck, exit: i32, changed: bool) {
    let cfg = env.cfg.clone();
    let checks = env.db_read(|r| {
        let p = r.pr(PR)?.expect("PR synced");
        Ok(ops::local_proof::plan(r, &cfg, &p).map(|p| p.digest).unwrap_or_default())
    });
    let ran = ops::local_proof::Ran {
        repo: "acme/acme-app".into(),
        commit: HEAD.into(),
        tree: tree.into(),
        checks,
        check: check.identity(),
        dir: check.folder().into(),
        argv: check.argv.clone(),
        env: [("PATH".to_string(), check.path())].into(),
        program: format!("{TOOLS}/lib/cargo-1.92"),
        program_sha256: "ab".repeat(32),
        exit,
        changed,
        ms: 754_000,
        machine: "build-mac".into(),
        os: "macos aarch64".into(),
        at: None,
    };
    env.advance(1);
    env.as_(&session("s1"), |tx, ctx| ops::local_proof::record(tx, ctx, &ran));
}

fn missing(c: &GateCheck) -> String {
    c.ready.as_ref().map(|r| r.missing.join(" | ")).unwrap_or_default()
}

/// What GitHub reports when it refused to start the PR's jobs `build` and `lint`.
const REFUSED: Pull = Pull { rollup: "FAILURE", refused: &["build", "lint"], ..Pull::DEFAULT };

/// LOOM-918: where the owner allows it and GitHub refused to start the PR's jobs, its agent merges once `loom pr
/// prove` recorded the repo's check passing on the head's exact tree; a failing run, a run on another tree, folder or
/// argv (to the byte and the argument boundary), or no grant is no proof.
#[test]
fn an_agent_merges_on_local_proof_when_github_refused_to_start_ci() {
    let mut env = Env::new("merge-local-proof");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    sync(&mut env, &w, REFUSED);
    evidence(&mut env, &w, HEAD, &[]);
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && missing(&c).contains("GitHub refused to start build, lint"), "no grant: {}", missing(&c));

    local_proof_allowed(&mut env, "app");
    let c = check_as(&mut env, &session("s1"), PR);
    let want = format!("`cargo test --locked` in loom/ hasn't run on tree 7ree000. Run them: `loom pr prove {PR}`");
    assert!(!c.ok && missing(&c).contains(&want), "{}", missing(&c));
    ran(&mut env, TREE, "loom", TEST, 0);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "the recorded pass on the head's tree stands in for CI");
    ran(&mut env, TREE, "loom", TEST, 101);
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && missing(&c).contains("failed (exit 101) on tree 7ree000"), "the latest run decides: {c:?}");
    ran(&mut env, "07her0000", "loom", TEST, 0);
    ran(&mut env, TREE, "", TEST, 0);
    ran(&mut env, TREE, "loom", &["cargo", "test", "--locked"], 0);
    ran(&mut env, TREE, "loom", &[CARGO, "test --locked"], 0);
    ran(&mut env, TREE, "loom", &[CARGO, "test", "--locked "], 0);
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "another tree, folder, program or argv proves nothing");

    ran(&mut env, TREE, "loom", TEST, 0);
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(c.ok, "{c:?}");
    let proof = c.ready.unwrap().local_proof.expect("the merge says it stands on local proof");
    let refused: Vec<&str> = proof.refused.iter().map(|r| r.name.as_str()).collect();
    assert_eq!((proof.tree.as_str(), refused), (TREE, vec!["build", "lint"]));
    assert!(
        proof.summary.contains("GitHub refused to start build, lint on 1234567")
            && proof.summary.contains("`cargo test --locked` in loom/ passed on build-mac (macos aarch64)")
            && !proof.summary.contains(TOOLS),
        "{}",
        proof.summary
    );
}

/// Local proof stands in only for checks GitHub itself refused to start. A red check that ran blocks, and so do a
/// check still running, a job with no steps but no word from GitHub why, and no checks at all.
#[test]
fn local_proof_covers_only_checks_github_refused_to_start() {
    let mut env = Env::new("merge-local-proof-red");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    local_proof_allowed(&mut env, "app");
    sync(&mut env, &w, REFUSED);
    evidence(&mut env, &w, HEAD, &[]);
    ran(&mut env, TREE, "loom", TEST, 0);
    assert!(check_as(&mut env, &session("s1"), PR).ok);

    let cases = [
        ("a red check that ran", Pull { failed: &["test"], ..REFUSED }, "checks failed on 1234567: test"),
        (
            "a check still running",
            Pull { rollup: "PENDING", running: &["test"], ..REFUSED },
            "checks still running on 1234567",
        ),
        ("no steps, no refusal", Pull { stepless: &["e2e"], ..REFUSED }, "checks failed on 1234567: e2e"),
        ("no checks at all", Pull { rollup: "", refused: &[], ..REFUSED }, "no checks ran on 1234567"),
    ];
    for (case, pull, why) in cases {
        sync(&mut env, &w, pull);
        let c = check_as(&mut env, &session("s1"), PR);
        assert!(!c.ok && missing(&c).contains(why), "{case}: {}", missing(&c));
    }
    sync(&mut env, &w, REFUSED);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "GitHub's refusal again");
}

/// A merge on local proof stands on a review of exactly its head: a review of an earlier head that only merged the
/// base in carries over for green CI, never for local proof.
#[test]
fn a_merge_on_local_proof_needs_a_review_of_exactly_its_head() {
    let mut env = Env::new("merge-local-proof-review");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    local_proof_allowed(&mut env, "app");
    let (reviewed, merged_base, base) = pr_clone_with_base_merged(&mut env);
    sync(&mut env, &w, Pull { head: &reviewed, base: &base, ..Pull::default() });
    evidence(&mut env, &w, &reviewed, &[]);
    sync(&mut env, &w, Pull { head: &merged_base, base: &base, ..Pull::default() });
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(c.ok, "green CI: the review carries over a head that only merged the base in: {c:?}");

    sync(&mut env, &w, Pull { head: &merged_base, base: &base, ..REFUSED });
    ran(&mut env, TREE, "loom", TEST, 0);
    let c = check_as(&mut env, &session("s1"), PR);
    let want = format!("head is now {}: a merge on local proof needs a review of exactly its head", &merged_base[..7]);
    assert!(!c.ok && missing(&c).contains(&want), "{}", missing(&c));
    evidence(&mut env, &w, &merged_base, &[]);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "reviewed at the head itself");
}

/// A clone of the app repo where `PR`'s reviewed head is followed by a head that only merges `main` in, both
/// fetched as the PR's head: (reviewed, merged, `main`'s tip as GitHub shows it).
fn pr_clone_with_base_merged(env: &mut Env) -> (String, String, String) {
    let git = |dir: &std::path::Path, args: &[&str]| -> String {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let (root, origin, work) = (env.dir.join("clones"), env.dir.join("origin.git"), env.dir.join("work"));
    std::fs::create_dir_all(&root).unwrap();
    git(&env.dir, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    git(&env.dir, &["clone", "-q", origin.to_str().unwrap(), work.to_str().unwrap()]);
    git(&work, &["config", "user.email", "t@example.com"]);
    git(&work, &["config", "user.name", "t"]);
    let commit = |name: &str, msg: &str| {
        std::fs::write(work.join(name), msg).unwrap();
        git(&work, &["add", "."]);
        git(&work, &["commit", "-q", "-m", msg]);
        git(&work, &["rev-parse", "HEAD"])
    };
    git(&work, &["checkout", "-q", "-b", "main"]);
    commit("a.txt", "base");
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["checkout", "-q", "-b", "invoices"]);
    let reviewed = commit("b.txt", "the change");
    git(&work, &["push", "-q", "origin", "HEAD:refs/pull/560/head"]);
    git(&env.dir, &["clone", "-q", origin.to_str().unwrap(), root.join("acme-app").to_str().unwrap()]);
    git(&work, &["checkout", "-q", "main"]);
    commit("c.txt", "main moves on");
    git(&work, &["push", "-q", "origin", "main"]);
    git(&work, &["checkout", "-q", "invoices"]);
    git(&work, &["merge", "-q", "--no-edit", "main"]);
    let merged = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "-f", "origin", "HEAD:refs/pull/560/head"]);
    env.cfg.gh.clones = Some(root.to_string_lossy().into_owned());
    // The merge gate reads the PR's commits from "GitHub", the bare repository, never from the clone.
    env.cfg.gh.git_remote = Some(origin.to_string_lossy().into_owned());
    let base = git(&work, &["rev-parse", "main"]);
    (reviewed, merged, base)
}

/// A clone can only lack what a review needs, never make one carry: a head with a commit of its own after the review
/// doesn't carry it, whether the clone's `origin/main` was moved over that commit, a replace ref shows the head as a
/// clean base merge, or `[gh.clone_dirs]` points at another such clone: the gate reads GitHub's commits. A head that
/// only merged the base in still carries the review.
#[test]
fn a_doctored_clone_cannot_make_a_review_carry() {
    let mut env = Env::new("merge-doctored-clone");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    let (reviewed, merged, base) = pr_clone_with_base_merged(&mut env);
    let git = |dir: &std::path::Path, args: &[&str]| -> String {
        let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    let (work, clone) = (env.dir.join("work"), env.dir.join("clones").join("acme-app"));
    sync(&mut env, &w, Pull { head: &reviewed, base: &base, ..Pull::default() });
    evidence(&mut env, &w, &reviewed, &[]);

    // The new head: a commit no one reviewed, then main merged in.
    git(&work, &["checkout", "-q", "-b", "sneaky", &reviewed]);
    std::fs::write(work.join("unreviewed.txt"), "new work").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "unreviewed"]);
    git(&work, &["merge", "-q", "--no-edit", "main"]);
    let sneaky = git(&work, &["rev-parse", "HEAD"]);
    git(&work, &["push", "-q", "origin", &format!("{merged}:refs/heads/clean-merge")]);
    git(&work, &["push", "-q", "-f", "origin", "HEAD:refs/pull/560/head"]);
    // The clone holds every commit, as one an agent works in would; the gate never reads it.
    git(&clone, &["fetch", "-q", "origin", "+refs/pull/560/head:refs/pr"]);
    let refused = |env: &mut Env, how: &str| {
        sync(env, &w, Pull { head: &sneaky, base: &base, ..Pull::default() });
        let c = check_as(env, &session("s1"), PR);
        assert!(!c.ok && missing(&c).contains("review"), "{how}: {}", missing(&c));
    };
    refused(&mut env, "the honest clone");

    git(&clone, &["update-ref", "refs/remotes/origin/main", &sneaky]);
    refused(&mut env, "origin/main moved over the unreviewed commit");
    git(&clone, &["fetch", "-q", "origin", "+main:refs/remotes/origin/main", "refs/heads/clean-merge"]);

    git(&clone, &["replace", &sneaky, &merged]);
    refused(&mut env, "a replace ref showing the head as a clean base merge");
    git(&clone, &["replace", "-d", &sneaky]);

    let other = env.dir.join("elsewhere").join("acme-app");
    git(&env.dir, &["clone", "-q", clone.to_str().unwrap(), other.to_str().unwrap()]);
    let bare = env.dir.join("origin.git");
    git(&other, &["fetch", "-q", bare.to_str().unwrap(), "+refs/pull/560/head:refs/sneaky"]);
    git(&other, &["update-ref", "refs/remotes/origin/main", &sneaky]);
    env.cfg.gh.clone_dirs.insert("acme-app".into(), other.to_string_lossy().into_owned());
    refused(&mut env, "clone_dirs pointing at a doctored clone");
    env.cfg.gh.clone_dirs.clear();

    sync(&mut env, &w, Pull { head: &merged, base: &base, ..Pull::default() });
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(c.ok, "the honest clone carries the review over a head that only merged the base in: {}", missing(&c));
}

/// Why loom couldn't read GitHub's commits reaches the gate's refusal, not only "reviewed at X, head is now Y": here a
/// test build with no test remote to read from.
#[test]
fn why_github_couldnt_be_read_is_in_the_refusal() {
    let mut env = Env::new("merge-unread-why");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    let (reviewed, merged, base) = pr_clone_with_base_merged(&mut env);
    env.cfg.gh.git_remote = None;
    sync(&mut env, &w, Pull { head: &reviewed, base: &base, ..Pull::default() });
    evidence(&mut env, &w, &reviewed, &[]);
    sync(&mut env, &w, Pull { head: &merged, base: &base, ..Pull::default() });
    let c = check_as(&mut env, &session("s1"), PR);
    let why = missing(&c);
    assert!(!c.ok && why.contains("couldn't read GitHub's commits") && why.contains("test remote"), "{why}");
}

/// With no git only the system's owner can change (the only place loom looks holds this user's own `git`), the gate
/// asks GitHub nothing, the review doesn't carry, and the refusal says why and what to install. The untrusted git
/// never runs.
#[cfg(unix)]
#[test]
fn without_a_trusted_git_a_review_does_not_carry_and_the_refusal_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let mut env = Env::new("merge-no-trusted-git");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    let (reviewed, merged, base) = pr_clone_with_base_merged(&mut env);
    let ran = env.dir.join("fake-git-ran");
    let fake = env.dir.join("bin").join("git");
    std::fs::create_dir_all(fake.parent().unwrap()).unwrap();
    std::fs::write(&fake, format!("#!/bin/sh\necho \"$@\" >> {}\nexit 1\n", ran.display())).unwrap();
    std::fs::set_permissions(&fake, PermissionsExt::from_mode(0o755)).unwrap();
    loom::gh::heads::test_git_places(Some(vec![fake]));
    sync(&mut env, &w, Pull { head: &reviewed, base: &base, ..Pull::default() });
    evidence(&mut env, &w, &reviewed, &[]);
    sync(&mut env, &w, Pull { head: &merged, base: &base, ..Pull::default() });
    let c = check_as(&mut env, &session("s1"), PR);
    loom::gh::heads::test_git_places(None);
    let why = missing(&c);
    assert!(!c.ok && why.contains("no git that only the system's owner can change") && why.contains("install"), "{why}");
    assert!(!ran.exists(), "the untrusted git ran: {:?}", std::fs::read_to_string(&ran));
}

/// git in `dir`, its output; panics when it fails.
fn run_git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A PR reviewed at one head whose next head adds a commit no one reviewed and then merges main in: the review must
/// not carry. The clone at `clones/acme-app` is the agent's to doctor before the gate reads anything.
struct Doctored {
    w: String,
    reviewed: String,
    merged: String,
    sneaky: String,
    base: String,
    clone: std::path::PathBuf,
}

fn doctored(env: &mut Env) -> Doctored {
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(env, "app");
    let (reviewed, merged, base) = pr_clone_with_base_merged(env);
    let work = env.dir.join("work");
    run_git(&work, &["checkout", "-q", "-b", "sneaky", &reviewed]);
    std::fs::write(work.join("unreviewed.txt"), "new work").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-q", "-m", "unreviewed"]);
    run_git(&work, &["merge", "-q", "--no-edit", "main"]);
    let sneaky = run_git(&work, &["rev-parse", "HEAD"]);
    run_git(&work, &["push", "-q", "-f", "origin", "HEAD:refs/pull/560/head"]);
    sync(env, &w, Pull { head: &reviewed, base: &base, ..Pull::default() });
    evidence(env, &w, &reviewed, &[]);
    Doctored { w, reviewed, merged, sneaky, base, clone: env.dir.join("clones").join("acme-app") }
}

impl Doctored {
    /// The gate on the sneaky head: the review must not carry.
    fn refused(&self, env: &mut Env, how: &str) {
        sync(env, &self.w, Pull { head: &self.sneaky, base: &self.base, ..Pull::default() });
        let c = check_as(env, &session("s1"), PR);
        assert!(!c.ok && missing(&c).contains("review"), "{how}: {}", missing(&c));
    }

    /// Plants a loose object in the clone under `id` whose content is `kind` `body`: git never checks a loose
    /// object's content against its name when it reads it.
    fn forge(&self, env: &Env, id: &str, kind: &str, body: &[u8]) {
        let scratch = env.dir.join("forge.git");
        if !scratch.exists() {
            run_git(&env.dir, &["init", "-q", "--bare", scratch.to_str().unwrap()]);
        }
        let mut child = std::process::Command::new("git")
            .arg("-C")
            .arg(&scratch)
            .args(["hash-object", "-t", kind, "-w", "--literally", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(body).unwrap();
        let real = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).trim().to_string();
        let from = scratch.join("objects").join(&real[..2]).join(&real[2..]);
        let to = self.clone.join(".git").join("objects").join(&id[..2]);
        std::fs::create_dir_all(&to).unwrap();
        // Removed first: a local clone hard-links its objects, and writing through the link would change "GitHub" too.
        let _ = std::fs::remove_file(to.join(&id[2..]));
        std::fs::copy(from, to.join(&id[2..])).unwrap();
    }

    /// Fetches every commit "GitHub" has into the clone, as the old gate would have, so a forged object replaces one
    /// the clone already holds instead of being fetched over.
    fn fetch_all(&self, env: &Env) {
        let origin = env.dir.join("origin.git");
        run_git(&self.clone, &["fetch", "-q", origin.to_str().unwrap(), "+refs/pull/560/head:refs/pr", "+main:refs/main"]);
    }
}

/// The raw bytes of object `id` in `dir`.
fn object_bytes(dir: &std::path::Path, kind: &str, id: &str) -> Vec<u8> {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(["cat-file", kind, id]).output().unwrap();
    assert!(out.status.success(), "git cat-file {kind} {id}");
    out.stdout
}

/// A head that merges main in and adds unreviewed work in that same merge, and a forged tree in the clone under the
/// id of main's tree: redoing the merge in the clone would give the head's tree. git checks the commits a command is
/// given, never the trees it reads from them, so the old gate carried the review.
#[test]
fn a_forged_base_tree_in_the_clone_cannot_make_a_review_carry() {
    let mut env = Env::new("merge-forged-base-tree");
    let mut d = doctored(&mut env);
    let work = env.dir.join("work");
    run_git(&work, &["checkout", "-q", "-B", "evil", &d.reviewed]);
    run_git(&work, &["merge", "-q", "--no-commit", "main"]);
    std::fs::write(work.join("unreviewed.txt"), "slipped into the merge").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-q", "--no-edit"]);
    d.sneaky = run_git(&work, &["rev-parse", "HEAD"]);
    run_git(&work, &["push", "-q", "-f", "origin", "HEAD:refs/pull/560/head"]);
    d.fetch_all(&env);
    let base_tree = run_git(&work, &["rev-parse", &format!("{}^{{tree}}", d.base)]);
    let head_tree = run_git(&work, &["rev-parse", "HEAD^{tree}"]);
    d.forge(&env, &base_tree, "tree", &object_bytes(&work, "tree", &head_tree));
    d.refused(&mut env, "a forged tree for main's tip");
}

/// The unreviewed commit under the head, forged in the clone as a merge of main (a walked parent, which git doesn't
/// check), and main's tree forged to hold its change: the walk sees only base merges, and the redone merge matches.
#[test]
fn a_forged_walked_parent_in_the_clone_cannot_make_a_review_carry() {
    let mut env = Env::new("merge-forged-parent");
    let d = doctored(&mut env);
    let work = env.dir.join("work");
    d.fetch_all(&env);
    let own = run_git(&work, &["rev-parse", &format!("{}^1", d.sneaky)]);
    let own_tree = run_git(&work, &["rev-parse", &format!("{own}^{{tree}}")]);
    let as_merge = format!(
        "tree {own_tree}\nparent {}\nparent {}\nauthor t <t@example.com> 0 +0000\ncommitter t <t@example.com> 0 +0000\n\nMerge main\n",
        d.reviewed, d.base
    );
    d.forge(&env, &own, "commit", as_merge.as_bytes());
    let base_tree = run_git(&work, &["rev-parse", &format!("{}^{{tree}}", d.base)]);
    let head_tree = run_git(&work, &["rev-parse", &format!("{}^{{tree}}", d.sneaky)]);
    d.forge(&env, &base_tree, "tree", &object_bytes(&work, "tree", &head_tree));
    d.refused(&mut env, "a walked parent forged as a base merge");
}

/// A merge driver in the clone's `info/attributes` that "resolves" a conflict with content no one reviewed: the head
/// merges main in and settles the conflict its own way, and redoing that merge in the clone would agree with it.
#[test]
fn a_merge_driver_in_the_clone_cannot_make_a_review_carry() {
    let mut env = Env::new("merge-driver");
    let mut d = doctored(&mut env);
    let work = env.dir.join("work");
    run_git(&work, &["checkout", "-q", "main"]);
    std::fs::write(work.join("b.txt"), "main's own b").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-q", "-m", "main adds b"]);
    run_git(&work, &["push", "-q", "origin", "main"]);
    d.base = run_git(&work, &["rev-parse", "main"]);
    run_git(&work, &["checkout", "-q", "-B", "settled", &d.reviewed]);
    let conflict = std::process::Command::new("git").arg("-C").arg(&work).args(["merge", "-q", "--no-edit", "main"]).output();
    assert!(!conflict.unwrap().status.success(), "the base merge conflicts on b.txt");
    std::fs::write(work.join("b.txt"), "unreviewed").unwrap();
    run_git(&work, &["add", "."]);
    run_git(&work, &["commit", "-q", "--no-edit"]);
    d.sneaky = run_git(&work, &["rev-parse", "HEAD"]);
    run_git(&work, &["push", "-q", "-f", "origin", "HEAD:refs/pull/560/head"]);
    let settled = env.dir.join("settled.txt");
    std::fs::write(&settled, "unreviewed").unwrap();
    let info = d.clone.join(".git").join("info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "* merge=settle\n").unwrap();
    run_git(&d.clone, &["config", "merge.settle.driver", &format!("cp {} %A", settled.display())]);
    d.refused(&mut env, "a merge driver that settles the conflict as the head did");
}

/// A short id in a review's ref that is a ref in the clone, pointing at the unreviewed head, is refused when it is
/// recorded; the review never carries.
#[test]
fn a_short_id_that_names_a_ref_in_the_clone_is_refused() {
    let mut env = Env::new("merge-short-ref");
    let d = doctored(&mut env);
    sync(&mut env, &d.w, Pull { head: &d.sneaky, base: &d.base, ..Pull::default() });
    let fake = "0000000";
    run_git(&d.clone, &["fetch", "-q", env.dir.join("origin.git").to_str().unwrap(), &format!("+refs/pull/560/head:refs/heads/{fake}")]);
    let review = EvidenceAdd {
        revision: None,
        reference: Some(format!("app#560@{fake} app#561@{fake}")),
        ..review(&d.w)
    };
    let added = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &review));
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && missing(&c).contains("review"), "a short ref never carries: {}", missing(&c));
    assert!(added.is_err(), "a short id loom doesn't know is refused when it is recorded");
}

/// No program the clone names runs while the gate reads a PR's commits: not a merge driver, a hook, an fsmonitor, a
/// promisor's upload-pack, an include, an SSH command, a credential helper or an alternate-refs command.
#[test]
fn no_program_from_the_clone_runs_at_the_gate() {
    let mut env = Env::new("merge-no-program");
    let d = doctored(&mut env);
    let marker = env.dir.join("ran");
    let touch = format!("touch {}", marker.display());
    let info = d.clone.join(".git").join("info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("attributes"), "* merge=mark\n").unwrap();
    let included = env.dir.join("included.cfg");
    std::fs::write(&included, format!("[core]\n\tfsmonitor = {touch}\n")).unwrap();
    for (key, value) in [
        ("merge.mark.driver", touch.clone()),
        ("core.fsmonitor", touch.clone()),
        ("core.sshCommand", touch.clone()),
        ("core.hooksPath", d.clone.join("hooks").to_string_lossy().into_owned()),
        ("include.path", included.to_string_lossy().into_owned()),
        ("credential.helper", format!("!{touch}")),
        ("core.alternateRefsCommand", touch.clone()),
        ("remote.origin.uploadpack", touch.clone()),
        ("remote.origin.promisor", "true".into()),
        ("extensions.partialclone", "origin".into()),
    ] {
        run_git(&d.clone, &["config", key, &value]);
    }
    run_git(&d.clone, &["config", "core.repositoryformatversion", "1"]);
    let hooks = d.clone.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    for hook in ["reference-transaction", "post-checkout", "pre-auto-gc"] {
        let path = hooks.join(hook);
        std::fs::write(&path, format!("#!/bin/sh\n{touch}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    d.refused(&mut env, "a clone naming programs");
    sync(&mut env, &d.w, Pull { head: &d.merged, base: &d.base, ..Pull::default() });
    let _ = check_as(&mut env, &session("s1"), PR);
    assert!(!marker.exists(), "a program the clone names ran");
}

/// The repo needs its checks named, each program by its full path; the owner names each repo (no `*`), is shown
/// every value exactly, and a repo he didn't allow (by GitHub's id) gets nothing.
#[test]
fn local_proof_needs_the_repos_checks_and_its_own_grant() {
    let mut env = Env::new("merge-local-proof-grant");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    local_proof_allowed(&mut env, "app");
    sync(&mut env, &w, REFUSED);
    evidence(&mut env, &w, HEAD, &[]);
    ran(&mut env, TREE, "loom/", TEST, 0);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "`loom/` and `loom` are one folder");

    local_proof_allowed(&mut env, "domains");
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "the grant names another repo now");
    let key = ops::local_proof::LOCAL_PROOF_REPOS;
    let words = repo_grant_confirmation(&mut env, key, "app", no_github).words;
    let want = format!(
        "Let PRs merge when GitHub refuses to start their CI, on loom's own passing runs, in a fresh export of the head \
         commit, of: acme/acme-app: [{CARGO:?}, \"test\", \"--locked\"] in \"loom/\" on PATH {:?}; \
         no longer for acme/acme-domains (1 repo in all)",
        in_loom(TEST).path()
    );
    assert_eq!(words, want, "the exact repos and checks, and the PATH they run on");
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::settings::set(tx, ctx, key, Some("app"), None));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused, "an agent never sets it without the owner's proof");
    let (cfg, ids) = (env.cfg.clone(), loom::domain::ops::merge::RepoIds::from([("acme/acme-app".into(), APP_ID)]));
    let star = env.db.read(|r| ops::settings::confirmation(r, &cfg, key, Edit::To(Some("*")), &ids)).unwrap_err();
    assert!(star.message.contains("name each repo, not *"), "{}", star.message);
    app_check(&mut env, in_loom(&["cargo", "test"]));
    let cfg = env.cfg.clone();
    let relative = env.db.read(|r| ops::settings::confirmation(r, &cfg, key, Edit::To(Some("app")), &ids)).unwrap_err();
    assert!(relative.message.contains("no full path"), "{}", relative.message);
    env.cfg.local_proof.clear();
    let cfg = env.cfg.clone();
    let none = env.db.read(|r| ops::settings::confirmation(r, &cfg, key, Edit::To(Some("app")), &ids)).unwrap_err();
    assert!(none.message.contains("has no checks for local proof"), "nothing to prove: {}", none.message);
}

/// The checks are the owner's: what he confirmed binds every byte of them, so a check changed in the config file
/// afterwards (an agent can write one) proves nothing until he confirms again, and runs made as the old checks don't
/// count for the new ones.
#[test]
fn a_check_changed_after_the_owner_allowed_it_proves_nothing() {
    let mut env = Env::new("merge-local-proof-bound");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    local_proof_allowed(&mut env, "app");
    sync(&mut env, &w, REFUSED);
    evidence(&mut env, &w, HEAD, &[]);
    ran(&mut env, TREE, "loom", TEST, 0);
    assert!(check_as(&mut env, &session("s1"), PR).ok);
    let with_env = ops::local_proof::LocalCheck { env: [("RUSTFLAGS".into(), "-C x".into())].into(), ..in_loom(TEST) };
    let passing = ops::local_proof::LocalCheck { pass_env: vec!["CARGO_TARGET_DIR".into()], ..in_loom(TEST) };
    for changed in [in_loom(&[CARGO, "test", "--locked "]), in_loom(&[CARGO, "test  --locked"]), with_env, passing] {
        app_check(&mut env, changed.clone());
        let c = check_as(&mut env, &session("s1"), PR);
        assert!(!c.ok && missing(&c).contains("checks changed since the owner allowed"), "{changed:?}: {c:?}");
    }
    app_check(&mut env, in_loom(TEST));
    assert!(check_as(&mut env, &session("s1"), PR).ok, "the checks he confirmed, byte for byte");

    let key = ops::local_proof::LOCAL_PROOF_REPOS;
    let with_env =
        ops::local_proof::LocalCheck { env: [("RUST_TEST_THREADS".into(), "2".into())].into(), ..in_loom(TEST) };
    app_check(&mut env, with_env.clone());
    let c = repo_grant_confirmation(&mut env, key, "app", no_github);
    assert!(c.words.contains("with \"RUST_TEST_THREADS\"=\"2\""), "{}", c.words);
    assert!(c.words.contains("of: acme/acme-app (checks changed): "), "{}", c.words);
    set_repo_grant(&mut env, key, &human(), "app", &c, None, no_github).unwrap();
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && missing(&c).contains("hasn't run on tree"), "a run as the old checks: {c:?}");
    ran(&mut env, TREE, "loom", TEST, 0);
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "a run without its environment is another check's");
    ran_as(&mut env, TREE, &with_env, 0, false);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "run as the checks he confirmed now");
}

/// Two checks alike but for their environment are two checks: each needs its own passing run, so one's pass never
/// covers the other's failure; and a check named twice is refused before the owner confirms it.
#[test]
fn each_check_needs_its_own_run_its_environment_included() {
    let mut env = Env::new("merge-local-proof-env");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    seen_repos(&mut env);
    let plain = in_loom(TEST);
    let featured =
        ops::local_proof::LocalCheck { env: [("FEATURES".into(), "billing".into())].into(), ..in_loom(TEST) };
    env.cfg.local_proof.insert("app".into(), vec![plain.clone(), featured.clone()]);
    let key = ops::local_proof::LOCAL_PROOF_REPOS;
    let c = repo_grant_confirmation(&mut env, key, "app", no_github);
    set_repo_grant(&mut env, key, &human(), "app", &c, None, no_github).unwrap();
    sync(&mut env, &w, REFUSED);
    evidence(&mut env, &w, HEAD, &[]);
    ran_as(&mut env, TREE, &plain, 101, false);
    ran_as(&mut env, TREE, &featured, 0, false);
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(
        !c.ok && missing(&c).contains("failed (exit 101)"),
        "the featured pass doesn't cover the plain failure: {c:?}"
    );
    ran_as(&mut env, TREE, &plain, 0, false);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "each passed as itself");

    let again = ops::local_proof::LocalCheck { dir: "loom/".into(), ..in_loom(TEST) };
    env.cfg.local_proof.insert("app".into(), vec![plain, again]);
    let (cfg, ids) = (env.cfg.clone(), loom::domain::ops::merge::RepoIds::from([("acme/acme-app".into(), APP_ID)]));
    let twice = env.db.read(|r| ops::settings::confirmation(r, &cfg, key, Edit::To(Some("app")), &ids)).unwrap_err();
    assert!(twice.message.contains("names `cargo test --locked` in loom/ twice"), "{}", twice.message);
}

/// A run that changed files of the commit failed, whatever its exit: it supersedes an earlier pass on the same tree.
#[test]
fn a_run_that_changed_the_commit_fails_over_an_earlier_pass() {
    let mut env = Env::new("merge-local-proof-changed");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    local_proof_allowed(&mut env, "app");
    sync(&mut env, &w, REFUSED);
    evidence(&mut env, &w, HEAD, &[]);
    ran(&mut env, TREE, "loom", TEST, 0);
    assert!(check_as(&mut env, &session("s1"), PR).ok);
    ran_as(&mut env, TREE, &in_loom(TEST), 0, true);
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && missing(&c).contains("changed files of the commit on tree 7ree000"), "{c:?}");
}

/// A merge on local proof is recorded on the proof its gate passed on, whatever holds when the merge is seen; a merge
/// whose gate never passed on local proof is a merge before green CI.
#[test]
fn a_merge_is_recorded_on_the_proof_that_authorized_it() {
    let mut env = Env::new("merge-local-proof-retire");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    local_proof_allowed(&mut env, "app");
    sync(&mut env, &w, REFUSED);
    evidence(&mut env, &w, HEAD, &[]);
    ran(&mut env, TREE, "loom", TEST, 0);
    let proof =
        check_as(&mut env, &session("s1"), PR).ready.and_then(|r| r.local_proof).expect("passes on local proof");
    env.as_(&session("s1"), |tx, ctx| {
        let p = tx.pr(PR)?.expect("synced");
        ops::local_proof::authorize(tx, ctx, &p, &proof)
    });
    ran(&mut env, TREE, "loom", TEST, 1);
    let merged = Pull { state: "MERGED", ..REFUSED };
    let said = |report: loom::gh::SyncReport| report.merged_on_local_proof.map(|p| p.summary);
    assert_eq!(said(sync(&mut env, &w, merged)), Some(proof.summary.clone()), "the sync says what the merge stood on");
    assert_eq!(said(sync(&mut env, &w, merged)), Some(proof.summary.clone()), "and again on a re-run");
    let all = env.db.read(|r| r.evidence(&w)).unwrap();
    let flagged = |flag: &str| all.iter().filter(|e| e.flags.iter().any(|f| f == flag)).collect::<Vec<_>>();
    assert!(flagged(ops::merge::MERGED_BEFORE_GREEN).is_empty(), "not a merge before green");
    let facts = flagged(ops::local_proof::MERGED_ON_LOCAL_PROOF);
    assert_eq!(facts.len(), 1, "once");
    assert!(facts[0].ok && facts[0].kind == EvidenceKind::Ci && facts[0].revision.as_deref() == Some(HEAD));
    assert!(facts[0].body_md.contains("`cargo test --locked` in loom/ passed on build-mac"), "{}", facts[0].body_md);

    let other = env.work("Reports");
    let open = sync(&mut env, &other, Pull { url: OTHER, ..REFUSED });
    assert_eq!(open.merged_on_local_proof, None, "an open PR merged on nothing yet");
    ran(&mut env, TREE, "loom", TEST, 0);
    let merged = sync(&mut env, &other, Pull { url: OTHER, state: "MERGED", ..REFUSED });
    assert_eq!(merged.merged_on_local_proof, None, "its gate never passed on local proof");
    let all = env.db.read(|r| r.evidence(&other)).unwrap();
    let flags: Vec<&str> = all.iter().flat_map(|e| e.flags.iter().map(String::as_str)).collect();
    assert!(
        flags.contains(&ops::merge::MERGED_BEFORE_GREEN) && !flags.contains(&ops::local_proof::MERGED_ON_LOCAL_PROOF),
        "its gate never passed on local proof: {flags:?}"
    );
}

/// Evidence on `work` for the PR at `url` at `HEAD`: a review with no `flags`, else a manual check with them.
fn add_evidence(env: &mut Env, work: &str, url: &str, flags: &[&str], ok: bool) {
    let kind = if flags.is_empty() { EvidenceKind::Review } else { EvidenceKind::Manual };
    let flags = flags.iter().map(|f| f.to_string()).collect();
    let input = EvidenceAdd { kind, flags, ok, reference: Some(url.into()), ..review(work) };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

/// The owner's own GitHub logins, set as he would (a critical setting).
fn own_logins(env: &mut Env, logins: &str) {
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::throttle::OWN_LOGINS, Some(logins), None));
}

/// Full throttle lets an agent merge in the owner's own repo with no owner wait, while CI and review still hold.
#[test]
fn full_throttle_drops_the_owners_waits_and_keeps_the_quality_checks() {
    let mut env = Env::new("merge-throttle");
    own_logins(&mut env, "acme");
    env.start_session("s1");
    let w = env.work_with(WorkCreate { title: "Pricing page".into(), areas: vec!["ui".into()], ..Default::default() });
    let ui = || Pull { files: &["web/src/Pricing.svelte"], ..Pull::default() };
    sync(&mut env, &w, ui());
    evidence(&mut env, &w, HEAD, &[]);
    evidence(&mut env, &w, HEAD, &["ui_rubric"]);
    sync(&mut env, &w, ui());
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "off: the owner merges");
    assert_eq!(lines(&mut env, READY, DecisionState::Open).len(), 1);

    let agent_on = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::throttle::on(tx, ctx, None));
    assert_eq!(agent_on.unwrap_err().code, ErrorCode::Refused, "an agent never turns it on");
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    sync(&mut env, &w, ui());
    assert!(lines(&mut env, READY, DecisionState::Open).is_empty(), "no Ready line for the owner");
    assert!(lines(&mut env, LOOK, DecisionState::Open).is_empty(), "no look asked");
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(c.ok, "its agent merges it: {c:?}");

    sync(&mut env, &w, Pull { rollup: "FAILURE", ..ui() });
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "a red CI still holds it");

    own_logins(&mut env, "someone-else");
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    sync(&mut env, &w, ui());
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "an organisation's repo keeps who merges as set");

    env.as_(&session("s1"), |tx, ctx| ops::throttle::off(tx, ctx)).unwrap();
    sync(&mut env, &w, ui());
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "off again: the owner's waits are back");
}

/// Full throttle never drops money UI, a check that ran and failed, or an organisation repo's look.
#[test]
fn full_throttle_keeps_money_ui_failed_checks_and_org_looks() {
    let mut env = Env::new("merge-throttle-holds");
    own_logins(&mut env, "acme");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    let w = env.work_with(WorkCreate { title: "Plans".into(), areas: vec!["ui".into()], ..Default::default() });

    let pricing = || Pull { files: &["web/src/pricing/Plan.svelte"], ..Pull::default() };
    sync(&mut env, &w, pricing());
    evidence(&mut env, &w, HEAD, &[]);
    evidence(&mut env, &w, HEAD, &["ui_rubric"]);
    sync(&mut env, &w, pricing());
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("Money")), "money UI waits for the owner");
    assert_eq!(lines(&mut env, LOOK, DecisionState::Open).len(), 1, "the owner is asked to look at it");

    let w2 = env.work_with(WorkCreate { title: "Form".into(), areas: vec!["ui".into()], ..Default::default() });
    let form = || Pull { url: OTHER, files: &["web/src/Form.svelte"], ..Pull::default() };
    sync(&mut env, &w2, form());
    add_evidence(&mut env, &w2, OTHER, &[], true);
    add_evidence(&mut env, &w2, OTHER, &["ui_rubric"], false);
    sync(&mut env, &w2, form());
    let c = check_as(&mut env, &session("s1"), OTHER);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("UI rubric")), "a failed check still holds");

    own_logins(&mut env, "someone-else");
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    agents_merge(&mut env, "app");
    let w3 = env.work_with(WorkCreate { title: "Banner".into(), areas: vec!["ui".into()], ..Default::default() });
    let banner = || Pull { url: THIRD, files: &["web/src/Banner.svelte"], ..Pull::default() };
    sync(&mut env, &w3, banner());
    add_evidence(&mut env, &w3, THIRD, &[], true);
    add_evidence(&mut env, &w3, THIRD, &["ui_rubric"], true);
    sync(&mut env, &w3, banner());
    let c = check_as(&mut env, &session("s1"), THIRD);
    assert!(
        !c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("UI customers see")),
        "an org repo keeps its look"
    );
}

/// Full throttle drops only the plain look: any other owner check, a custom one included, still holds.
#[test]
fn full_throttle_keeps_every_owner_check_but_the_plain_look() {
    let mut env = Env::new("merge-throttle-owner-checks");
    let auth =
        json!({"id": "auth-look", "kind": "owner", "name": "Auth changes the owner reads", "paths": ["**/auth/**"]});
    env.cfg.council.check.push(serde_json::from_value(auth).unwrap());
    own_logins(&mut env, "acme");
    env.start_session("s1");
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    let w = env.work("Login");
    let pull = || Pull { files: &["src/auth/login.ts"], ..Pull::default() };
    sync(&mut env, &w, pull());
    evidence(&mut env, &w, HEAD, &[]);
    sync(&mut env, &w, pull());
    let c = check_as(&mut env, &session("s1"), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("Auth changes")), "an owner check holds");
}

/// Full throttle ends when its time runs out: the owner's waits come back.
#[test]
fn full_throttle_ends_when_its_time_runs_out() {
    let mut env = Env::new("merge-throttle-ends");
    own_logins(&mut env, "acme");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let in_an_hour = env.now().plus(std::time::Duration::from_secs(3600));
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, Some(in_an_hour)));
    sync(&mut env, &w, Pull::default());
    assert!(check_as(&mut env, &session("s1"), PR).ok, "on: its agent merges it");
    env.advance(120);
    sync(&mut env, &w, Pull::default());
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "after its end the owner merges again");
    let too_long = env.now().plus(std::time::Duration::from_secs(8 * 24 * 3600));
    let refused = env.try_as(&human(), Source::Cli, |tx, ctx| ops::throttle::on(tx, ctx, Some(too_long)));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Usage, "at most 7 days");
}

/// With the first-principles switch on, a review recorded before it was turned on still counts; one recorded after
/// must answer the question.
#[test]
fn a_review_from_before_the_first_principles_switch_still_counts() {
    let mut env = Env::new("merge-first-principles-before");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    env.advance(1);
    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    assert!(check_as(&mut env, &human(), PR).ok, "recorded before the switch: it counts as it is");

    env.advance(1);
    let after = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &review(&w)));
    let refused = after.unwrap_err();
    assert!(refused.message.contains("First principles"), "recorded after: it must answer: {}", refused.message);
    assert!(check_as(&mut env, &human(), PR).ok, "the refused review never replaced the one before the switch");
}

/// A review recorded without a part the merge gate requires is refused when it is recorded, naming every part it
/// lacks at once; a failed review needs no answer, since it never passes the gate.
#[test]
fn a_review_missing_its_parts_is_refused_when_recorded() {
    let mut env = Env::new("merge-review-refused-early");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    env.advance(1);

    let bare = EvidenceAdd { revision: None, reference: Some(PR.into()), ..review(&w) };
    let err = env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::evidence::add(tx, ctx, &bare)).unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage);
    assert!(err.message.contains("the head it read") && err.message.contains("First principles"), "{}", err.message);
    assert_eq!(reviews(&mut env, &w).len(), 1, "only ready_pr's review, from before the switch");

    let failed = EvidenceAdd { ok: false, ..review(&w) };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &failed));
    assert_eq!(reviews(&mut env, &w).len(), 2, "a failed review is recorded as it is");

    // A reviewer's final report without the section: its pass is refused at the run's end, with the reason.
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    let reviewer = subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");
    let report = format!("No findings.\n\nReview verdict: pass\nReviewed: app#560@{FULL}\n");
    let done = env.as_(&session("s1"), |tx, ctx| ops::review_report::record(tx, ctx, &reviewer, &report));
    assert!(done.ids.is_empty(), "nothing recorded: {done:?}");
    assert!(done.refused.len() == 1 && done.refused[0].to_string().contains("First principles"), "{done:?}");
    assert_eq!(reviews(&mut env, &w).len(), 2);
}

/// A long reviewer report is kept whole, so a "First principles" section at its end still counts.
#[test]
fn a_long_review_keeps_its_first_principles_section() {
    let mut env = Env::new("merge-review-whole");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    env.advance(1);
    let findings = "A finding the builder settled without a test, read and judged here. ".repeat(150);
    let principles = "## First principles\nThe retry wrapper is habit but right here: GitHub drops calls under load. \
                      The change settled for polling where a webhook exists; noted as a follow-up.";
    let report = format!("Review verdict: pass\nReviewed: app#560@{FULL}\n\n{findings}\n\n{principles}\n");
    assert!(report.chars().count() > 10_000, "longer than any cut");

    let reviewer = subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");
    let done = env.as_(&session("s1"), |tx, ctx| ops::review_report::record(tx, ctx, &reviewer, &report));
    assert!(done.refused.is_empty() && done.ids.len() == 1, "{done:?}");
    let body = &reviews(&mut env, &w)[0].body_md;
    assert!(body.ends_with(principles), "the whole report is kept");
    let c = check_as(&mut env, &human(), PR);
    assert!(c.ok, "its First principles section counts: {:?}", c.ready.map(|r| r.missing));
}

/// When the merge gate refuses, it says everything that holds the merge at once: why the caller may never merge it,
/// and each check that isn't met, with every way the review falls short.
#[test]
fn a_refused_merge_says_everything_missing_at_once() {
    let mut env = Env::new("merge-everything-at-once");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull::default());
    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    env.advance(1);
    let builder = subagent_run(&mut env, &w, RunKind::Builder, "builder-1");
    let by_builder = Caller { run_id: Some(builder.id.clone()), ..session("s1") };
    let failed = EvidenceAdd { ok: false, ..review(&w) };
    env.as_(&by_builder, |tx, ctx| ops::evidence::add(tx, ctx, &failed));

    let agent = check_as(&mut env, &session("s1"), PR);
    assert!(agent.refused.as_deref().is_some_and(|r| r.contains("the owner merges")), "{agent:?}");
    let missing = agent.ready.as_ref().expect("readiness beside the refusal").missing.join("\n");
    assert!(
        missing.contains("failed")
            && missing.contains("recorded by its builder")
            && missing.contains("First principles"),
        "every way the review falls short: {missing}"
    );
    let text = loom::cli::core::gate::closed_by(&agent);
    assert!(text.contains("Not yours to merge") && text.contains("recorded by its builder"), "{text}");
}

/// A full 40-character head, for review reports.
const FULL: &str = "1234567abcdef0123456789abcdef0123456789a";

/// A subagent run of `kind` in session s1 on `work`.
fn subagent_run(env: &mut Env, work: &str, kind: RunKind, agent: &str) -> Run {
    let mut input = common::start(work);
    (input.kind, input.agent_id, input.enforce) = (kind, Some(agent.into()), false);
    let who = Caller { actor_id: Some(format!("agent:{agent}")), ..session("s1") };
    env.as_(&who, |tx, ctx| ops::run::start(tx, ctx, &input)).unwrap()
}

/// The review evidence on `work`, oldest first.
fn reviews(env: &mut Env, work: &str) -> Vec<Evidence> {
    let all = env.db_read(|r| r.evidence(work));
    all.into_iter().filter(|e| e.kind == EvidenceKind::Review).collect()
}

/// Each verdict in a reviewer's report is recorded for its own PR at its head; a builder's report records nothing.
#[test]
fn a_reviewers_final_report_is_its_review_evidence() {
    let mut env = Env::new("merge-review-report");
    env.start_session("s1");
    let (w, w2) = (env.work("Invoices"), env.work("Receipts"));
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    sync(&mut env, &w2, Pull { url: OTHER, head: FULL, ..Pull::default() });
    assert!(!check_as(&mut env, &human(), PR).ok, "no review yet");
    let report = format!(
        "Round 1.\n\n> Review verdict: pass\n> Reviewed: app#561@{FULL}\n\nReview verdict: fail\nReviewed: \
         app#561@{FULL}\n\nReview verdict: pass\nReviewed: app#560@{FULL}\n"
    );
    let record = |env: &mut Env, run: &Run, report: &str| {
        env.as_(&session("s1"), |tx, ctx| ops::review_report::record(tx, ctx, run, report)).ids.len()
    };
    let builder = subagent_run(&mut env, &w, RunKind::Builder, "builder-1");
    assert_eq!(record(&mut env, &builder, &report), 0, "a builder's report is never a review");

    let reviewer = subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");
    assert_eq!(record(&mut env, &reviewer, &report), 2, "one evidence per PR");
    let (on560, on561) = (reviews(&mut env, &w), reviews(&mut env, &w2));
    assert_eq!(
        on560.iter().map(|e| (e.ok, e.run_id.as_deref())).collect::<Vec<_>>(),
        [(true, Some(reviewer.id.as_str()))]
    );
    assert_eq!(on561.iter().map(|e| e.ok).collect::<Vec<_>>(), [false], "the quoted pass never counts");
    assert_eq!(record(&mut env, &reviewer, &report), 0, "the same report is recorded once");
    assert!(check_as(&mut env, &human(), PR).ok, "the pass on #560 passes its review");
    assert!(!check_as(&mut env, &human(), OTHER).ok, "the fail on #561 holds it");

    let stale = format!("Review verdict: pass\nReviewed: app#561@{}\n", "f".repeat(40));
    assert_eq!(record(&mut env, &reviewer, &stale), 0, "a sha that is not the head records nothing");
}

/// An assistant line of a transcript: a hand-back of `report`.
fn handback_line(report: &str) -> serde_json::Value {
    let call = json!({"type": "tool_use", "name": "SubagentHandback", "input": {"message": report}});
    json!({"type": "assistant", "message": {"role": "assistant", "content": [call]}})
}

/// An assistant line of a transcript: plain text.
fn text_line(text: &str) -> serde_json::Value {
    json!({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
}

/// Ends subagent `agent` of session s1 through the real SubagentStop hook, its transcript ending in a hand-back.
fn subagent_stop(env: &Env, agent: &str, report: &str) {
    subagent_stop_with(env, agent, &[handback_line(report)]);
}

/// Ends subagent `agent` of session s1 through the real SubagentStop hook, its transcript these lines.
fn subagent_stop_with(env: &Env, agent: &str, lines: &[serde_json::Value]) {
    let transcript = env.dir.join(format!("{agent}.jsonl"));
    std::fs::write(&transcript, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let input = json!({"session_id": "s1", "agent_id": agent, "hook_event_name": "SubagentStop",
                       "agent_transcript_path": transcript});
    let out = hook(env, "subagent-stop", &input);
    assert!(out.status.success(), "the hook ran: {}", String::from_utf8_lossy(&out.stderr));
}

/// Subagent `agent` of session s1 hands back `report`: the real PreToolUse hook's answer.
fn pre_handback(env: &Env, agent: &str, report: &str) -> serde_json::Value {
    let input = json!({"session_id": "s1", "agent_id": agent, "hook_event_name": "PreToolUse", "cwd": "/tmp",
                       "tool_name": "SubagentHandback", "tool_input": {"message": report}});
    let out = hook(env, "pre-handback", &input);
    assert!(out.status.success(), "the hook ran: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null)
}

/// Runs `loom hook <name>` on this env's database with `input` on stdin.
fn hook(env: &Env, name: &str, input: &serde_json::Value) -> std::process::Output {
    let config = env.dir.join("loom.toml");
    std::fs::write(&config, include_str!("../fixtures/test-loom.toml")).unwrap();
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["hook", name])
        .env("LOOM_DB", env.dir.join("loom.db"))
        .env("LOOM_CONFIG", &config)
        .env("LOOM_NOW", env.now().to_string())
        .env_remove("LOOM_SESSION")
        .env_remove("LOOM_AGENT")
        .env_remove("LOOM_RUN")
        .env_remove("LOOM_ACTOR")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDECODE")
        .envs(stand_in::envs(&env.dir))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    child.wait_with_output().unwrap()
}

/// The text of every room message sent so far.
fn room_texts(env: &mut Env) -> Vec<String> {
    let q = EventQuery { kinds: vec!["msg.sent".into()], ..Default::default() };
    env.db_read(|r| r.events(&q)).iter().map(|e| e.data["text"].as_str().unwrap_or_default().to_string()).collect()
}

/// With the first-principles rule on, a reviewer's report with a FAIL on one PR and an unanswered PASS on another
/// keeps the FAIL; the PASS is not recorded, and its session hears why in one notice.
#[test]
fn the_subagent_stop_hook_keeps_a_fail_beside_a_refused_pass() {
    let mut env = Env::new("merge-review-hook-refused");
    env.start_session("s1");
    let (w, w2) = (env.work("Invoices"), env.work("Receipts"));
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    sync(&mut env, &w2, Pull { url: OTHER, head: FULL, ..Pull::default() });
    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    env.advance(1);
    subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");
    let report =
        format!("Review verdict: fail\nReviewed: app#561@{FULL}\n\nReview verdict: pass\nReviewed: app#560@{FULL}\n");
    subagent_stop(&env, "reviewer-1", &report);
    assert_eq!(reviews(&mut env, &w2).iter().map(|e| e.ok).collect::<Vec<_>>(), [false], "the FAIL is kept");
    assert!(reviews(&mut env, &w).is_empty(), "the unanswered PASS is not recorded");
    let notices: Vec<String> = room_texts(&mut env).into_iter().filter(|t| t.contains("not recorded")).collect();
    assert!(notices.len() == 1 && notices[0].contains("app#560") && !notices[0].contains("app#561"), "{notices:?}");
}

/// A reviewer's hand-back with an unanswered PASS is refused before delivery, naming what it lacks, once per report;
/// a FAIL is never refused. Its corrected plain-text answer, written after the refused hand-back, is what is recorded.
#[test]
fn an_incomplete_pass_is_refused_before_its_hand_back_is_delivered() {
    let mut env = Env::new("merge-review-handback");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    env.advance(1);
    subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");

    let fail = format!("Review verdict: fail\nReviewed: app#560@{FULL}\n");
    assert_eq!(pre_handback(&env, "reviewer-1", &fail), serde_json::Value::Null, "a FAIL is never refused");
    let pass = format!("No findings.\n\nReview verdict: pass\nReviewed: app#560@{FULL}\n");
    let out = pre_handback(&env, "reviewer-1", &pass);
    let why = out["hookSpecificOutput"]["permissionDecisionReason"].as_str().unwrap_or_default().to_string();
    assert_eq!(out["hookSpecificOutput"]["permissionDecision"], "deny", "{out}");
    assert!(why.contains("NOT delivered") && why.contains("app#560") && why.contains("First principles"), "{why}");
    assert_eq!(pre_handback(&env, "reviewer-1", &pass), serde_json::Value::Null, "the same report goes through");

    let corrected = format!(
        "{pass}\n## First principles\nThe retry wrapper is habit but right here: GitHub drops calls under load. The \
         change settled for polling where a webhook exists; noted as a follow-up.\n"
    );
    subagent_stop_with(&env, "reviewer-1", &[handback_line(&pass), text_line(&corrected)]);
    let found = reviews(&mut env, &w);
    assert!(found.len() == 1 && found[0].ok && found[0].body_md.contains("First principles"), "{found:?}");
}

/// The SubagentStop hook records a reviewer's verdict; a builder's records nothing, and a reviewer that pushed the
/// branch is no independent review.
#[test]
fn the_subagent_stop_hook_records_a_reviewers_verdict() {
    let mut env = Env::new("merge-review-hook");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    let report = format!("No blockers.\n\nReview verdict: pass\nReviewed: app#560@{FULL}\n");

    subagent_run(&mut env, &w, RunKind::Builder, "builder-1");
    subagent_stop(&env, "builder-1", &report);
    assert!(reviews(&mut env, &w).is_empty(), "a builder's report is never a review");

    let reviewer = subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");
    subagent_stop(&env, "reviewer-1", &report);
    let found = reviews(&mut env, &w);
    assert_eq!(found.iter().map(|e| e.run_id.as_deref()).collect::<Vec<_>>(), [Some(reviewer.id.as_str())]);
    assert!(check_as(&mut env, &human(), PR).ok, "the reviewer's verdict passes the review");

    let branch = format!("{}-invoices-560", w.to_lowercase());
    let pusher = Caller { run_id: Some(reviewer.id.clone()), ..session("s1") };
    let wid = w.clone();
    env.emit(&pusher, Source::Hook, |ctx| ctx.event("git.push").subject(branch).work(Some(&wid)));
    let c = check_as(&mut env, &human(), PR);
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("recorded by its builder")), "it pushed");
}

/// The gate says CI was cancelled, not failed, when every failed check was cancelled.
#[test]
fn a_cancelled_run_reads_as_cancelled_at_the_gate() {
    let mut env = Env::new("merge-cancelled");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { rollup: "FAILURE", cancelled: &["deploy"], ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    let missing = check_as(&mut env, &human(), PR).ready.unwrap().missing.join("\n");
    assert!(missing.contains("CI was cancelled on 1234567: deploy; re-run it"), "{missing}");
    sync(&mut env, &w, Pull { rollup: "FAILURE", cancelled: &["deploy"], failed: &["test"], ..Pull::default() });
    let missing = check_as(&mut env, &human(), PR).ready.unwrap().missing.join("\n");
    assert!(missing.contains("checks failed on 1234567: test, deploy"), "{missing}");
}

/// A reopen, or a draft marked ready, starts the PR's workflows again on the same head: its green CI waits out the
/// settle window from then, as for a new head.
#[test]
fn a_reopened_pr_waits_out_the_settle_again() {
    let mut env = Env::new("merge-reopened");
    env.start_session("s1");
    let w = env.work("Invoices");
    let held = |env: &mut Env| env.db_read(|r| r.pr(PR)).unwrap().detail.ci_hold;
    sync(&mut env, &w, Pull::default());
    assert_eq!(held(&mut env), None, "opened long ago");
    // Each sync runs a minute on: reopened ten seconds before it.
    let reopened = env.now().plus(std::time::Duration::from_secs(50)).to_string();
    sync(&mut env, &w, Pull { restarted: &reopened, ..Pull::default() });
    let hold = held(&mut env).unwrap_or_default();
    assert!(hold.contains("restarted moments ago"), "{hold}");
    let missing = check_as(&mut env, &human(), PR).ready.unwrap().missing.join("\n");
    assert!(missing.contains("restarted moments ago"), "{missing}");
    sync(&mut env, &w, Pull { restarted: &reopened, ..Pull::default() });
    assert_eq!(held(&mut env), None, "past the settle");
}

/// A pushed head with no checks yet is dated at the sync that saw it, and the gate says its checks haven't started.
#[test]
fn a_pushed_head_with_no_checks_yet_waits_for_them_to_start() {
    let mut env = Env::new("merge-head-seen");
    env.start_session("s1");
    let w = env.work("Invoices");
    let seen = |env: &mut Env| env.db_read(|r| r.pr(PR)).unwrap().detail.head_seen_at;
    sync(&mut env, &w, Pull::default());
    assert_eq!(seen(&mut env), None, "the first sight of a PR dates nothing");
    sync(&mut env, &w, Pull { head: "89abcdef0123", rollup: "", ..Pull::default() });
    let first = env.now();
    assert_eq!(seen(&mut env), Some(first));
    let missing = check_as(&mut env, &human(), PR).ready.unwrap().missing.join("\n");
    assert!(missing.contains("checks haven't started on this head yet"), "{missing}");
    env.advance(1);
    sync(&mut env, &w, Pull { head: "89abcdef0123", rollup: "", ..Pull::default() });
    assert_eq!(seen(&mut env), Some(first), "kept while the head stays");
    let missing = check_as(&mut env, &human(), PR).ready.unwrap().missing.join("\n");
    assert!(missing.contains("no checks ran on 89abcde"), "past the settle: {missing}");
}

/// Test repos `acme/repo-01` to `acme/repo-NN`.
fn repos(n: usize) -> Vec<String> {
    (1..=n).map(|n| format!("acme/repo-{n:02}")).collect()
}

/// GitHub's id for a test repo `acme/repo-N`.
fn repo_n_id(full: &str) -> loom::error::Result<i64> {
    Ok(1000 + full.strip_prefix("acme/repo-").and_then(|n| n.parse::<i64>().ok()).expect("a test repo"))
}

fn agent_repos(env: &mut Env) -> String {
    let cfg = env.cfg.clone();
    env.db_read(|r| ops::settings::get(r, &cfg, ops::merge::AGENT_REPOS))
}

/// Twenty repos are given one `add` at a time, each confirmed by the owner's proof of words naming only that repo.
#[test]
fn twenty_repos_are_given_one_at_a_time() {
    let mut env = Env::new("merge-setting-add-twenty");
    env.start_session("s1");
    let key = ops::merge::AGENT_REPOS;
    for (i, repo) in repos(20).iter().enumerate() {
        let c = edit_confirmation(&mut env, key, Edit::Add(repo), repo_n_id).unwrap().expect("a change");
        let want = match i {
            0 => format!("Let agents merge ready PRs in {repo} (you merge the rest)"),
            _ => format!("Let agents also merge ready PRs in {repo} ({} repos in all; you merge the rest)", i + 1),
        };
        assert_eq!(c.words, want);
        let p = confirmed(c.words.clone());
        edit_repo_grant(&mut env, key, &session("s1"), Edit::Add(repo), &c, Some(&p), repo_n_id).unwrap();
    }
    let all: Vec<String> = repos(20).iter().map(|r| format!("{r}@{}", repo_n_id(r).unwrap())).collect();
    assert_eq!(agent_repos(&mut env), all.join(","), "every repo with its GitHub id");
}

/// Twenty repos are given at once, the owner shown each one whole; a later `set` shows only what it changes.
#[test]
fn twenty_repos_are_given_at_once_and_a_later_set_shows_only_the_change() {
    let mut env = Env::new("merge-setting-set-twenty");
    let all = repos(20).join(",");
    let c = grant_confirmation(&mut env, &all, repo_n_id);
    assert_eq!(c.words, format!("Let agents merge ready PRs in {} (you merge the rest)", repos(20).join(", ")));
    set_grant(&mut env, &human(), &all, &c, None, repo_n_id).unwrap();
    assert_eq!(agent_repos(&mut env).split(',').count(), 20);

    let next = format!("{},acme/repo-21", repos(19).join(","));
    let c = grant_confirmation(&mut env, &next, repo_n_id);
    assert_eq!(
        c.words,
        "Let agents also merge ready PRs in acme/repo-21, and stop them in acme/repo-20 (20 repos in all; you merge \
         the rest)"
    );
    set_grant(&mut env, &human(), &next, &c, None, repo_n_id).unwrap();
    let held = agent_repos(&mut env);
    assert!(held.contains("acme/repo-21@1021") && !held.contains("acme/repo-20"), "{held}");

    let many = repos(300).join(",");
    let err = edit_confirmation(&mut env, ops::merge::AGENT_REPOS, Edit::To(Some(&many)), repo_n_id).unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage);
    assert!(err.message.contains("loom setting add"), "too long to read is split into adds: {}", err.message);
}

/// `rm` takes repos back, the owner shown only those; a repo not in the grant is refused.
#[test]
fn a_repo_is_taken_back_with_rm() {
    let mut env = Env::new("merge-setting-rm");
    agents_merge(&mut env, "app,domains");
    let key = ops::merge::AGENT_REPOS;
    let other = edit_confirmation(&mut env, key, Edit::Remove("acme/acme-app@555"), no_github).unwrap_err();
    assert!(other.message.contains("acme/acme-app@555 is not in"), "another repo's id: {}", other.message);
    assert!(edit_confirmation(&mut env, key, Edit::Remove("app@101"), no_github).unwrap().is_some(), "its own id");
    let c = edit_confirmation(&mut env, key, Edit::Remove("domains"), no_github).unwrap().expect("a change");
    assert_eq!(c.words, "Stop agents merging ready PRs in acme/acme-domains (1 repo left; you merge the rest)");
    edit_repo_grant(&mut env, key, &human(), Edit::Remove("domains"), &c, None, no_github).unwrap();
    assert_eq!(agent_repos(&mut env), format!("acme/acme-app@{APP_ID}"));
    let gone = edit_confirmation(&mut env, key, Edit::Remove("domains"), no_github).unwrap_err();
    assert!(gone.message.contains("acme/acme-domains is not in merge.agent_repos"), "{}", gone.message);
    let c = edit_confirmation(&mut env, key, Edit::Remove("app"), no_github).unwrap().expect("a change");
    assert_eq!(c.words, "Merge every ready PR yourself (agents merge none)");
    edit_repo_grant(&mut env, key, &human(), Edit::Remove("app"), &c, None, no_github).unwrap();
    assert_eq!(agent_repos(&mut env), "");
}

/// A change confirmed against one list is refused once the list changed, even when its words read the same.
#[test]
fn an_add_confirmed_against_another_list_is_refused() {
    let mut env = Env::new("merge-setting-add-moved");
    env.start_session("s1");
    agents_merge(&mut env, "app");
    let key = ops::merge::AGENT_REPOS;
    let c = edit_confirmation(&mut env, key, Edit::Add("domains"), no_github).unwrap().expect("a change");
    let want = "Let agents also merge ready PRs in acme/acme-domains (2 repos in all; you merge the rest)";
    assert_eq!(c.words, want);
    let replaced = Pr {
        number: 2,
        synced_at: env.now(),
        ..pr_row("https://github.com/acme/acme-app/pull/2", "acme/acme-app", 999)
    };
    env.advance(1);
    env.as_(&human(), |tx, _| tx.upsert_pr(&replaced));
    let swap = grant_confirmation(&mut env, "app", no_github);
    assert!(swap.words.contains("acme/acme-app (now another GitHub repo by that name)"), "{}", swap.words);
    set_grant(&mut env, &human(), "app", &swap, None, no_github).unwrap();
    assert_eq!(
        edit_confirmation(&mut env, key, Edit::Add("domains"), no_github).unwrap().expect("a change").words,
        want,
        "same words"
    );
    let p = confirmed(c.words.clone());
    let err = edit_repo_grant(&mut env, key, &session("s1"), Edit::Add("domains"), &c, Some(&p), no_github);
    assert_eq!(err.unwrap_err().code, ErrorCode::Refused, "the list it was confirmed against is gone");
    assert_eq!(agent_repos(&mut env), "acme/acme-app@999", "nothing was added");
    let other = confirmed("Let agents merge ready PRs in every repo".into());
    let c = edit_confirmation(&mut env, key, Edit::Add("domains"), no_github).unwrap().expect("a change");
    let err = edit_repo_grant(&mut env, key, &session("s1"), Edit::Add("domains"), &c, Some(&other), no_github);
    assert_eq!(err.unwrap_err().code, ErrorCode::Refused, "a proof of other words");
}

/// A local-proof repo whose name now belongs to another GitHub repo is named so, not as changed checks.
#[test]
fn a_local_proof_repo_under_another_github_id_is_named_so() {
    let mut env = Env::new("merge-local-proof-new-id");
    local_proof_allowed(&mut env, "app");
    let replaced = Pr {
        number: 2,
        synced_at: env.now(),
        ..pr_row("https://github.com/acme/acme-app/pull/2", "acme/acme-app", 999)
    };
    env.advance(1);
    env.as_(&human(), |tx, _| tx.upsert_pr(&replaced));
    let words = repo_grant_confirmation(&mut env, ops::local_proof::LOCAL_PROOF_REPOS, "app", no_github).words;
    assert!(words.contains("of: acme/acme-app (now another GitHub repo by that name): "), "{words}");
}

/// A change that changes nothing never asks the owner and writes nothing: adding a held repo, in any letter case, is
/// refused, and the board saving the grant unchanged leaves it as it is.
#[test]
fn a_change_that_changes_nothing_asks_nobody_and_writes_nothing() {
    let mut env = Env::new("merge-setting-no-change");
    agents_merge(&mut env, "app");
    let key = ops::merge::AGENT_REPOS;
    let q = EventQuery { kinds: vec!["setting.set".into()], ..Default::default() };
    let written = env.db_read(|r| r.events(&q)).len();
    for same in ["app", "ACME/ACME-APP"] {
        assert_eq!(edit_confirmation(&mut env, key, Edit::Add(same), no_github).unwrap(), None, "{same}");
        let c = Confirmation { words: "anything".into(), identity: "anything".into() };
        let err = edit_repo_grant(&mut env, key, &human(), Edit::Add(same), &c, None, no_github).unwrap_err();
        assert!(err.message.contains("nothing to change"), "{same}: {}", err.message);
    }
    let same_case = edit_confirmation(&mut env, key, Edit::To(Some("ACME/ACME-APP")), no_github).unwrap();
    assert_eq!(same_case, None, "a set in other letters is the same repo");
    let board = env.try_as(&human(), Source::Ui, |tx, ctx| ops::settings::set(tx, ctx, key, Some("app"), None));
    assert_eq!(board.unwrap().value, format!("acme/acme-app@{APP_ID}"), "saved unchanged");
    assert_eq!(env.db_read(|r| r.events(&q)).len(), written, "nothing written");
}

/// A PR from a yard branch is never merged, by an agent or the owner: yard work stays on its machine.
#[test]
fn a_yard_branch_is_never_merged() {
    let mut env = Env::new("merge-yard");
    env.start_session("s1");
    let w = env.work("Invoices");
    agents_merge(&mut env, "app");
    ready_pr(&mut env, &w);
    assert!(check_as(&mut env, &session("s1"), PR).ok, "a ready PR merges");
    let mut pr = env.db.read(|r| r.pr(PR)).unwrap().unwrap();
    pr.branch = Some("yard/mika/faster-replay".into());
    env.db.write(|tx| tx.upsert_pr(&pr)).unwrap();
    for who in [session("s1"), human()] {
        let refused = check_as(&mut env, &who, PR).refused.unwrap_or_default();
        assert!(refused.contains("yard branch"), "{refused}");
    }
}

/// With `principles.first_principles` on, a review on the head counts only with its first-principles answer.
#[test]
fn a_review_counts_only_with_a_first_principles_answer_when_the_switch_is_on() {
    let mut env = Env::new("merge-first-principles");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    assert!(check_as(&mut env, &human(), PR).ok, "off: any passing review counts");

    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    let c = check_as(&mut env, &human(), PR);
    let missing = c.ready.as_ref().unwrap().missing.join("\n");
    assert!(!c.ok && missing.contains("First principles"), "{missing}");
    let skip = ops::principles::SKIP_REPOS;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, skip, Some("app"), None));
    assert!(check_as(&mut env, &human(), PR).ok, "a repo skipped by its key is skipped at the gate too");
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, skip, None, None));

    let answered = EvidenceAdd {
        body_md: "No findings.\n## First principles\nThe retry wrapper is habit but right here: GitHub drops calls \
                  under load. The change settled for polling where a webhook exists; noted as a follow-up."
            .into(),
        ..review(&w)
    };
    env.advance(1);
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &answered));
    assert!(check_as(&mut env, &human(), PR).ok, "a review with its answer counts");
}

/// Text after a hand-back replaces it only when it gives a verdict: a FAIL followed by "Done." keeps the FAIL. A report
/// with a FAIL is delivered whole, never refused, and at the run's end its FAIL is recorded while its unanswered PASS
/// gets the notice naming what it lacks.
#[test]
fn a_closing_line_without_a_verdict_never_replaces_the_report() {
    let mut env = Env::new("merge-review-done");
    env.start_session("s1");
    let (w, w2) = (env.work("Invoices"), env.work("Receipts"));
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    sync(&mut env, &w2, Pull { url: OTHER, head: FULL, ..Pull::default() });
    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    env.advance(1);

    subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");
    let fail = format!("Review verdict: fail\nReviewed: app#560@{FULL}\n");
    subagent_stop_with(&env, "reviewer-1", &[handback_line(&fail), text_line("Done.")]);
    assert_eq!(reviews(&mut env, &w).iter().map(|e| e.ok).collect::<Vec<_>>(), [false], "the FAIL is kept");

    subagent_run(&mut env, &w2, RunKind::Reviewer, "reviewer-2");
    let mixed =
        format!("Review verdict: fail\nReviewed: app#561@{FULL}\n\nReview verdict: pass\nReviewed: app#560@{FULL}\n");
    assert_eq!(pre_handback(&env, "reviewer-2", &mixed), serde_json::Value::Null, "a report with a FAIL is delivered");
    subagent_stop_with(&env, "reviewer-2", &[handback_line(&mixed), text_line("Done.")]);
    assert_eq!(reviews(&mut env, &w2).iter().map(|e| e.ok).collect::<Vec<_>>(), [false], "its FAIL is kept");
    assert_eq!(reviews(&mut env, &w).len(), 1, "its unanswered PASS is not recorded");
    let notice = room_texts(&mut env).into_iter().find(|t| t.contains("not recorded")).unwrap_or_default();
    assert!(notice.contains("app#560") && notice.contains("First principles"), "it names the part: {notice}");
}

/// A resumed reviewer repeating the closing lines of a pass loom already recorded is not refused.
#[test]
fn a_repeated_recorded_pass_is_not_refused() {
    let mut env = Env::new("merge-review-repeat");
    env.start_session("s1");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { head: FULL, ..Pull::default() });
    subagent_run(&mut env, &w, RunKind::Reviewer, "reviewer-1");
    let pass = format!("No findings.\n\nReview verdict: pass\nReviewed: app#560@{FULL}\n");
    subagent_stop(&env, "reviewer-1", &pass);
    assert_eq!(reviews(&mut env, &w).len(), 1, "recorded while the rule was off");

    let key = ops::principles::FIRST_PRINCIPLES;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    env.advance(1);
    let lines = format!("Review verdict: pass\nReviewed: app#560@{FULL}\n");
    assert_eq!(pre_handback(&env, "reviewer-1", &lines), serde_json::Value::Null, "already recorded: not refused");
}
