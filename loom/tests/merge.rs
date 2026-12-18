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
use loom::error::ErrorCode;
use loom::gh::node::Response;
use loom::store::{DecisionQuery, EventQuery, Store, Tx};
use serde_json::json;

const PR: &str = "https://github.com/acme/acme-app/pull/560";
const OTHER: &str = "https://github.com/acme/acme-app/pull/561";
const HEAD: &str = "1234567abcd";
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
    /// GitHub lists more checks than the sync read.
    more_checks: bool,
    /// GitHub's node id for the PR; empty: `PR_<number>`.
    pr_id: &'a str,
    opened_at: &'a str,
    state: &'a str,
    author: &'a str,
    /// `main` requires branches to be up to date (None: GitHub didn't say).
    strict: Option<bool>,
}

impl Default for Pull<'_> {
    fn default() -> Self {
        Pull {
            url: PR,
            head: HEAD,
            rollup: "SUCCESS",
            files: &["src/lib/payments/invoice.ts"],
            copied: &[],
            renamed: &[],
            failed: &[],
            running: &[],
            more_checks: false,
            pr_id: "",
            opened_at: "2026-11-03T09:00:00Z",
            state: "OPEN",
            author: "owner-login",
            strict: None,
        }
    }
}

fn sync(env: &mut Env, work: &str, p: Pull) {
    env.advance(1);
    let at = env.now().to_string();
    let number: u32 = p.url.rsplit('/').next().unwrap().parse().unwrap();
    let merged = p.state == "MERGED";
    let rollup = match p.rollup {
        "" => json!(null),
        state => {
            let failed = p.failed.iter().enumerate().map(|(i, name)| {
                json!({"name": name, "status": "COMPLETED", "conclusion": "FAILURE", "detailsUrl": check_link("run", i)})
            });
            let running = p.running.iter().enumerate().map(|(i, name)| {
                json!({"name": name, "status": "IN_PROGRESS", "conclusion": null, "detailsUrl": check_link("live", i)})
            });
            let nodes: Vec<_> = failed.chain(running).collect();
            json!({"state": state, "contexts": {"nodes": nodes, "pageInfo": {"hasNextPage": p.more_checks}}})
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
        "id": pr_id, "baseRefOid": BASE_OID,
        "number": number, "title": "feat: invoices", "url": p.url, "state": p.state, "isDraft": false,
        "createdAt": p.opened_at, "mergedAt": if merged { json!(at) } else { json!(null) },
        "closedAt": if p.state == "OPEN" { json!(null) } else { json!(at) }, "body": "",
        "headRefName": format!("{}-invoices-{number}", work.to_lowercase()), "headRefOid": p.head, "baseRefName": "main",
        "author": {"login": p.author, "__typename": "User"},
        "mergeCommit": if merged { json!({"oid": "m3rg3d0000"}) } else { json!(null) }, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": p.head, "statusCheckRollup": rollup}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": files},
        "baseRef": {"branchProtectionRule": p.strict.map(|s| json!({"requiresStrictStatusChecks": s}))},
        "updatedAt": at, "changedFiles": p.files.len()
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    let mut renames = loom::gh::sync::prefetch(&env.cfg.gh, env.cfg.me.gh_login.as_deref(), &resp, at);
    if !p.renamed.is_empty() {
        renames.remember(p.url, p.head, BASE_OID, p.renamed.iter().map(|(_, old)| old.to_string()).collect());
    }
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, &renames, at, None));
}

/// The link of the `i`th failed (`run`) or running (`live`) check: each check its own run, as GitHub links them.
fn check_link(kind: &str, i: usize) -> String {
    format!("https://ci.example/{kind}/{i}")
}

/// What `who` would ask the owner to confirm to merge the PR at `HEAD` before CI finishes; None while allowed.
fn early_merge(env: &mut Env, who: &Caller) -> Option<ops::merge::EarlyMerge> {
    let (cfg, now, who) = (env.cfg.clone(), env.now(), who.clone());
    env.db.read(|r| ops::merge::early_merge(r, &who.resolve(r, &cfg, now, Source::Cli)?, PR, HEAD)).unwrap()
}

/// `who` allows the merge of the PR at `HEAD` before CI finishes, with the owner's proof `proven` of its words.
fn allow_early(
    env: &mut Env,
    who: &Caller,
    c: Option<&Confirmation>,
    proven: Option<&ops::proven::Proven>,
) -> loom::error::Result<Option<Event>> {
    env.try_as(who, Source::Cli, |tx, ctx| ops::merge::allow_early(tx, ctx, PR, HEAD, c, proven))
}

fn early() -> Pin {
    Pin { head: Some(HEAD.into()), early: true, ..Pin::default() }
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
    let (cfg, key) = (env.cfg.clone(), ops::merge::AGENT_REPOS);
    let ids_after = env.db_read(|r| ops::settings::grant_ids(r, &cfg, key, Some(repos))).complete(ask_github)?;
    let confirmed = ops::settings::Confirmed { confirmation: c, proven, ids_after: &ids_after };
    env.try_as(who, Source::Ui, |tx, ctx| ops::settings::set_confirmed(tx, ctx, key, Some(repos), None, &confirmed))
}

/// What the owner confirms to give agents `repos`, with `ask_github` for a repo loom synced no PR of.
fn grant_confirmation(
    env: &mut Env,
    repos: &str,
    ask_github: impl Fn(&str) -> loom::error::Result<i64>,
) -> Confirmation {
    let (cfg, key) = (env.cfg.clone(), ops::merge::AGENT_REPOS);
    let ids = env.db_read(|r| ops::settings::grant_ids(r, &cfg, key, Some(repos))).complete(ask_github).unwrap();
    ops::settings::confirmation(&cfg, key, Some(repos), &ids).unwrap()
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
    for mode in ["", "*"] {
        agents_merge(&mut env, mode);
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
    let mut by = |repo: &str, id: i64| env.db_read(|r| ops::merge::merger(r, &cfg, &pr(repo, id)));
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
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains("no checks ran on 1234567")));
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
                ops::merge::readiness(r, ctx.cfg, &r.pr(url)?.unwrap(), ops::merge::Merger::Agent, false)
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

/// F1: an agent merges before CI finishes only under the owner's confirmation of loom's words naming the PR, the
/// exact head and each check not green by its link; that session, that PR and that head only, and a check that turns
/// up later needs allowing again. The owner's own asks nothing. --no-ci covers only a PR where no checks ran.
#[test]
fn an_early_merge_names_the_pr_head_and_each_check_it_goes_over() {
    let mut env = Env::new("merge-early");
    env.start_session("s1");
    env.start_session("s2");
    let w = env.work("Invoices");
    let pull = || Pull { rollup: "FAILURE", failed: &["lint"], running: &["build"], ..Pull::default() };
    sync(&mut env, &w, pull());
    evidence(&mut env, &w, HEAD, &[]);
    let agent = check_pinned(&mut env, &session("s1"), PR, &early());
    assert!(!agent.ok && agent.refused.is_some(), "nothing allowed it yet: the owner merges this PR");

    let asked = early_merge(&mut env, &session("s1")).expect("an early merge to confirm");
    let (build, lint) = (format!("build ({})", check_link("live", 0)), format!("lint ({})", check_link("run", 0)));
    assert_eq!(
        asked.confirmation.words,
        format!(
            "Let s1 (session s1) merge acme/acme-app#560 now at 1234567, before '{build}' finishes and over failed '{lint}'"
        )
    );
    let c = &asked.confirmation;
    let relayed = allow_early(&mut env, &session("s1"), Some(c), None);
    assert_eq!(relayed.unwrap_err().code, ErrorCode::Refused, "relayed words never allow it");
    let other = confirmed(format!("{} and more", c.words));
    assert_eq!(allow_early(&mut env, &session("s1"), Some(c), Some(&other)).unwrap_err().code, ErrorCode::Refused);
    let fact = allow_early(&mut env, &session("s1"), Some(c), Some(&confirmed(c.words.clone()))).unwrap().unwrap();
    assert_eq!(fact.actor_id, "owner", "his confirmed act");
    assert!(early_merge(&mut env, &session("s1")).is_none(), "allowed: nothing more to confirm");
    assert!(check_pinned(&mut env, &session("s1"), PR, &early()).ok, "its session merges it early at that head");
    assert!(check_pinned(&mut env, &session("s2"), PR, &early()).refused.is_some(), "no other session");
    assert!(!check_as(&mut env, &session("s1"), PR).ok, "not without --early: CI is not green");

    sync(&mut env, &w, Pull { failed: &["lint", "e2e"], ..pull() });
    let c = check_pinned(&mut env, &session("s1"), PR, &early());
    let named = format!("e2e ({})", check_link("run", 1));
    assert!(!c.ok && c.ready.unwrap().missing.iter().any(|m| m.contains(&named)), "a check it didn't name holds it");
    sync(&mut env, &w, Pull { head: "89abcdef0123", ..pull() });
    let moved = Pin { head: Some("89abcdef0123".into()), early: true, ..Pin::default() };
    assert!(check_pinned(&mut env, &session("s1"), PR, &moved).refused.is_some(), "another head needs his word again");

    sync(&mut env, &w, pull());
    assert!(!check_pinned(&mut env, &human(), PR, &early()).ok, "the owner's own early merge is recorded first");
    allow_early(&mut env, &human(), None, None).unwrap();
    assert!(check_pinned(&mut env, &human(), PR, &early()).ok, "the owner's own asks him nothing");
    let no_ci = Pin { no_ci: true, ..Pin::default() };
    assert!(!check_pinned(&mut env, &human(), PR, &no_ci).ok, "--no-ci never covers checks that ran");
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
    let cfg = env.cfg.clone();
    assert_eq!(env.db_read(|r| ops::merge::merger(r, &cfg, &pr)), ops::merge::Merger::Agent);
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

/// S14: an early merge names only a whole check list, each check by its own link: two failed checks of one name are
/// two checks, and a list GitHub cut short allows nothing.
#[test]
fn an_early_merge_needs_every_check_and_names_each_by_its_link() {
    let mut env = Env::new("merge-ci-identities");
    let w = env.work("Invoices");
    sync(&mut env, &w, Pull { rollup: "FAILURE", failed: &["lint", "lint"], ..Pull::default() });
    evidence(&mut env, &w, HEAD, &[]);
    let words = early_merge(&mut env, &human()).unwrap().confirmation.words;
    let both = format!("'lint ({})', 'lint ({})'", check_link("run", 0), check_link("run", 1));
    assert!(words.ends_with(&format!("over failed {both}")), "{words}");
    sync(&mut env, &w, Pull { rollup: "FAILURE", failed: &["lint"], more_checks: true, ..Pull::default() });
    let cut = env.try_as(&human(), Source::Cli, |tx, ctx| ops::merge::allow_early(tx, ctx, PR, HEAD, None, None));
    assert!(cut.unwrap_err().message.contains("more checks on this head"), "a cut list");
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
