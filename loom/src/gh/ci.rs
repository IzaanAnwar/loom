//! The CI verdict on a PR's head: GitHub's checks, its unfinished workflows, the base branch's required checks and a
//! settle window after GitHub first showed the head. Pure: no store access.

use std::time::Duration;

use super::node::{CheckContext, Commit, HeadSuite, PrNode};
use super::snapshot::{pr_checks, pushed_elsewhere};
use crate::clock::Ts;
use crate::domain::model::CiState;

/// GitHub Actions' app: each of its suites is one workflow run, made at the push before its jobs exist.
const ACTIONS_APP: &str = "github-actions";

/// What the sync knows about a head besides GitHub's answer.
#[derive(Clone, Copy, Debug, Default)]
pub struct CiTiming {
    /// How long after the head appeared its CI may count as green (`sync.ci_settle`).
    pub settle: Duration,
    /// When loom first saw this commit as the PR's head; None when it saw no other head before.
    pub head_seen: Option<Ts>,
}

/// The head's CI: the verdict, the checks read, and why it is held beyond its checks.
pub struct Verdict<'a> {
    pub state: CiState,
    pub contexts: Vec<&'a CheckContext>,
    pub hold: Option<String>,
    /// The hold waits on something no running check will deliver: a person, or a check that may never report.
    pub blocked: bool,
}

/// Why a head isn't green yet, and whether waiting alone will clear it.
struct Hold {
    why: String,
    blocked: bool,
}

impl Hold {
    fn running(why: String) -> Hold {
        Hold { why, blocked: false }
    }

    fn blocked(why: String) -> Hold {
        Hold { why, blocked: true }
    }
}

/// CI on `n`'s head at `now`. A failed check, or an Actions workflow that failed before running a job, is red at
/// once. Green needs every shown check passed, no held workflow or required check, and the settle window passed.
/// A merged or closed PR is never held: its checks stand as GitHub shows them.
pub fn verdict<'a>(n: &'a PrNode, commit: Option<&'a Commit>, now: Ts, timing: CiTiming) -> Verdict<'a> {
    let rollup = commit.and_then(|c| c.status_check_rollup.as_ref());
    let (state, contexts) = pr_checks(rollup, &n.head_ref_name);
    if state == CiState::Failure || n.state != "OPEN" {
        return Verdict { state, contexts, hold: None, blocked: false };
    }
    let suites = head_suites(commit, &n.head_ref_name);
    if let Some(why) = broken_workflow(&suites) {
        return Verdict { state: CiState::Failure, contexts, hold: Some(why), blocked: false };
    }
    let more_checks = rollup.is_some_and(|r| r.truncated());
    let hold = unfinished_workflows(&suites)
        .or_else(|| suites_truncated(commit))
        .or_else(|| approval_needed(&suites))
        .or_else(|| (!more_checks).then(|| missing_required(n, &contexts)).flatten())
        .or_else(|| merge_blocked(n))
        .or_else(|| settling(n, state, &suites, &contexts, now, timing));
    match hold {
        Some(h) => Verdict { state: CiState::Pending, contexts, hold: Some(h.why), blocked: h.blocked },
        None => Verdict { state, contexts, hold: None, blocked: false },
    }
}

/// The head's suites, without those of a push of the same commit to another ref.
fn head_suites<'a>(commit: Option<&'a Commit>, head_ref: &str) -> Vec<&'a HeadSuite> {
    let suites = commit.and_then(|c| c.check_suites.as_ref()).into_iter().flat_map(|s| s.iter());
    suites.filter(|s| !pushed_elsewhere(s.branch.as_ref(), s.workflow_run.as_ref(), head_ref)).collect()
}

fn is_actions(s: &HeadSuite) -> bool {
    s.workflow_run.is_some() || s.app.as_ref().is_some_and(|a| a.slug == ACTIONS_APP)
}

fn concluded(s: &HeadSuite, conclusions: &[&str]) -> bool {
    is_actions(s) && s.status == "COMPLETED" && s.conclusion.as_deref().is_some_and(|c| conclusions.contains(&c))
}

/// An Actions workflow that failed without a failing check: a broken workflow file, or one that never started.
fn broken_workflow(suites: &[&HeadSuite]) -> Option<String> {
    let broken = suites.iter().filter(|s| concluded(s, &["FAILURE", "STARTUP_FAILURE", "TIMED_OUT"])).count();
    (broken > 0).then(|| format!("{} failed before running a job: check the workflow file", workflows(broken)))
}

/// Actions workflows not finished yet. Other apps' suites don't count: hosting apps leave one queued on every push.
fn unfinished_workflows(suites: &[&HeadSuite]) -> Option<Hold> {
    let running = suites.iter().filter(|s| is_actions(s) && s.status != "COMPLETED").count();
    (running > 0).then(|| Hold::running(format!("{} on this head not finished", workflows(running))))
}

/// An Actions workflow waiting for someone to approve its run (a first-time contributor's fork PR).
fn approval_needed(suites: &[&HeadSuite]) -> Option<Hold> {
    let waiting = suites.iter().filter(|s| concluded(s, &["ACTION_REQUIRED"])).count();
    (waiting > 0).then(|| Hold::blocked(format!("{} waiting for approval to run", workflows(waiting))))
}

fn workflows(n: usize) -> String {
    match n {
        1 => "1 GitHub Actions workflow".into(),
        n => format!("{n} GitHub Actions workflows"),
    }
}

/// More suites than loom reads: an unread one may still run.
fn suites_truncated(commit: Option<&Commit>) -> Option<Hold> {
    let truncated = commit.and_then(|c| c.check_suites.as_ref()).is_some_and(|s| s.truncated());
    truncated.then(|| Hold::running("the head has more check suites than loom reads".into()))
}

/// The base branch's required checks the head doesn't show yet.
fn missing_required(n: &PrNode, contexts: &[&CheckContext]) -> Option<Hold> {
    let shown = |name: &str| contexts.iter().any(|c| c.name.as_deref().or(c.context.as_deref()) == Some(name));
    let missing: Vec<&str> = required_checks(n).into_iter().filter(|name| !shown(name)).collect();
    (!missing.is_empty()).then(|| Hold::blocked(format!("required checks not reported yet: {}", missing.join(", "))))
}

/// The checks the base branch requires: its protection rule's and its rulesets', each once.
fn required_checks(n: &PrNode) -> Vec<&str> {
    let base = n.base_ref.as_ref();
    let rule = base.and_then(|b| b.branch_protection_rule.as_ref());
    let classic = rule.and_then(|r| r.required_status_check_contexts.as_ref()).into_iter().flatten().flatten();
    let rules = base.and_then(|b| b.rules.as_ref()).into_iter().flat_map(|r| r.iter());
    let rulesets = rules.filter_map(|r| r.parameters.as_ref()?.required_status_checks.as_ref()).flatten();
    let mut out: Vec<&str> = Vec::new();
    for name in classic.map(String::as_str).chain(rulesets.map(|c| c.context.as_str())) {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Where loom can't read every required check (GitHub hides the protection rule from non-admins), GitHub's own
/// merge state stands in: blocked for a reason other than a missing review.
fn merge_blocked(n: &PrNode) -> Option<Hold> {
    let base = n.base_ref.as_ref();
    let rule_read = base.is_some_and(|b| b.branch_protection_rule.is_some());
    let rules_cut = base.and_then(|b| b.rules.as_ref()).is_some_and(|r| r.truncated());
    if rule_read && !rules_cut {
        return None;
    }
    let review_missing = matches!(n.review_decision.as_deref(), Some("REVIEW_REQUIRED" | "CHANGES_REQUESTED"));
    let blocked = n.merge_state_status.as_deref() == Some("BLOCKED") && !review_missing && !n.is_draft;
    let why = "GitHub blocks the merge, and loom can't read this branch's required checks: one may not have reported";
    blocked.then(|| Hold::blocked(why.into()))
}

/// Inside the settle window after the head appeared, a head that reads green or has no checks yet is held.
fn settling(
    n: &PrNode,
    state: CiState,
    suites: &[&HeadSuite],
    contexts: &[&CheckContext],
    now: Ts,
    timing: CiTiming,
) -> Option<Hold> {
    let from = appeared(n, suites, contexts, timing.head_seen).plus(timing.settle);
    match state {
        _ if now >= from => None,
        CiState::Success => Some(Hold::running(format!("this head appeared moments ago; green from {from}"))),
        CiState::None => Some(Hold::running(format!(
            "checks haven't started on this head yet; if none start by {from}, it runs none"
        ))),
        _ => None,
    }
}

/// When the head appeared to the PR's CI: the latest of its first suite or check, the PR's opening (its
/// pull_request workflows start then) and loom's first sight of it as the head (a push back to an older commit).
fn appeared(n: &PrNode, suites: &[&HeadSuite], contexts: &[&CheckContext], head_seen: Option<Ts>) -> Ts {
    let first = first_shown(suites, contexts);
    [first, Some(n.created_at), head_seen].into_iter().flatten().max().unwrap_or(n.created_at)
}

/// The earliest suite or check GitHub shows on the head.
fn first_shown(suites: &[&HeadSuite], contexts: &[&CheckContext]) -> Option<Ts> {
    let checks = contexts.iter().filter_map(|c| c.started_at.or(c.created_at).or(c.completed_at));
    suites.iter().filter_map(|s| s.created_at).chain(checks).min()
}

/// Whether a head that just replaced another needs loom's sighting as its settle anchor: it shows no CI yet, or
/// its CI predates `before`, loom's last read of the old head (a push back to a commit that ran CI earlier).
pub fn needs_sighting(n: &PrNode, before: Ts) -> bool {
    let commit = n.commits.iter().next().map(|c| &c.commit);
    let rollup = commit.and_then(|c| c.status_check_rollup.as_ref());
    let (_, contexts) = pr_checks(rollup, &n.head_ref_name);
    let suites = head_suites(commit, &n.head_ref_name);
    match first_shown(&suites, &contexts) {
        Some(first) => first < before,
        None => rollup.is_none() && suites.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const SETTLE: Duration = Duration::from_secs(60);
    /// Three minutes after the push at 17:37.
    const NOW: &str = "2026-12-22T17:40:00Z";
    const PUSHED: &str = "2026-12-22T17:37:00Z";
    /// The PR opened before the push.
    const OPENED: &str = "2026-12-22T17:00:00Z";

    /// A check run by `app`, started at 17:37:05.
    fn run(name: &str, app: &str, status: &str, conclusion: Option<&str>) -> Value {
        json!({"name": name, "status": status, "conclusion": conclusion, "startedAt": "2026-12-22T17:37:05Z",
            "checkSuite": {"app": {"slug": app}}})
    }

    /// A check suite of `app` on the head, made at `at`; an Actions suite has its workflow run.
    fn suite(app: &str, status: &str, at: &str) -> Value {
        let run = (app == ACTIONS_APP).then(|| json!({"event": "pull_request"}));
        json!({"status": status, "createdAt": at, "app": {"slug": app}, "branch": null, "workflowRun": run})
    }

    fn concluded(app: &str, conclusion: &str) -> Value {
        let mut s = suite(app, "COMPLETED", PUSHED);
        s["conclusion"] = conclusion.into();
        s
    }

    /// PR 37 on head 6e0167e with its rollup, suites and base branch rules.
    fn pr_on(state: Option<&str>, checks: Vec<Value>, suites: Vec<Value>, base: Value) -> Value {
        let rollup =
            state.map(|s| json!({"state": s, "contexts": {"nodes": checks, "pageInfo": {"hasNextPage": false}}}));
        json!({
            "number": 37, "title": "t", "url": "https://github.com/o/r/pull/37", "state": "OPEN", "isDraft": false,
            "createdAt": OPENED, "headRefName": "fix", "headRefOid": "6e0167e", "baseRefName": "main",
            "baseRef": base, "mergeStateStatus": "CLEAN",
            "commits": {"nodes": [{"commit": {"oid": "6e0167e", "statusCheckRollup": rollup,
                "checkSuites": {"nodes": suites, "pageInfo": {"hasNextPage": false}}}}]}
        })
    }

    /// The state, hold and blocked flag at `now`, loom having first seen the head at `seen`.
    fn ci_seen(pr: &Value, now: &str, seen: Option<&str>) -> (CiState, Option<String>, bool) {
        let n: PrNode = serde_json::from_value(pr.clone()).unwrap();
        let commit = n.commits.iter().next().map(|c| &c.commit);
        let timing = CiTiming { settle: SETTLE, head_seen: seen.map(|s| s.parse().unwrap()) };
        let v = verdict(&n, commit, now.parse().unwrap(), timing);
        (v.state, v.hold, v.blocked)
    }

    fn ci_at(pr: &Value, now: &str) -> (CiState, Option<String>, bool) {
        ci_seen(pr, now, None)
    }

    fn green_checks() -> Vec<Value> {
        vec![
            run("dependabot.yml", "dependabot", "COMPLETED", Some("SUCCESS")),
            run("Type check and test", ACTIONS_APP, "COMPLETED", Some("SUCCESS")),
            run("Lint changed files", ACTIONS_APP, "COMPLETED", Some("SUCCESS")),
        ]
    }

    fn done_suites() -> Vec<Value> {
        vec![suite("dependabot", "COMPLETED", PUSHED), concluded(ACTIONS_APP, "SUCCESS")]
    }

    fn green_pr() -> Value {
        pr_on(Some("SUCCESS"), green_checks(), done_suites(), json!(null))
    }

    /// One finished check beside a queued Actions suite is pending, not success.
    #[test]
    fn one_finished_check_beside_a_queued_actions_suite_is_pending() {
        let only = vec![run("dependabot.yml", "dependabot", "COMPLETED", Some("SUCCESS"))];
        for status in ["QUEUED", "REQUESTED", "IN_PROGRESS", "PENDING", "WAITING"] {
            let suites = vec![suite("dependabot", "COMPLETED", PUSHED), suite(ACTIONS_APP, status, PUSHED)];
            let (ci, hold, _) = ci_at(&pr_on(Some("SUCCESS"), only.clone(), suites.clone(), json!(null)), NOW);
            assert_eq!(ci, CiState::Pending, "{status}");
            assert!(hold.as_deref().is_some_and(|h| h.contains("GitHub Actions")), "{status}: {hold:?}");
            let (ci, ..) = ci_at(&pr_on(None, vec![], suites, json!(null)), NOW);
            assert_eq!(ci, CiState::Pending, "{status}: no rollup yet");
        }
    }

    /// A required check the head doesn't show yet blocks it, from a protection rule or a ruleset.
    #[test]
    fn a_required_check_not_reported_is_pending() {
        let lint = vec![run("Lint changed files", ACTIONS_APP, "COMPLETED", Some("SUCCESS"))];
        let classic = json!({"branchProtectionRule": {"requiresStrictStatusChecks": false,
            "requiredStatusCheckContexts": ["Lint changed files", "Type check and test"]}});
        let ruleset = json!({"branchProtectionRule": {}, "rules": {"nodes": [{"parameters": {}},
            {"parameters": {"requiredStatusChecks": [{"context": "Type check and test"}]}}]}});
        for base in [classic, ruleset] {
            let (ci, hold, blocked) = ci_at(&pr_on(Some("SUCCESS"), lint.clone(), done_suites(), base.clone()), NOW);
            assert_eq!((ci, blocked), (CiState::Pending, true), "{base}");
            assert!(hold.as_deref().is_some_and(|h| h.contains("Type check and test")), "{hold:?}");
            let (ci, hold, _) = ci_at(&pr_on(Some("SUCCESS"), green_checks(), done_suites(), base), NOW);
            assert_eq!((ci, hold), (CiState::Success, None), "every required check reported and passed");
        }
    }

    /// Where the protection rule is unreadable, GitHub blocking the merge for a reason other than review holds it.
    #[test]
    fn a_merge_github_blocks_holds_ci_where_required_checks_are_unreadable() {
        let mut pr = green_pr();
        pr["mergeStateStatus"] = "BLOCKED".into();
        let (ci, hold, blocked) = ci_at(&pr, NOW);
        assert_eq!((ci, blocked), (CiState::Pending, true));
        assert!(hold.as_deref().is_some_and(|h| h.contains("can't read this branch's required checks")), "{hold:?}");
        pr["reviewDecision"] = "REVIEW_REQUIRED".into();
        assert_eq!(ci_at(&pr, NOW).0, CiState::Success, "blocked on its review, not its checks");
        pr["reviewDecision"] = Value::Null;
        pr["baseRef"] = json!({"branchProtectionRule": {"requiredStatusCheckContexts": []}});
        assert_eq!(ci_at(&pr, NOW).0, CiState::Success, "a readable rule names every required check");
        pr["baseRef"]["rules"] = json!({"nodes": [], "pageInfo": {"hasNextPage": true}});
        assert_eq!(ci_at(&pr, NOW).0, CiState::Pending, "rules past the first page are unknown");
    }

    /// A green head inside the settle window is pending; past it, it is green.
    #[test]
    fn a_head_pushed_inside_the_settle_window_is_pending() {
        let (ci, hold, blocked) = ci_at(&green_pr(), "2026-12-22T17:37:40Z");
        assert_eq!((ci, blocked), (CiState::Pending, false));
        assert!(hold.as_deref().is_some_and(|h| h.contains("17:38:00")), "says when it may count: {hold:?}");
        assert_eq!(ci_at(&green_pr(), "2026-12-22T17:38:00Z").0, CiState::Success);
    }

    /// A PR opened after its push run finished waits the settle window for its own pull_request workflows.
    #[test]
    fn a_pr_opened_after_the_settle_waits_for_its_pull_request_workflows() {
        let mut pr = green_pr();
        pr["createdAt"] = "2026-12-22T17:39:58Z".into();
        assert_eq!(ci_at(&pr, NOW).0, CiState::Pending);
        assert_eq!(ci_at(&pr, "2026-12-22T17:40:58Z").0, CiState::Success);
    }

    /// A head loom just saw replace another (a push back to an older commit) waits the window from that sight.
    #[test]
    fn a_head_loom_just_saw_waits_the_settle_from_that_sight() {
        assert_eq!(ci_seen(&green_pr(), NOW, Some("2026-12-22T17:39:30Z")).0, CiState::Pending);
        assert_eq!(ci_seen(&green_pr(), NOW, Some("2026-12-22T17:38:30Z")).0, CiState::Success);
    }

    /// A new head needs loom's sighting as its anchor only when its CI predates the old head's last read, or is none.
    #[test]
    fn a_head_with_older_ci_or_none_is_dated_by_loom() {
        let n = |pr: Value| -> PrNode { serde_json::from_value(pr).unwrap() };
        let before = |at: &str| at.parse().unwrap();
        assert!(needs_sighting(&n(green_pr()), before("2026-12-22T17:39:00Z")), "a push back to 17:37's commit");
        assert!(!needs_sighting(&n(green_pr()), before("2026-12-22T17:36:00Z")), "a fresh push dates itself");
        assert!(needs_sighting(&n(pr_on(None, vec![], vec![], json!(null))), before(PUSHED)), "no CI yet");
    }

    /// A head with no checks yet says they haven't started, not that the repo runs none.
    #[test]
    fn a_head_with_no_checks_yet_is_pending_until_the_settle() {
        let mut pr = pr_on(None, vec![], vec![], json!(null));
        pr["createdAt"] = "2026-12-22T17:39:30Z".into();
        let (ci, hold, _) = ci_at(&pr, NOW);
        assert_eq!(ci, CiState::Pending);
        assert!(hold.as_deref().is_some_and(|h| h.contains("haven't started")), "{hold:?}");
        assert_eq!(ci_at(&pr, "2026-12-22T17:41:00Z").0, CiState::None);
    }

    /// Completed suites and green checks are success; idle app suites and other refs' suites don't count.
    #[test]
    fn every_suite_completed_and_green_is_success() {
        let mut suites = done_suites();
        suites.push(suite("netlify", "QUEUED", PUSHED));
        suites.push(concluded(ACTIONS_APP, "CANCELLED"));
        let mut deploy = suite(ACTIONS_APP, "IN_PROGRESS", PUSHED);
        deploy["workflowRun"] = json!({"event": "push"});
        deploy["branch"] = json!({"name": "v1.2.3"});
        suites.push(deploy);
        let (ci, hold, _) = ci_at(&pr_on(Some("SUCCESS"), green_checks(), suites, json!(null)), NOW);
        assert_eq!((ci, hold), (CiState::Success, None));
    }

    /// An Actions workflow that failed before running a job is red; one waiting for approval is blocked.
    #[test]
    fn a_workflow_that_never_ran_a_job_is_not_green() {
        for conclusion in ["FAILURE", "STARTUP_FAILURE"] {
            let mut suites = done_suites();
            suites.push(concluded(ACTIONS_APP, conclusion));
            let (ci, hold, _) = ci_at(&pr_on(Some("SUCCESS"), green_checks(), suites, json!(null)), NOW);
            assert_eq!(ci, CiState::Failure, "{conclusion}");
            assert!(hold.as_deref().is_some_and(|h| h.contains("before running a job")), "{hold:?}");
        }
        let mut suites = done_suites();
        suites.push(concluded(ACTIONS_APP, "ACTION_REQUIRED"));
        let (ci, hold, blocked) = ci_at(&pr_on(Some("SUCCESS"), green_checks(), suites, json!(null)), NOW);
        assert_eq!((ci, blocked), (CiState::Pending, true));
        assert!(hold.as_deref().is_some_and(|h| h.contains("approval")), "{hold:?}");
    }

    /// More suites than loom reads is no complete read.
    #[test]
    fn suites_past_the_first_page_hold_the_head() {
        let mut pr = green_pr();
        pr["commits"]["nodes"][0]["commit"]["checkSuites"]["pageInfo"]["hasNextPage"] = true.into();
        let (ci, hold, _) = ci_at(&pr, NOW);
        assert_eq!(ci, CiState::Pending);
        assert!(hold.as_deref().is_some_and(|h| h.contains("more check suites")), "{hold:?}");
    }

    /// A merged or closed PR is never held by unfinished workflows or the settle window.
    #[test]
    fn a_merged_or_closed_pr_is_never_held() {
        let mut suites = done_suites();
        suites.push(suite(ACTIONS_APP, "QUEUED", PUSHED));
        for state in ["MERGED", "CLOSED"] {
            let mut pr = pr_on(Some("SUCCESS"), green_checks(), suites.clone(), json!(null));
            pr["state"] = state.into();
            pr["createdAt"] = NOW.into();
            assert_eq!(ci_at(&pr, NOW), (CiState::Success, None, false), "{state}");
        }
    }

    /// A failed check is red at once, even with suites running or inside the settle window.
    #[test]
    fn a_failure_anywhere_is_red() {
        let mut checks = green_checks();
        checks[1] = run("Type check and test", ACTIONS_APP, "COMPLETED", Some("FAILURE"));
        let mut suites = done_suites();
        suites.push(suite(ACTIONS_APP, "IN_PROGRESS", PUSHED));
        let required = json!({"branchProtectionRule": {"requiredStatusCheckContexts": ["Type check and test", "e2e"]}});
        let pr = pr_on(Some("FAILURE"), checks, suites, required);
        assert_eq!(ci_at(&pr, NOW).0, CiState::Failure);
        assert_eq!(ci_at(&pr, "2026-12-22T17:37:10Z").0, CiState::Failure, "inside the settle");
    }
}
