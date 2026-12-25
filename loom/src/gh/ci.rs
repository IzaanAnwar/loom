//! The CI verdict on a PR's head: GitHub's checks, its unfinished workflows, the base branch's required checks and a
//! settle window after GitHub first showed the head. Pure: no store access.

use std::time::Duration;

use super::node::{CheckContext, Commit, HeadSuite, PrNode};
use super::snapshot::{NewestRuns, pr_checks, pushed_elsewhere};
use crate::clock::Ts;
use crate::domain::model::CiState;

/// GitHub Actions' app: each of its suites is one workflow run, made at the push before its jobs exist.
const ACTIONS_APP: &str = "github-actions";

/// What loom knows about a head besides the PR's own GraphQL answer.
#[derive(Clone, Copy, Debug, Default)]
pub struct CiFacts<'a> {
    /// How long after the head appeared its CI may count as green (`sync.ci_settle`).
    pub settle: Duration,
    /// When loom first saw this commit as the PR's head; None when it saw no other head before.
    pub head_seen: Option<Ts>,
    /// The base branch's required checks as GitHub's REST API names them, where GraphQL shows no protection rule;
    /// None when they weren't read.
    pub required: Option<RestChecks<'a>>,
}

/// A base branch's required checks as REST named them, and when loom read them.
#[derive(Clone, Copy, Debug)]
pub struct RestChecks<'a> {
    pub names: &'a [String],
    pub read_at: Ts,
}

/// The head's CI: the verdict, the checks read, and why it is held beyond its checks.
pub struct Verdict<'a> {
    pub state: CiState,
    pub contexts: Vec<&'a CheckContext>,
    pub hold: Option<String>,
    /// The hold waits on something no running check will deliver: a person, or a check that may never report.
    pub blocked: bool,
    /// The blocked hold may end when a slow check reports, so waiting again can help.
    pub slow_check: bool,
}

/// Why a head isn't green yet, whether waiting alone will clear it, and whether a check still to report may.
struct Hold {
    why: String,
    blocked: bool,
    slow_check: bool,
}

impl Hold {
    fn running(why: String) -> Hold {
        Hold { why, blocked: false, slow_check: false }
    }

    fn blocked(why: String) -> Hold {
        Hold { why, blocked: true, slow_check: false }
    }

    fn slow_check(why: String) -> Hold {
        Hold { why, blocked: true, slow_check: true }
    }
}

/// CI on `n`'s head at `now`. A failed check, or an Actions workflow that failed before running a job, is red at
/// once. Green needs every shown check passed, no held workflow or required check, and the settle window passed.
/// A merged or closed PR is never held: its checks stand as GitHub shows them.
pub fn verdict<'a>(n: &'a PrNode, commit: Option<&'a Commit>, now: Ts, facts: CiFacts) -> Verdict<'a> {
    let rollup = commit.and_then(|c| c.status_check_rollup.as_ref());
    let (state, contexts, suites) = on_head(commit, &n.head_ref_name);
    if state == CiState::Failure || n.state != "OPEN" {
        return Verdict { state, contexts, hold: None, blocked: false, slow_check: false };
    }
    if let Some(why) = broken_workflow(&suites) {
        return Verdict { state: CiState::Failure, contexts, hold: Some(why), blocked: false, slow_check: false };
    }
    let more_checks = rollup.is_some_and(|r| r.truncated());
    let started = started_on_github(n, &suites, &contexts);
    let appeared = facts.head_seen.map_or(started, |seen| seen.max(started));
    let current = facts.required.filter(|r| r.read_at >= list_due(&contexts, started, appeared));
    // Only a head with dated checks waits for a read: the sync makes it then, as `green_since` dates the head alike.
    let outdated = facts.required.is_some() && current.is_none() && last_finished(&contexts).is_some();
    let names = facts.required.map(|r| r.names);
    let hold = unfinished_workflows(&suites)
        .or_else(|| suites_truncated(commit))
        .or_else(|| approval_needed(&suites))
        .or_else(|| (!more_checks).then(|| missing_required(n, &contexts, names)).flatten())
        .or_else(|| list_outdated(n, state, outdated))
        .or_else(|| merge_blocked(n, current.is_some()))
        .or_else(|| settling(state, appeared, now, facts.settle));
    match hold {
        Some(h) => Verdict {
            state: CiState::Pending,
            contexts,
            hold: Some(h.why),
            blocked: h.blocked,
            slow_check: h.slow_check,
        },
        None => Verdict { state, contexts, hold: None, blocked: false, slow_check: false },
    }
}

/// The head's checks, their state and its suites, without those of a push of the same commit to another ref or of a
/// run a newer run of the same workflow replaced.
fn on_head<'a>(commit: Option<&'a Commit>, head_ref: &str) -> (CiState, Vec<&'a CheckContext>, Vec<&'a HeadSuite>) {
    let newest = NewestRuns::of(commit, head_ref);
    let (state, contexts) = pr_checks(commit.and_then(|c| c.status_check_rollup.as_ref()), head_ref, &newest);
    let suites = commit.and_then(|c| c.check_suites.as_ref()).into_iter().flat_map(|s| s.iter());
    let suites = suites
        .filter(|s| !pushed_elsewhere(s.branch.as_ref(), s.workflow_run.as_ref(), head_ref))
        .filter(|s| !newest.replaced_suite(s.branch.as_ref(), s.workflow_run.as_ref()))
        .collect();
    (state, contexts, suites)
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

/// More suites than loom reads: no wait will tell they all finished, so the head is held until someone looks.
fn suites_truncated(commit: Option<&Commit>) -> Option<Hold> {
    let truncated = commit.and_then(|c| c.check_suites.as_ref()).is_some_and(|s| s.truncated());
    truncated.then(|| Hold::blocked("more than 50 check suites on this head; loom can't tell they all finished".into()))
}

/// The base branch's required checks the head doesn't show yet.
fn missing_required(n: &PrNode, contexts: &[&CheckContext], rest: Option<&[String]>) -> Option<Hold> {
    let shown = |name: &str| contexts.iter().any(|c| c.name.as_deref().or(c.context.as_deref()) == Some(name));
    let missing: Vec<&str> = required_checks(n, rest).into_iter().filter(|name| !shown(name)).collect();
    (!missing.is_empty()).then(|| Hold::slow_check(format!("required checks not reported yet: {}", missing.join(", "))))
}

/// The checks the base branch requires: its protection rule's (from GraphQL, else REST) and its rulesets', each once.
fn required_checks<'a>(n: &'a PrNode, rest: Option<&'a [String]>) -> Vec<&'a str> {
    let base = n.base_ref.as_ref();
    let rule = base.and_then(|b| b.branch_protection_rule.as_ref());
    let classic = rule.and_then(|r| r.required_status_check_contexts.as_ref()).into_iter().flatten().flatten();
    let rules = base.and_then(|b| b.rules.as_ref()).into_iter().flat_map(|r| r.iter());
    let rulesets = rules.filter_map(|r| r.parameters.as_ref()?.required_status_checks.as_ref()).flatten();
    let mut out: Vec<&str> = Vec::new();
    let rest = rest.into_iter().flatten().map(String::as_str);
    for name in classic.map(String::as_str).chain(rest).chain(rulesets.map(|c| c.context.as_str())) {
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// A head that reads green on a REST list of required checks read before its checks were done: the sync reads the
/// list again before it counts as green.
fn list_outdated(n: &PrNode, state: CiState, outdated: bool) -> Option<Hold> {
    let rule_shown = n.base_ref.as_ref().is_some_and(|b| b.branch_protection_rule.is_some());
    let why = "this branch's required checks were read before this head's checks finished; loom reads them again";
    (outdated && !rule_shown && state == CiState::Success).then(|| Hold::running(why.into()))
}

/// Where loom can't tell every required check, GitHub's own merge state stands in: blocked for a reason other than
/// a missing review. Loom can tell them when GraphQL shows the protection rule, or REST named its checks once the
/// head's checks were done (`rest_current`), and the rulesets fit in the first page.
fn merge_blocked(n: &PrNode, rest_current: bool) -> Option<Hold> {
    let base = n.base_ref.as_ref();
    let rule_known = base.is_some_and(|b| b.branch_protection_rule.is_some()) || rest_current;
    let rules_cut = base.and_then(|b| b.rules.as_ref()).is_some_and(|r| r.truncated());
    if (rule_known && !rules_cut) || !github_blocks(n) {
        return None;
    }
    let why = "GitHub blocks the merge (a required check, review, conversations or signatures), and loom can't read \
               this branch's required checks";
    Some(Hold::slow_check(why.into()))
}

/// GitHub blocks the PR's merge for a reason other than a missing review, and not as a draft.
fn github_blocks(n: &PrNode) -> bool {
    let review_missing = matches!(n.review_decision.as_deref(), Some("REVIEW_REQUIRED" | "CHANGES_REQUESTED"));
    n.merge_state_status.as_deref() == Some("BLOCKED") && !review_missing && !n.is_draft
}

/// Inside the settle window after the head `appeared`, a head that reads green or has no checks yet is held.
fn settling(state: CiState, appeared: Ts, now: Ts, settle: Duration) -> Option<Hold> {
    let from = appeared.plus(settle);
    match state {
        _ if now >= from => None,
        CiState::Success => {
            Some(Hold::running(format!("this head appeared or its workflows restarted moments ago; green from {from}")))
        }
        CiState::None => Some(Hold::running(format!(
            "checks haven't started on this head yet; if none start by {from}, it runs none"
        ))),
        _ => None,
    }
}

/// When GitHub shows the head's CI starting: the latest of its first suite or check, the PR's opening (its
/// pull_request workflows start then) and the last event that started them again. The settle window runs from this
/// or from loom's first sight of the head (a push back to an older commit), whichever is later.
fn started_on_github(n: &PrNode, suites: &[&HeadSuite], contexts: &[&CheckContext]) -> Ts {
    let first = first_shown(suites, contexts);
    [first, Some(n.created_at), restarted(n)].into_iter().flatten().max().unwrap_or(n.created_at)
}

/// When the head's checks were last done, for a head whose checks read green; read from the PR alone.
pub fn green_since(n: &PrNode) -> Option<Ts> {
    let commit = n.commits.iter().next().map(|c| &c.commit);
    let (state, contexts, suites) = on_head(commit, &n.head_ref_name);
    let started = started_on_github(n, &suites, &contexts);
    (state == CiState::Success).then(|| list_due(&contexts, started, started))
}

/// When a REST list of required checks must have been read by to count for a head: once its checks were done, or,
/// with no dated check, once the head `appeared`; a check required after the read would go unseen.
fn list_due(contexts: &[&CheckContext], started: Ts, appeared: Ts) -> Ts {
    last_finished(contexts).map_or(appeared, |t| t.max(started))
}

/// When the last of the head's checks finished, as far as GitHub dates them.
fn last_finished(contexts: &[&CheckContext]) -> Option<Ts> {
    contexts.iter().filter_map(|c| c.completed_at.or(c.started_at).or(c.created_at)).max()
}

/// When GitHub last started the PR's workflows again on this head: a reopen, a draft marked ready, or a force push
/// to it (a push back to an older commit, whose earlier runs finished long ago).
fn restarted(n: &PrNode) -> Option<Ts> {
    let head = n.head_ref_oid.as_deref();
    let events = n.restarts.iter().flat_map(|r| r.iter());
    let on_head = events.filter(|e| e.after_commit.as_ref().is_none_or(|c| Some(c.oid.as_str()) == head));
    on_head.filter_map(|e| e.created_at).max()
}

/// The earliest suite or check GitHub shows on the head.
fn first_shown(suites: &[&HeadSuite], contexts: &[&CheckContext]) -> Option<Ts> {
    let checks = contexts.iter().filter_map(|c| c.started_at.or(c.created_at).or(c.completed_at));
    suites.iter().filter_map(|s| s.created_at).chain(checks).min()
}

/// Whether a head that just replaced another needs loom's sighting as its settle anchor: it shows no CI of its own
/// yet (another ref's checks don't count), or its CI predates `before`, loom's last read of the old head (a push back
/// to a commit that ran CI earlier).
pub fn needs_sighting(n: &PrNode, before: Ts) -> bool {
    let commit = n.commits.iter().next().map(|c| &c.commit);
    let (_, contexts, suites) = on_head(commit, &n.head_ref_name);
    match first_shown(&suites, &contexts) {
        Some(first) => first < before,
        None => contexts.is_empty() && suites.is_empty(),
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

    /// The state, hold and blocked flag at `now`, given what loom knows besides GitHub's answer.
    fn ci_with(pr: &Value, now: &str, facts: CiFacts) -> (CiState, Option<String>, bool) {
        let n: PrNode = serde_json::from_value(pr.clone()).unwrap();
        let commit = n.commits.iter().next().map(|c| &c.commit);
        let v = verdict(&n, commit, now.parse().unwrap(), facts);
        (v.state, v.hold, v.blocked)
    }

    /// The state, hold and blocked flag at `now`, loom having first seen the head at `seen`.
    fn ci_seen(pr: &Value, now: &str, seen: Option<&str>) -> (CiState, Option<String>, bool) {
        ci_with(pr, now, CiFacts { settle: SETTLE, head_seen: seen.map(|s| s.parse().unwrap()), required: None })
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
        let mut tag = run("deploy", ACTIONS_APP, "COMPLETED", Some("SUCCESS"));
        tag["startedAt"] = "2026-12-22T17:39:50Z".into();
        tag["checkSuite"]["branch"] = json!({"name": "v1.2.3"});
        tag["checkSuite"]["workflowRun"] = json!({"event": "push"});
        let only_another_ref = pr_on(Some("SUCCESS"), vec![tag], vec![], json!(null));
        assert!(needs_sighting(&n(only_another_ref), before(PUSHED)), "a tag's deploy is not this head's CI");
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

    /// Run `id` of workflow 7, started by `event`, on a check run or suite.
    fn of_run(v: Value, id: i64, event: &str) -> Value {
        of_run_on(v, id, event, None)
    }

    /// Run `id` of workflow 7, started by `event` for `branch`, on a check run or suite.
    fn of_run_on(mut v: Value, id: i64, event: &str, branch: Option<&str>) -> Value {
        let run = json!({"event": event, "databaseId": id, "workflow": {"databaseId": 7}});
        let at = if v.get("checkSuite").is_some() { &mut v["checkSuite"] } else { &mut v };
        at["workflowRun"] = run;
        if let Some(b) = branch {
            at["branch"] = json!({"name": b});
        }
        v
    }

    /// A finished Actions check run of run `id`, started by a pull request.
    fn pr_run(name: &str, conclusion: &str, id: i64) -> Value {
        of_run(run(name, ACTIONS_APP, "COMPLETED", Some(conclusion)), id, "pull_request")
    }

    /// A cancelled run, then a green rerun of the same workflow on the same head, is green: the newest run decides,
    /// matched by workflow even where the cancelled job's name kept its `${{ }}`.
    #[test]
    fn a_green_rerun_replaces_a_cancelled_run_on_the_same_head() {
        let cancelled =
            [pr_run("Validate ${{ matrix.environment_name }}", "CANCELLED", 100), pr_run("Tests", "CANCELLED", 100)];
        let rerun = [
            pr_run("Validate staging", "SUCCESS", 101),
            pr_run("Validate prod", "SUCCESS", 101),
            pr_run("Tests", "SUCCESS", 101),
        ];
        let suites = vec![
            of_run(concluded(ACTIONS_APP, "CANCELLED"), 100, "pull_request"),
            of_run(concluded(ACTIONS_APP, "SUCCESS"), 101, "pull_request"),
        ];
        let checks: Vec<Value> = cancelled.iter().chain(&rerun).cloned().collect();
        let (ci, hold, _) = ci_at(&pr_on(Some("FAILURE"), checks, suites.clone(), json!(null)), NOW);
        assert_eq!((ci, hold), (CiState::Success, None));

        let failed_rerun = pr_run("Tests", "FAILURE", 101);
        let checks: Vec<Value> = cancelled.iter().chain([&failed_rerun]).cloned().collect();
        let (ci, ..) = ci_at(&pr_on(Some("FAILURE"), checks, suites.clone(), json!(null)), NOW);
        assert_eq!(ci, CiState::Failure, "the newest run failed");

        let push = of_run(run("Tests", ACTIONS_APP, "COMPLETED", Some("FAILURE")), 99, "push");
        let checks: Vec<Value> = rerun.iter().chain([&push]).cloned().collect();
        let (ci, ..) = ci_at(&pr_on(Some("FAILURE"), checks, suites, json!(null)), NOW);
        assert_eq!(ci, CiState::Failure, "a run of another event is not replaced");
    }

    /// A tag's push run of the same workflow on the same commit is no rerun of the head branch's push: the branch's
    /// failure stands.
    #[test]
    fn a_tag_push_never_replaces_the_branch_push_run() {
        let failed = of_run_on(run("Tests", ACTIONS_APP, "COMPLETED", Some("FAILURE")), 100, "push", Some("fix"));
        let tag = of_run_on(run("Tests", ACTIONS_APP, "COMPLETED", Some("SUCCESS")), 101, "push", Some("v1.0.0"));
        let suites = vec![
            of_run_on(concluded(ACTIONS_APP, "FAILURE"), 100, "push", Some("fix")),
            of_run_on(concluded(ACTIONS_APP, "SUCCESS"), 101, "push", Some("v1.0.0")),
        ];
        let (ci, ..) = ci_at(&pr_on(Some("FAILURE"), vec![failed, tag], suites, json!(null)), NOW);
        assert_eq!(ci, CiState::Failure);
    }

    /// A newer run whose jobs skipped, or that never made them, hides no failure of the run before it.
    #[test]
    fn a_newer_run_that_skipped_its_jobs_keeps_the_older_failure() {
        let failed = pr_run("Tests", "FAILURE", 100);
        let skipped = [pr_run("Tests", "SKIPPED", 101), pr_run("Label check", "SUCCESS", 101)];
        let suites = vec![
            of_run(concluded(ACTIONS_APP, "FAILURE"), 100, "pull_request"),
            of_run(concluded(ACTIONS_APP, "SUCCESS"), 101, "pull_request"),
        ];
        let checks: Vec<Value> = [failed].iter().chain(&skipped).cloned().collect();
        let (ci, ..) = ci_at(&pr_on(Some("FAILURE"), checks, suites, json!(null)), NOW);
        assert_eq!(ci, CiState::Failure);
    }

    /// More suites than loom reads is no complete read, and no wait would see it end: a blocked hold.
    #[test]
    fn suites_past_the_first_page_hold_the_head() {
        let mut pr = green_pr();
        pr["commits"]["nodes"][0]["commit"]["checkSuites"]["pageInfo"]["hasNextPage"] = true.into();
        let (ci, hold, blocked) = ci_at(&pr, NOW);
        assert_eq!((ci, blocked), (CiState::Pending, true));
        assert!(hold.as_deref().is_some_and(|h| h.contains("more than 50 check suites")), "{hold:?}");
    }

    /// A required check GraphQL hides from the viewer, named by REST, holds the head until it reports.
    #[test]
    fn a_required_check_read_over_rest_is_waited_for() {
        let required = ["e2e".to_string()];
        let facts = CiFacts { settle: SETTLE, head_seen: None, required: Some(rest(&required, NOW)) };
        let mut pr = green_pr();
        pr["reviewDecision"] = "REVIEW_REQUIRED".into();
        let (ci, hold, blocked) = ci_with(&pr, NOW, facts);
        assert_eq!((ci, blocked), (CiState::Pending, true), "review pending hides nothing now");
        assert!(hold.as_deref().is_some_and(|h| h.contains("required checks not reported yet: e2e")), "{hold:?}");
        let mut checks = green_checks();
        checks.push(run("e2e", ACTIONS_APP, "COMPLETED", Some("SUCCESS")));
        let reported = pr_on(Some("SUCCESS"), checks, done_suites(), json!(null));
        assert_eq!(ci_with(&reported, NOW, facts), (CiState::Success, None, false));
    }

    /// REST's list of required checks, read at `at`.
    fn rest<'a>(names: &'a [String], at: &str) -> RestChecks<'a> {
        RestChecks { names, read_at: at.parse().unwrap() }
    }

    /// GitHub's merge block stands in only where loom can't tell the required checks: none read, or read before the
    /// head's CI started, when a check required since would go unseen. Its hold doesn't blame a check alone.
    #[test]
    fn the_merge_block_stands_in_only_where_required_checks_are_unknown() {
        let mut pr = green_pr();
        pr["mergeStateStatus"] = "BLOCKED".into();
        pr["reviewDecision"] = "APPROVED".into();
        let (ci, hold, blocked) = ci_at(&pr, NOW);
        assert_eq!((ci, blocked), (CiState::Pending, true), "no rule shown and none read");
        assert!(hold.as_deref().is_some_and(|h| h.contains("conversations or signatures")), "{hold:?}");
        let none: [String; 0] = [];
        let after = CiFacts { settle: SETTLE, head_seen: None, required: Some(rest(&none, "2026-12-22T17:38:00Z")) };
        assert_eq!(ci_with(&pr, NOW, after).0, CiState::Success, "REST named the checks after they finished");
    }

    /// A list read before the head's last check finished may miss a check required since, whether GitHub blocks
    /// the PR or not (a draft, a PR awaiting review): the head waits for the read the same sync makes.
    #[test]
    fn a_list_read_before_the_heads_checks_finished_is_read_again() {
        let none: [String; 0] = [];
        let read = |at: &str| CiFacts { settle: SETTLE, head_seen: None, required: Some(rest(&none, at)) };
        let mut late = run("e2e", ACTIONS_APP, "COMPLETED", Some("SUCCESS"));
        late["completedAt"] = "2026-12-22T17:39:00Z".into();
        let mut checks = green_checks();
        checks.push(late);
        let mut pr = pr_on(Some("SUCCESS"), checks, done_suites(), json!(null));
        pr["mergeStateStatus"] = "BLOCKED".into();
        pr["reviewDecision"] = "APPROVED".into();
        let (ci, hold, blocked) = ci_with(&pr, NOW, read("2026-12-22T17:38:00Z"));
        assert_eq!((ci, blocked), (CiState::Pending, false), "read while e2e still ran");
        assert!(hold.as_deref().is_some_and(|h| h.contains("loom reads them again")), "{hold:?}");
        assert_eq!(ci_with(&pr, NOW, read("2026-12-22T17:39:30Z")).0, CiState::Success, "read once it finished");
        for (field, value) in [("reviewDecision", json!("REVIEW_REQUIRED")), ("isDraft", json!(true))] {
            let mut open = green_pr();
            open[field] = value;
            assert_eq!(ci_with(&open, NOW, read("2026-12-22T17:30:00Z")).0, CiState::Pending, "{field}");
            assert_eq!(ci_with(&open, NOW, read("2026-12-22T17:38:00Z")).0, CiState::Success, "{field}");
        }
    }

    /// A head waits for a read only when the sync would make it: `green_since` dates a head the same way, so a head
    /// whose checks carry no time is never held for a read no sync makes.
    #[test]
    fn a_head_waits_for_a_read_only_when_the_sync_makes_one() {
        let none: [String; 0] = [];
        let undated = vec![json!({"name": "build", "status": "COMPLETED", "conclusion": "SUCCESS"})];
        let pr = pr_on(Some("SUCCESS"), undated, vec![], json!(null));
        let read = "2026-12-22T17:20:00Z";
        let seen = Some("2026-12-22T17:39:00Z".parse().unwrap());
        let facts = CiFacts { settle: SETTLE, head_seen: seen, required: Some(rest(&none, read)) };
        let n: PrNode = serde_json::from_value(pr.clone()).unwrap();
        let rereads = green_since(&n).is_some_and(|green| read.parse::<Ts>().unwrap() < green);
        let (_, hold, _) = ci_with(&pr, "2026-12-22T17:45:00Z", facts);
        let waits = hold.as_deref().is_some_and(|h| h.contains("loom reads them again"));
        assert_eq!(waits, rereads, "the hold and the sync agree: {hold:?}");
    }

    /// A head with no checks yet counts a list only if read since loom saw the head, not since the PR opened.
    #[test]
    fn a_head_with_no_checks_counts_a_list_read_since_it_appeared() {
        let none: [String; 0] = [];
        let mut pr = pr_on(None, vec![], vec![], json!(null));
        pr["mergeStateStatus"] = "BLOCKED".into();
        pr["reviewDecision"] = "APPROVED".into();
        let seen = Some("2026-12-22T17:39:00Z".parse().unwrap());
        let read = |at: &str| CiFacts { settle: SETTLE, head_seen: seen, required: Some(rest(&none, at)) };
        let (ci, hold, _) = ci_with(&pr, "2026-12-22T17:45:00Z", read("2026-12-22T17:20:00Z"));
        assert_eq!(ci, CiState::Pending, "read after the PR opened, before this head");
        assert!(hold.as_deref().is_some_and(|h| h.contains("GitHub blocks the merge")), "{hold:?}");
        assert_eq!(ci_with(&pr, "2026-12-22T17:45:00Z", read("2026-12-22T17:40:00Z")), (CiState::None, None, false));
    }

    /// A hold a slow check may still end says so; one waiting on a person doesn't.
    #[test]
    fn only_holds_a_check_may_end_ask_to_wait_again() {
        let slow = |pr: &Value| {
            let n: PrNode = serde_json::from_value(pr.clone()).unwrap();
            let commit = n.commits.iter().next().map(|c| &c.commit);
            let facts = CiFacts { settle: SETTLE, ..CiFacts::default() };
            let v = verdict(&n, commit, NOW.parse().unwrap(), facts);
            (v.blocked, v.slow_check)
        };
        let required = json!({"branchProtectionRule": {"requiredStatusCheckContexts": ["e2e"]}});
        assert_eq!(slow(&pr_on(Some("SUCCESS"), green_checks(), done_suites(), required)), (true, true));
        let mut blocked = green_pr();
        blocked["mergeStateStatus"] = "BLOCKED".into();
        blocked["reviewDecision"] = "APPROVED".into();
        assert_eq!(slow(&blocked), (true, true), "GitHub's merge block may be a required check still to report");
        let mut approval = done_suites();
        approval.push(concluded(ACTIONS_APP, "ACTION_REQUIRED"));
        assert_eq!(slow(&pr_on(Some("SUCCESS"), green_checks(), approval, json!(null))), (true, false));
    }

    /// A reopen, a draft marked ready, or a force push back to this head starts its workflows again: the settle
    /// window runs from it. A force push to another commit says nothing of this head.
    #[test]
    fn a_reopen_ready_or_push_back_restarts_the_settle() {
        for event in [
            json!({"createdAt": "2026-12-22T17:39:30Z"}),
            json!({"createdAt": "2026-12-22T17:39:30Z", "afterCommit": {"oid": "6e0167e"}}),
        ] {
            let mut pr = green_pr();
            pr["restarts"] = json!({"nodes": [event]});
            assert_eq!(ci_at(&pr, NOW).0, CiState::Pending, "{event}");
            assert_eq!(ci_at(&pr, "2026-12-22T17:40:30Z").0, CiState::Success, "{event}");
        }
        let mut pr = green_pr();
        pr["restarts"] = json!({"nodes": [{"createdAt": "2026-12-22T17:39:30Z", "afterCommit": {"oid": "1111111"}}]});
        assert_eq!(ci_at(&pr, NOW).0, CiState::Success);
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
