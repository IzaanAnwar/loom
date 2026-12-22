//! A GraphQL PR node as loom's `pr` row plus the facts its events carry. Pure: no store access.

use std::time::Duration;

use serde_json::{Value, json};

use super::node::{CheckBranch, CheckContext, CheckWorkflowRun, Commit, HeadSuite, PrNode};
use crate::clock::Ts;
use crate::domain::model::*;
use crate::domain::ops::local_proof::NOT_STARTED;

/// The setting for how long after GitHub first showed a head its CI may count as green.
pub const CI_SETTLE_KEY: &str = "sync.ci_settle";

/// What one PR looks like now, before it is compared with the stored row.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub pr: Pr,
    pub own: bool,
    pub closed_at: Option<Ts>,
    pub reviews: Vec<Review>,
    /// "Review round N" headings in the body.
    pub body_rounds: u32,
    pub failed_checks: Vec<String>,
    /// The head's last commits, oldest first.
    pub commits: Vec<SeenCommit>,
    /// The checks on the head once they all finished.
    pub ci_run: Option<CiRun>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SeenCommit {
    pub sha: String,
    pub message: String,
    /// The GitHub login, when the commit's email maps to a user.
    pub login: Option<String>,
    pub name: Option<String>,
    pub at: Option<Ts>,
}

/// The finished checks on one head: what `pr.ci` records, once per head and result.
#[derive(Clone, Debug, PartialEq)]
pub struct CiRun {
    pub head: String,
    pub ok: bool,
    pub total: u32,
    pub passed: u32,
    /// Names of the checks that didn't pass.
    pub failed: Vec<String>,
    /// Every check's name and whether it passed, for the E2E count.
    pub checks: Vec<(String, bool)>,
    /// When the last check finished.
    pub at: Option<Ts>,
}

/// A submitted GitHub review by someone other than the author.
#[derive(Clone, Debug, PartialEq)]
pub struct Review {
    pub id: String,
    pub state: PrReview,
    pub at: Ts,
}

pub struct Who<'a> {
    /// Every login of the owner: `self.gh_login` and `self.aliases`.
    pub self_logins: &'a [String],
    pub author_id: Option<String>,
    pub work_id: Option<String>,
    /// A PR last active before this is stale.
    pub stale_before: Option<Ts>,
}

/// `settle`: how long after GitHub first showed the head its CI may count as green (`sync.ci_settle`).
pub fn snapshot(repo: &str, n: &PrNode, who: Who, now: Ts, settle: Duration) -> Snapshot {
    let login = n.author.as_ref().map(|a| a.login.clone());
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let own = login.as_deref().is_some_and(|a| who.self_logins.iter().any(|s| same(a, s)));
    let state = match n.state.as_str() {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ if n.is_draft => PrState::Draft,
        _ => PrState::Open,
    };
    let reviews: Vec<Review> = n
        .reviews
        .iter()
        .filter(|r| r.author.as_ref().map(|a| a.login.as_str()) != login.as_deref())
        .filter_map(|r| Some(Review { id: r.id.clone(), state: review_state(&r.state)?, at: r.submitted_at? }))
        .collect();
    let requested: Vec<String> = n
        .review_requests
        .iter()
        .filter_map(|r| r.requested_reviewer.as_ref())
        .filter_map(|r| r.login.clone().or_else(|| r.slug.clone().map(|s| format!("team:{s}"))))
        .collect();
    let body_rounds = review_rounds_in(n.body.as_deref().unwrap_or_default());
    let decided = reviews.iter().filter(|r| matches!(r.state, PrReview::Approved | PrReview::ChangesRequested)).count();
    let review = match n.review_decision.as_deref() {
        Some("APPROVED") => PrReview::Approved,
        Some("CHANGES_REQUESTED") => PrReview::ChangesRequested,
        _ if !requested.is_empty() || n.review_decision.as_deref() == Some("REVIEW_REQUIRED") => PrReview::Requested,
        _ if !reviews.is_empty() => PrReview::Commented,
        _ => PrReview::None,
    };
    let commit = n.commits.iter().next().map(|c| &c.commit);
    let rollup = commit.and_then(|c| c.status_check_rollup.as_ref());
    let Verdict { state: ci, contexts, hold: ci_hold } = ci_verdict(n, commit, now, settle);
    let checks: Vec<Value> = contexts.iter().map(|c| check_json(c)).collect();
    let failed_checks = contexts
        .iter()
        .filter(|c| check_state(c) == CiState::Failure)
        .filter_map(|c| c.name.clone().or_else(|| c.context.clone()))
        .collect();
    let stale = matches!((n.updated_at, who.stale_before), (Some(u), Some(b)) if u < b);
    let awaiting = awaiting(state, own, &requested, who.self_logins, stale);
    let mut latest: Vec<ReviewBy> = Vec::new();
    for r in n.reviews.iter() {
        let Some(by) = r.author.as_ref().map(|a| a.login.clone()) else { continue };
        if Some(by.as_str()) == login.as_deref() {
            continue;
        }
        let (Some(at), Some(state)) = (r.submitted_at, review_state(&r.state)) else { continue };
        match latest.iter_mut().find(|x| x.login == by) {
            None => latest.push(ReviewBy { login: by, state, at }),
            Some(x) => {
                // As on GitHub, a later comment doesn't undo an approval or a change request.
                let comment_after_verdict = state == PrReview::Commented && x.state != PrReview::Commented;
                if at >= x.at && !comment_after_verdict {
                    *x = ReviewBy { login: by, state, at };
                }
            }
        }
    }
    let lower = |s: &Option<String>| s.as_deref().map(str::to_ascii_lowercase);
    let files: Vec<String> = n.files.as_ref().map(|f| f.iter().map(|p| p.path.clone()).collect()).unwrap_or_default();
    let detail = PrDetail {
        reviews: latest,
        requested: requested.clone(),
        mergeable: lower(&n.mergeable),
        merge_state: lower(&n.merge_state_status),
        updated_at: n.updated_at,
        closed_at: n.closed_at,
        issues: n
            .closing_issues_references
            .iter()
            .map(|i| super::issue_ref(&i.repository.name_with_owner, i.number))
            .collect(),
        author_login: login.clone(),
        files,
        changed_files: n.changed_files,
        previous_files: Vec::new(),
        renamed: super::renames::has_rename(n),
        repo_id: None,
        node_id: n.id.clone(),
        base_strict: n
            .base_ref
            .as_ref()
            .map(|b| b.branch_protection_rule.as_ref().is_some_and(|r| r.requires_strict_status_checks)),
        commits: n.recent.as_ref().map(|h| h.total_count),
        named: Vec::new(),
        head_tree: commit.and_then(|c| c.tree.as_ref()).map(|t| t.oid.clone()),
        more_checks: rollup.is_some_and(|r| r.contexts.page_info.as_ref().is_some_and(|p| p.has_next_page)),
        ci_hold,
        unrelated_check_urls: rollup
            .into_iter()
            .flat_map(|r| r.contexts.checks.iter())
            .filter(|check| unrelated_push(check, &n.head_ref_name))
            .filter_map(|check| check.details_url.clone())
            .collect(),
    };
    let pr = Pr {
        also_work: Vec::new(),
        url: n.url.clone(),
        repo: repo.to_string(),
        number: n.number,
        author_id: who.author_id,
        branch: Some(n.head_ref_name.clone()),
        base: n.base_ref_name.clone(),
        work_id: who.work_id,
        title: Some(n.title.clone()),
        state,
        review,
        awaiting,
        review_rounds: body_rounds.max(decided as u32),
        ci,
        checks: Value::Array(checks),
        head_sha: n.head_ref_oid.clone().or_else(|| commit.map(|c| c.oid.clone())),
        merge_sha: n.merge_commit.as_ref().map(|m| m.oid.clone()),
        opened_at: Some(n.created_at),
        merged_at: n.merged_at,
        synced_at: now,
        detail,
    };
    let commits = n
        .recent
        .iter()
        .flat_map(|h| h.nodes.iter().flatten())
        .map(|c| SeenCommit {
            sha: c.commit.oid.clone(),
            message: c.commit.message_headline.clone(),
            login: c.commit.author.as_ref().and_then(|a| a.user.as_ref()).map(|u| u.login.clone()),
            name: c.commit.author.as_ref().and_then(|a| a.name.clone()),
            at: c.commit.committed_date,
        })
        .collect();
    let ci_run = match (&pr.head_sha, ci) {
        (Some(head), CiState::Success | CiState::Failure) if !contexts.is_empty() => {
            let checks: Vec<(String, bool)> = contexts
                .iter()
                .map(|c| {
                    let name = c.name.clone().or_else(|| c.context.clone()).unwrap_or_default();
                    let ok = matches!(c.conclusion.as_deref(), Some("SUCCESS" | "NEUTRAL" | "SKIPPED"))
                        || c.state.as_deref() == Some("SUCCESS");
                    (name, ok)
                })
                .collect();
            Some(CiRun {
                head: head.clone(),
                ok: ci == CiState::Success,
                total: checks.len() as u32,
                passed: checks.iter().filter(|(_, ok)| *ok).count() as u32,
                failed: checks.iter().filter(|(_, ok)| !*ok).map(|(n, _)| n.clone()).collect(),
                checks,
                at: contexts.iter().filter_map(|c| c.completed_at.or(c.created_at)).max(),
            })
        }
        _ => None,
    };
    Snapshot { pr, own, closed_at: n.closed_at, reviews, body_rounds, failed_checks, commits, ci_run }
}

/// GitHub's commit rollup can include deployment runs on a tag or branch other than the PR's head ref.
fn pr_checks<'a>(rollup: Option<&'a super::node::Rollup>, head_ref: &str) -> (CiState, Vec<&'a CheckContext>) {
    let Some(rollup) = rollup else { return (CiState::None, Vec::new()) };
    let contexts: Vec<_> = rollup.contexts.checks.iter().filter(|check| !unrelated_push(check, head_ref)).collect();
    let state = match rollup.state.as_str() {
        "SUCCESS" => CiState::Success,
        "FAILURE" | "ERROR" => CiState::Failure,
        _ => CiState::Pending,
    };
    if contexts.len() == rollup.contexts.checks.iter().count()
        || rollup.contexts.page_info.as_ref().is_some_and(|page| page.has_next_page)
    {
        return (state, contexts);
    }
    let filtered_state = if contexts.is_empty() {
        CiState::None
    } else if contexts.iter().any(|c| matches!(check_state(c), CiState::Failure)) {
        CiState::Failure
    } else if contexts.iter().any(|c| matches!(check_state(c), CiState::Pending)) {
        CiState::Pending
    } else {
        CiState::Success
    };
    (filtered_state, contexts)
}

fn unrelated_push(check: &CheckContext, head_ref: &str) -> bool {
    let suite = check.check_suite.as_ref();
    suite.is_some_and(|s| pushed_elsewhere(s.branch.as_ref(), s.workflow_run.as_ref(), head_ref))
}

/// A suite run by a push to a ref other than the PR's head branch (a tag's deploy).
fn pushed_elsewhere(branch: Option<&CheckBranch>, run: Option<&CheckWorkflowRun>, head_ref: &str) -> bool {
    run.and_then(|r| r.event.as_deref()) == Some("push") && branch.is_some_and(|b| b.name != head_ref)
}

/// GitHub Actions' app: each of its suites is one workflow run, made at the push before its jobs exist.
const ACTIONS_APP: &str = "github-actions";

/// The head's CI: the verdict, the checks read, and what holds back a head whose checks all passed.
struct Verdict<'a> {
    state: CiState,
    contexts: Vec<&'a CheckContext>,
    hold: Option<String>,
}

/// CI on the head at `now`. A failed check is red at once. Green needs every shown check passed, no unfinished
/// Actions workflow, every required check reported, and `settle` since GitHub first showed the head.
fn ci_verdict<'a>(n: &'a PrNode, commit: Option<&'a Commit>, now: Ts, settle: Duration) -> Verdict<'a> {
    let rollup = commit.and_then(|c| c.status_check_rollup.as_ref());
    let (state, contexts) = pr_checks(rollup, &n.head_ref_name);
    if state == CiState::Failure {
        return Verdict { state, contexts, hold: None };
    }
    let suites = head_suites(commit, &n.head_ref_name);
    let more = rollup.is_some_and(|r| r.contexts.page_info.as_ref().is_some_and(|p| p.has_next_page));
    let hold = unfinished_workflows(&suites)
        .or_else(|| (!more).then(|| missing_required(n, &contexts)).flatten())
        .or_else(|| {
            let from = visible_since(&suites, &contexts)?.plus(settle);
            (state == CiState::Success && now < from)
                .then(|| format!("GitHub showed this head moments ago; green from {from}"))
        });
    match hold {
        Some(hold) => Verdict { state: CiState::Pending, contexts, hold: Some(hold) },
        None => Verdict { state, contexts, hold: None },
    }
}

/// The head's suites, without those of a push of the same commit to another ref.
fn head_suites<'a>(commit: Option<&'a Commit>, head_ref: &str) -> Vec<&'a HeadSuite> {
    let suites = commit.and_then(|c| c.check_suites.as_ref()).into_iter().flat_map(|s| s.iter());
    suites.filter(|s| !pushed_elsewhere(s.branch.as_ref(), s.workflow_run.as_ref(), head_ref)).collect()
}

/// Actions workflows not finished yet. Other apps' suites don't count: hosting apps leave one queued on every push.
fn unfinished_workflows(suites: &[&HeadSuite]) -> Option<String> {
    let is_actions = |s: &HeadSuite| s.workflow_run.is_some() || s.app.as_ref().is_some_and(|a| a.slug == ACTIONS_APP);
    let running = suites.iter().filter(|s| is_actions(s) && s.status != "COMPLETED").count();
    match running {
        0 => None,
        1 => Some("GitHub Actions has 1 workflow on this head not finished".into()),
        n => Some(format!("GitHub Actions has {n} workflows on this head not finished")),
    }
}

/// The base branch's required checks the head doesn't show yet.
fn missing_required(n: &PrNode, contexts: &[&CheckContext]) -> Option<String> {
    let shown = |name: &str| contexts.iter().any(|c| c.name.as_deref().or(c.context.as_deref()) == Some(name));
    let missing: Vec<&str> = required_checks(n).into_iter().filter(|name| !shown(name)).collect();
    (!missing.is_empty()).then(|| format!("required checks not reported yet: {}", missing.join(", ")))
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

/// When GitHub first showed the head: its earliest suite (made at the push) or check.
fn visible_since(suites: &[&HeadSuite], contexts: &[&CheckContext]) -> Option<Ts> {
    let checks = contexts.iter().filter_map(|c| c.started_at.or(c.created_at).or(c.completed_at));
    suites.iter().filter_map(|s| s.created_at).chain(checks).min()
}

/// The one verdict on a check: green (success, neutral, skipped), failed (any other conclusion, a failed or errored
/// status), or still running.
fn check_state(check: &CheckContext) -> CiState {
    match (check.state.as_deref(), check.status.as_deref(), check.conclusion.as_deref()) {
        (Some("SUCCESS"), _, _) | (_, Some("COMPLETED"), Some("SUCCESS" | "NEUTRAL" | "SKIPPED")) => CiState::Success,
        (Some("FAILURE" | "ERROR"), _, _) | (_, Some("COMPLETED"), Some(_)) => CiState::Failure,
        _ => CiState::Pending,
    }
}

fn review_state(s: &str) -> Option<PrReview> {
    match s {
        "APPROVED" => Some(PrReview::Approved),
        "CHANGES_REQUESTED" => Some(PrReview::ChangesRequested),
        "COMMENTED" | "DISMISSED" => Some(PrReview::Commented),
        _ => None,
    }
}

/// Who an open PR waits on, for the review limits. The self actor's PRs (the agents write as the owner)
/// wait on the owner unless only others were asked to review; another author's PR waits on the owner when
/// the owner was asked, on the team when anyone else was, and on nobody otherwise. A PR that would wait on the
/// owner but has been idle past `review.stale_days` is `Stale`.
pub fn awaiting(state: PrState, own: bool, requested: &[String], self_logins: &[String], stale: bool) -> PrAwaiting {
    if state != PrState::Open {
        return PrAwaiting::None;
    }
    let is_self = |r: &String| self_logins.iter().any(|s| r.eq_ignore_ascii_case(s));
    let asks_self = requested.iter().any(is_self);
    let asks_others = requested.iter().any(|r| !is_self(r));
    match (own, asks_self, asks_others) {
        (true, false, true) => PrAwaiting::Team,
        (true, _, _) | (false, true, _) if stale => PrAwaiting::Stale,
        (true, _, _) | (false, true, _) => PrAwaiting::Owner,
        (false, false, true) => PrAwaiting::Team,
        (false, false, false) => PrAwaiting::None,
    }
}

/// The highest "Review round N" heading, or the number of such headings when that is larger
/// (the convention of templates/pr.md and pr-metrics.sh).
pub fn review_rounds_in(body: &str) -> u32 {
    let mut count = 0;
    let mut highest = 0;
    for line in body.lines() {
        let t = line.trim_start_matches(|c: char| !c.is_alphanumeric());
        if t.get(..12).is_some_and(|h| h.eq_ignore_ascii_case("review round")) {
            count += 1;
            let n: String = t[12..].trim_start().chars().take_while(char::is_ascii_digit).collect();
            highest = highest.max(n.parse().unwrap_or(0));
        }
    }
    count.max(highest)
}

/// A failed check that was cancelled or superseded rather than failing.
pub fn cancelled(check: &Value) -> bool {
    matches!(check.get("conclusion").and_then(Value::as_str), Some("cancelled" | "stale"))
}

/// The verdict `check_json` stored on a check (`check_state`); a check stored without one is still running.
pub fn stored_state(check: &Value) -> CiState {
    check.get("state").and_then(Value::as_str).and_then(|s| s.parse().ok()).unwrap_or(CiState::Pending)
}

/// GitHub's own note that it refused to start a job (`local_proof::NOT_STARTED`), in its words.
fn not_started(c: &CheckContext) -> Option<String> {
    let notes = c.annotations.as_ref().map(|a| a.nodes.as_slice()).unwrap_or_default();
    notes.iter().filter_map(|a| a.message.as_deref()).find(|m| m.starts_with(NOT_STARTED)).map(str::to_string)
}

fn check_json(c: &CheckContext) -> Value {
    let lower = |s: &Option<String>| s.as_deref().map(str::to_ascii_lowercase);
    match (&c.name, &c.context) {
        (Some(name), _) => json!({
            "name": name,
            "status": lower(&c.status),
            "conclusion": lower(&c.conclusion),
            "started_at": c.started_at,
            "completed_at": c.completed_at,
            "url": c.details_url,
            "state": check_state(c),
            "app": c.check_suite.as_ref().and_then(|s| s.app.as_ref()).map(|a| a.slug.clone()),
            "steps": c.steps.as_ref().map(|s| s.total_count),
            "not_started": not_started(c),
        }),
        (None, ctx) => {
            let state = c.state.as_deref().unwrap_or("PENDING");
            let done = matches!(state, "SUCCESS" | "FAILURE" | "ERROR");
            json!({
                "name": ctx.clone().unwrap_or_default(),
                "status": if done { "completed" } else { "in_progress" },
                "conclusion": if done { Some(state.to_ascii_lowercase()) } else { None },
                "started_at": c.created_at,
                "completed_at": Value::Null,
                "url": c.target_url,
                "state": check_state(c),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One verdict per check, stored with it: every conclusion but success, neutral and skipped is a failure.
    #[test]
    fn every_non_success_conclusion_is_a_failure() {
        let check = |conclusion: &str| -> CheckContext {
            serde_json::from_value(json!({"name": "e2e", "status": "COMPLETED", "conclusion": conclusion})).unwrap()
        };
        for c in ["FAILURE", "CANCELLED", "STALE", "ACTION_REQUIRED", "TIMED_OUT"] {
            assert_eq!(check_state(&check(c)), CiState::Failure, "{c}");
            assert_eq!(check_json(&check(c))["state"], "failure", "{c}");
        }
        assert_eq!(check_state(&check("SKIPPED")), CiState::Success);
        let running: CheckContext = serde_json::from_value(json!({"name": "e2e", "status": "IN_PROGRESS"})).unwrap();
        assert_eq!(check_state(&running), CiState::Pending);
    }

    /// A job GitHub refused to start keeps GitHub's own words for it, whichever of its notes says so; any other note
    /// is no refusal.
    #[test]
    fn a_job_keeps_githubs_refusal_in_its_words() {
        let refusal = "The job was not started because recent account payments have failed.";
        let job = |notes: Value| -> Value {
            let c: CheckContext = serde_json::from_value(json!({"name": "build", "status": "COMPLETED",
                "conclusion": "FAILURE", "steps": {"totalCount": 0}, "annotations": {"nodes": notes},
                "checkSuite": {"app": {"slug": "github-actions"}}}))
            .unwrap();
            check_json(&c)
        };
        let refused = job(json!([{"message": "Queue times may be longer."}, {"message": refusal}]));
        assert_eq!(refused["not_started"], refusal);
        assert_eq!((refused["app"].as_str(), refused["steps"].as_u64()), (Some("github-actions"), Some(0)));
        assert_eq!(job(json!([{"message": "Process completed with exit code 1."}]))["not_started"], Value::Null);
        assert_eq!(job(json!([]))["not_started"], Value::Null);
    }

    #[test]
    fn open_and_merged_prs_keep_their_changed_files() {
        let repos: Value = serde_json::from_str(include_str!("../../fixtures/gh/graphql-repos.json")).unwrap();
        let mut node = repos.pointer("/data/open/nodes/0").unwrap().clone();
        let now: Ts = "2026-11-04T12:00:00Z".parse().unwrap();
        let who = || Who { self_logins: &[], author_id: None, work_id: None, stale_before: None };
        let open = snapshot("r", &serde_json::from_value(node.clone()).unwrap(), who(), now, SETTLE);
        assert_eq!(open.pr.detail.files.len(), 2, "the council reads an open PR's paths (migration numbers)");
        node["state"] = "MERGED".into();
        let merged = snapshot("r", &serde_json::from_value(node).unwrap(), who(), now, SETTLE);
        assert_eq!(merged.pr.detail.files, vec!["internal/dnssec/rollover.go", "migrations/0042_ds.sql"]);
        assert_eq!(merged.pr.detail.changed_files, Some(2));
    }

    const SETTLE: Duration = Duration::from_secs(60);
    /// Three minutes after the push at 17:37.
    const NOW: &str = "2026-12-22T17:40:00Z";

    /// A check run by `app`, started at 17:37:05.
    fn run(name: &str, app: &str, status: &str, conclusion: Option<&str>) -> Value {
        json!({"name": name, "status": status, "conclusion": conclusion, "startedAt": "2026-12-22T17:37:05Z",
            "checkSuite": {"app": {"slug": app}}})
    }

    /// A check suite of `app` on the head, made at `at`; an Actions suite has its workflow run (a PR event).
    fn suite(app: &str, status: &str, at: &str) -> Value {
        let run = (app == "github-actions").then(|| json!({"event": "pull_request"}));
        json!({"status": status, "createdAt": at, "app": {"slug": app}, "branch": null, "workflowRun": run})
    }

    const PUSHED: &str = "2026-12-22T17:37:00Z";

    /// PR 37 on head 6e0167e with its rollup, suites and base branch rules.
    fn pr_on(state: Option<&str>, checks: Vec<Value>, suites: Vec<Value>, base: Value) -> PrNode {
        let rollup =
            state.map(|s| json!({"state": s, "contexts": {"nodes": checks, "pageInfo": {"hasNextPage": false}}}));
        serde_json::from_value(json!({
            "number": 37, "title": "t", "url": "https://github.com/o/r/pull/37", "state": "OPEN", "isDraft": false,
            "createdAt": "2026-12-22T17:00:00Z", "headRefName": "fix", "headRefOid": "6e0167e", "baseRefName": "main",
            "baseRef": base,
            "commits": {"nodes": [{"commit": {"oid": "6e0167e", "statusCheckRollup": rollup,
                "checkSuites": {"nodes": suites}}}]}
        }))
        .unwrap()
    }

    /// The CI state, hold and finished run a sync at `now` records for `node`.
    fn ci_at(node: &PrNode, now: &str) -> (CiState, Option<String>, bool) {
        let who = Who { self_logins: &[], author_id: None, work_id: None, stale_before: None };
        let s = snapshot("o/r", node, who, now.parse().unwrap(), SETTLE);
        (s.pr.ci, s.pr.detail.ci_hold.clone(), s.ci_run.is_some())
    }

    fn green_checks() -> Vec<Value> {
        vec![
            run("dependabot.yml", "dependabot", "COMPLETED", Some("SUCCESS")),
            run("Type check and test", "github-actions", "COMPLETED", Some("SUCCESS")),
            run("Lint changed files", "github-actions", "COMPLETED", Some("SUCCESS")),
        ]
    }

    fn done_suites() -> Vec<Value> {
        vec![suite("dependabot", "COMPLETED", PUSHED), suite("github-actions", "COMPLETED", PUSHED)]
    }

    /// One finished check beside a queued Actions suite is pending, not success.
    #[test]
    fn one_finished_check_beside_a_queued_actions_suite_is_pending() {
        let only = vec![run("dependabot.yml", "dependabot", "COMPLETED", Some("SUCCESS"))];
        for status in ["QUEUED", "REQUESTED", "IN_PROGRESS", "PENDING", "WAITING"] {
            let suites = vec![suite("dependabot", "COMPLETED", PUSHED), suite("github-actions", status, PUSHED)];
            let (ci, hold, run) = ci_at(&pr_on(Some("SUCCESS"), only.clone(), suites.clone(), json!(null)), NOW);
            assert_eq!(ci, CiState::Pending, "{status}");
            assert!(hold.as_deref().is_some_and(|h| h.contains("GitHub Actions")), "{status}: {hold:?}");
            assert!(!run, "no finished CI run is recorded for a pending head");
            let (ci, ..) = ci_at(&pr_on(None, vec![], suites, json!(null)), NOW);
            assert_eq!(ci, CiState::Pending, "{status}: no rollup yet, but Actions has queued a workflow");
        }
    }

    /// A required check the head doesn't show yet keeps it pending; unreadable rules are skipped.
    #[test]
    fn a_required_check_not_reported_is_pending() {
        let lint = vec![run("Lint changed files", "github-actions", "COMPLETED", Some("SUCCESS"))];
        let classic = json!({"branchProtectionRule": {"requiresStrictStatusChecks": false,
            "requiredStatusCheckContexts": ["Lint changed files", "Type check and test"]}});
        let ruleset = json!({"branchProtectionRule": null, "rules": {"nodes": [{"parameters": {}},
            {"parameters": {"requiredStatusChecks": [{"context": "Type check and test"}]}}]}});
        for base in [classic.clone(), ruleset] {
            let (ci, hold, _) = ci_at(&pr_on(Some("SUCCESS"), lint.clone(), done_suites(), base.clone()), NOW);
            assert_eq!(ci, CiState::Pending, "{base}");
            assert!(hold.as_deref().is_some_and(|h| h.contains("Type check and test")), "{hold:?}");
            let (ci, hold, _) = ci_at(&pr_on(Some("SUCCESS"), green_checks(), done_suites(), base), NOW);
            assert_eq!((ci, hold), (CiState::Success, None), "every required check reported and passed");
        }
        let unreadable = json!({"branchProtectionRule": null, "rules": null});
        assert_eq!(ci_at(&pr_on(Some("SUCCESS"), lint, done_suites(), unreadable), NOW).0, CiState::Success);
    }

    /// A green head inside the settle window is pending; past it, it is green.
    #[test]
    fn a_head_pushed_inside_the_settle_window_is_pending() {
        let node = pr_on(Some("SUCCESS"), green_checks(), done_suites(), json!(null));
        let (ci, hold, _) = ci_at(&node, "2026-12-22T17:37:40Z");
        assert_eq!(ci, CiState::Pending);
        assert!(hold.as_deref().is_some_and(|h| h.contains("17:38:00")), "says when it may count: {hold:?}");
        assert_eq!(ci_at(&node, "2026-12-22T17:38:00Z").0, CiState::Success);
    }

    /// Completed suites and green checks are success; idle app suites and other refs' suites don't count.
    #[test]
    fn every_suite_completed_and_green_is_success() {
        let mut suites = done_suites();
        suites.push(suite("netlify", "QUEUED", PUSHED));
        suites.push(suite("vercel", "QUEUED", PUSHED));
        let mut deploy = suite("github-actions", "IN_PROGRESS", PUSHED);
        deploy["workflowRun"] = json!({"event": "push"});
        deploy["branch"] = json!({"name": "v1.2.3"});
        suites.push(deploy);
        let (ci, hold, run) = ci_at(&pr_on(Some("SUCCESS"), green_checks(), suites, json!(null)), NOW);
        assert_eq!((ci, hold, run), (CiState::Success, None, true));
    }

    /// A failed check is red at once, even with suites running or inside the settle window.
    #[test]
    fn a_failure_anywhere_is_red() {
        let mut checks = green_checks();
        checks[1] = run("Type check and test", "github-actions", "COMPLETED", Some("FAILURE"));
        let mut suites = done_suites();
        suites.push(suite("github-actions", "IN_PROGRESS", PUSHED));
        let required = json!({"branchProtectionRule": {"requiredStatusCheckContexts": ["Type check and test", "e2e"]}});
        let node = pr_on(Some("FAILURE"), checks, suites, required);
        assert_eq!(ci_at(&node, NOW).0, CiState::Failure);
        assert_eq!(ci_at(&node, "2026-12-22T17:37:10Z").0, CiState::Failure, "inside the settle");
    }

    #[test]
    fn rounds_from_headings() {
        assert_eq!(review_rounds_in("x\n### Review round 1\n...\n### Review round 3\n"), 3);
        assert_eq!(review_rounds_in("## review round\n## Review round\n"), 2);
        assert_eq!(review_rounds_in("no reviews"), 0);
    }

    #[test]
    fn a_pr_under_any_owner_login_is_his_own() {
        let repos: Value = serde_json::from_str(include_str!("../../fixtures/gh/graphql-repos.json")).unwrap();
        let mut node = repos.pointer("/data/open/nodes/0").unwrap().clone();
        node["author"]["login"] = "OwnerPersonal".into();
        let logins = vec!["owner-work".to_string(), "ownerpersonal".to_string()];
        let who = Who { self_logins: &logins, author_id: None, work_id: None, stale_before: None };
        let snap =
            snapshot("r", &serde_json::from_value(node).unwrap(), who, "2026-11-04T12:00:00Z".parse().unwrap(), SETTLE);
        assert!(snap.own, "a PR written under an alias is the owner's own");
    }

    #[test]
    fn a_review_asked_of_any_owner_login_waits_on_him() {
        let logins = vec!["owner-work".to_string(), "owner-personal".to_string()];
        let asked = vec!["Owner-Personal".to_string()];
        assert_eq!(awaiting(PrState::Open, false, &asked, &logins, false), PrAwaiting::Owner);
    }

    #[test]
    fn awaiting_follows_who_was_asked() {
        let logins = vec!["owner-login".to_string()];
        let me = logins.as_slice();
        let ask = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(awaiting(PrState::Open, true, &[], me, false), PrAwaiting::Owner);
        assert_eq!(awaiting(PrState::Open, true, &ask(&["CyOtherLogin"]), me, false), PrAwaiting::Team);
        assert_eq!(awaiting(PrState::Open, false, &ask(&["Owner-Login"]), me, false), PrAwaiting::Owner);
        assert_eq!(awaiting(PrState::Open, false, &ask(&["team:backend"]), me, false), PrAwaiting::Team);
        assert_eq!(awaiting(PrState::Open, false, &[], me, false), PrAwaiting::None);
        assert_eq!(awaiting(PrState::Draft, true, &[], me, false), PrAwaiting::None);
        assert_eq!(awaiting(PrState::Merged, true, &[], me, false), PrAwaiting::None);
        assert_eq!(awaiting(PrState::Open, true, &[], me, true), PrAwaiting::Stale);
        assert_eq!(awaiting(PrState::Open, false, &ask(&["owner-login"]), me, true), PrAwaiting::Stale);
        assert_eq!(awaiting(PrState::Open, false, &ask(&["team:backend"]), me, true), PrAwaiting::Team);
        assert_eq!(awaiting(PrState::Draft, true, &[], me, true), PrAwaiting::None);
    }
}

#[cfg(test)]
#[test]
fn a_tag_deploy_failure_does_not_count_as_pr_ci() {
    let rollup = serde_json::from_value(json!({
        "state": "FAILURE",
        "contexts": {"nodes": [{
            "name": "Deploy", "status": "COMPLETED", "conclusion": "FAILURE",
            "checkSuite": {"branch": {"name": "v1.2.3"}, "workflowRun": {"event": "push"}}
        }]}
    }))
    .unwrap();
    let (state, checks) = pr_checks(Some(&rollup), "feature");
    assert_eq!(state, CiState::None);
    assert!(checks.is_empty());
    assert_eq!(pr_checks(Some(&rollup), "v1.2.3").0, CiState::Failure);
}
