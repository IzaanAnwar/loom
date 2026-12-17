//! Merging without asking: a PR is ready when its checks pass on its head, nobody approves it, and who presses
//! merge is the owner's setting per repo or one PR he hands over in his own words.

mod common;

use common::*;
use loom::cli::app::Caller;
use loom::domain::input::{DecisionAsk, EvidenceAdd, WorkCreate};
use loom::domain::model::*;
use loom::domain::ops;
use loom::domain::ops::merge::{GATES_GONE, LOOK, READY};
use loom::error::ErrorCode;
use loom::gh::node::Response;
use loom::store::{DecisionQuery, EventQuery, Store, Tx};
use serde_json::json;

const PR: &str = "https://github.com/acme/acme-app/pull/560";
const OTHER: &str = "https://github.com/acme/acme-app/pull/561";
const HEAD: &str = "1234567abcd";

/// What one sync reads about a PR: open, by the owner, on a branch naming `work`.
struct Pull<'a> {
    url: &'a str,
    head: &'a str,
    rollup: &'a str,
    files: &'a [&'a str],
    state: &'a str,
    author: &'a str,
}

impl Default for Pull<'_> {
    fn default() -> Self {
        Pull {
            url: PR,
            head: HEAD,
            rollup: "SUCCESS",
            files: &["src/lib/payments/invoice.ts"],
            state: "OPEN",
            author: "owner-login",
        }
    }
}

fn sync(env: &mut Env, work: &str, p: Pull) {
    env.advance(1);
    let at = env.now().to_string();
    let number: u32 = p.url.rsplit('/').next().unwrap().parse().unwrap();
    let merged = p.state == "MERGED";
    let node = json!({
        "repository": {"nameWithOwner": "acme/acme-app"},
        "number": number, "title": "feat: invoices", "url": p.url, "state": p.state, "isDraft": false,
        "createdAt": "2026-11-03T09:00:00Z", "mergedAt": if merged { json!(at) } else { json!(null) },
        "closedAt": if p.state == "OPEN" { json!(null) } else { json!(at) }, "body": "",
        "headRefName": format!("{}-invoices-{number}", work.to_lowercase()), "headRefOid": p.head, "baseRefName": "main",
        "author": {"login": p.author, "__typename": "User"},
        "mergeCommit": if merged { json!({"oid": "m3rg3d0000"}) } else { json!(null) }, "reviewDecision": null,
        "reviews": {"nodes": []},
        "commits": {"nodes": [{"commit": {"oid": p.head, "statusCheckRollup": {"state": p.rollup, "contexts": {"nodes": []}}}}]},
        "reviewRequests": {"nodes": []}, "closingIssuesReferences": {"nodes": []},
        "files": {"nodes": p.files.iter().map(|f| json!({"path": f})).collect::<Vec<_>>()},
        "updatedAt": at, "changedFiles": p.files.len()
    });
    let resp: Response = serde_json::from_value(json!({"data": {"open": {"nodes": [node]}}})).unwrap();
    let at = env.now();
    loom::gh::sync::prefetch(&env.cfg.gh, env.cfg.me.gh_login.as_deref(), &resp, at);
    env.as_(&human(), |tx, ctx| loom::gh::sync::apply(tx, ctx, &resp, at, None));
}

fn evidence(env: &mut Env, work: &str, head: &str, flags: &[&str]) {
    let input = EvidenceAdd {
        work_id: work.into(),
        kind: if flags.is_empty() { EvidenceKind::Review } else { EvidenceKind::Manual },
        proof_n: None,
        revision: Some(head.into()),
        reference: Some(PR.into()),
        body_md: "two reviewers, no findings".into(),
        ok: true,
        flags: flags.iter().map(|f| f.to_string()).collect(),
    };
    env.as_(&session("s1"), |tx, ctx| ops::evidence::add(tx, ctx, &input));
}

fn check_as(env: &mut Env, who: &Caller, url: &str) -> GateCheck {
    let (cfg, now, who, url) = (env.cfg.clone(), env.now(), who.clone(), url.to_string());
    env.db
        .read(|r| {
            let ctx = who.resolve(r, &cfg, now, Source::Cli)?;
            ops::gate::check(r, &ctx, None, Some(&url), GateFor::Merge)
        })
        .unwrap()
}

fn lines(env: &mut Env, what: &str, state: DecisionState) -> Vec<Decision> {
    let q = DecisionQuery { states: vec![state], ..Default::default() };
    env.db.read(|r| r.decisions(&q)).unwrap().into_iter().filter(|d| d.what.starts_with(what)).collect()
}

fn agents_merge(env: &mut Env, repos: &str) {
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::merge::AGENT_REPOS, Some(repos), None));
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
    assert!(!agent.ok && agent.refused.as_deref().is_some_and(|r| r.contains("the owner merges app#560")), "{agent:?}");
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

#[test]
fn a_one_pr_handover_merges_only_that_pr_whatever_comes_after() {
    let mut env = Env::new("merge-handover");
    env.start_session("s1");
    let w = env.work("Invoices");
    ready_pr(&mut env, &w);
    sync(&mut env, &w, Pull { url: OTHER, ..Pull::default() });

    let unrelayed =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::merge::hand_over(tx, ctx, PR, false, "merge it"));
    assert_eq!(unrelayed.unwrap_err().code, ErrorCode::Refused, "an agent's own word hands nothing over");
    env.as_(&session("s1"), |tx, ctx| ops::merge::hand_over(tx, ctx, PR, true, "owner in chat 14:02: merge it"));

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
    let handed =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::merge::hand_over(tx, ctx, PR, true, "owner: merge it"));
    assert_eq!(handed.unwrap_err().code, ErrorCode::Refused);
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
                stage: Some(GateStage::AwaitingReview),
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

    let quiet = ops::decide::How::default();
    let own = env.try_as(&session("s1"), Source::Cli, |tx, ctx| {
        ops::decide::answer_with(tx, ctx, &look.id, "Looks good", &quiet)
    });
    assert_eq!(own.unwrap_err().code, ErrorCode::Refused, "the look is the owner's");
    env.as_(&human(), |tx, ctx| ops::decide::answer(tx, ctx, &look.id, "Looks good"));
    assert!(check_as(&mut env, &session("s1"), PR).ok, "his look passes it once, for any head");
}

#[test]
fn an_agent_changes_who_merges_only_with_the_owners_proof_of_those_words() {
    let mut env = Env::new("merge-setting-proof");
    env.start_session("s1");
    let key = ops::merge::AGENT_REPOS;
    let refused =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| ops::settings::set(tx, ctx, key, Some("app"), None));
    assert_eq!(refused.unwrap_err().code, ErrorCode::Refused);
    assert_eq!(
        ops::proven::setting_prompt(key, "app").as_deref(),
        Some("Let agents merge ready PRs in app (you merge the rest)")
    );
    let other = ops::proven::Proven::by(ops::proven::setting_prompt(key, "*").unwrap(), None, &|_| Ok(())).unwrap();
    let wrong = env
        .try_as(&session("s1"), Source::Cli, |tx, ctx| ops::settings::set_proven(tx, ctx, Some("app"), None, &other));
    assert_eq!(wrong.unwrap_err().code, ErrorCode::Refused, "the proof was for other words");
    let p = ops::proven::Proven::by(ops::proven::setting_prompt(key, "app").unwrap(), None, &|_| Ok(())).unwrap();
    let s = env.as_(&session("s1"), |tx, ctx| ops::settings::set_proven(tx, ctx, Some("app"), None, &p));
    assert_eq!((s.value.as_str(), s.set_by.as_deref()), ("app", Some("owner")));
    let mut cfg = env.cfg.clone();
    cfg.settings.insert(key.into(), "*".into());
    let v = env.db.read(|r| ops::settings::get(r, &cfg, key)).unwrap();
    assert_eq!(v, "app", "a config file never sets it");
}
