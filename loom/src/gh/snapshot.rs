//! A GraphQL PR node as loom's `pr` row plus the facts its events carry. Pure: no store access.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::ci::{self, CiFacts};
use super::node::{CheckBranch, CheckContext, CheckWorkflowRun, Commit, PrNode};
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
    /// Why the head is red when no check names it (a workflow that failed before running a job).
    pub reason: Option<String>,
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

pub fn snapshot(repo: &str, n: &PrNode, who: Who, now: Ts, facts: CiFacts) -> Snapshot {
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
    let ci::Verdict { state: ci, contexts, hold: ci_hold, blocked: ci_blocked, slow_check: ci_slow_check } =
        ci::verdict(n, commit, now, facts);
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
        base_sha: n.base_ref_oid.clone(),
        more_checks: rollup.is_some_and(|r| r.truncated()),
        ci_hold,
        ci_slow_check,
        ci_blocked,
        head_seen_at: facts.head_seen,
        read_at: Some(now),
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
                reason: pr.detail.ci_hold.clone().filter(|_| ci == CiState::Failure),
            })
        }
        _ => None,
    };
    Snapshot { pr, own, closed_at: n.closed_at, reviews, body_rounds, failed_checks, commits, ci_run }
}

/// GitHub's commit rollup can include deployment runs on a tag or branch other than the PR's head ref.
pub(super) fn pr_checks<'a>(
    rollup: Option<&'a super::node::Rollup>,
    head_ref: &str,
    newest: &NewestRuns,
) -> (CiState, Vec<&'a CheckContext>) {
    let Some(rollup) = rollup else { return (CiState::None, Vec::new()) };
    let contexts: Vec<_> = rollup
        .contexts
        .checks
        .iter()
        .filter(|check| !unrelated_push(check, head_ref) && !newest.replaced_check(check))
        .collect();
    let state = match rollup.state.as_str() {
        "SUCCESS" => CiState::Success,
        "FAILURE" | "ERROR" => CiState::Failure,
        _ => CiState::Pending,
    };
    if contexts.len() == rollup.contexts.checks.iter().count() || rollup.truncated() {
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

/// The runs on a PR's head, by workflow, event and branch, for telling which ones a rerun replaced. Only runs that
/// count as the PR's CI are read (a tag's push of the same commit is never a rerun of the branch's). A check of an
/// older run no longer counts once a newer run of the same workflow reports a check of the same name that ran, so a
/// newer run whose jobs skipped never hides a real failure; a check still named with an unexpanded `${{ }}` (a matrix
/// cancelled before it expanded) gives way to any newer run of its workflow.
#[derive(Debug, Default)]
pub(super) struct NewestRuns {
    newest: BTreeMap<RunKey, i64>,
    names: BTreeMap<RunKey, Vec<(i64, String)>>,
}

/// A workflow's id, the event that started the run and the branch it ran for.
type RunKey = (i64, String, String);

impl NewestRuns {
    pub(super) fn of(commit: Option<&Commit>, head_ref: &str) -> NewestRuns {
        let mut runs = NewestRuns::default();
        let suites = commit.and_then(|c| c.check_suites.as_ref()).into_iter().flat_map(|s| s.iter());
        for suite in suites.filter(|s| !pushed_elsewhere(s.branch.as_ref(), s.workflow_run.as_ref(), head_ref)) {
            runs.saw(run_key(suite.branch.as_ref(), suite.workflow_run.as_ref()), None);
        }
        let checks = commit.and_then(|c| c.status_check_rollup.as_ref()).into_iter();
        for check in checks.flat_map(|r| r.contexts.checks.iter()).filter(|c| !unrelated_push(c, head_ref)) {
            // A skipped job ran nothing: it replaces no earlier result of its name.
            let ran = check.conclusion.as_deref() != Some("SKIPPED");
            runs.saw(check_key(check), check.name.as_deref().filter(|_| ran));
        }
        runs
    }

    fn saw(&mut self, key: Option<(RunKey, i64)>, name: Option<&str>) {
        let Some((key, id)) = key else { return };
        if let Some(name) = name {
            self.names.entry(key.clone()).or_default().push((id, name.to_string()));
        }
        let at = self.newest.entry(key).or_insert(id);
        *at = id.max(*at);
    }

    /// A newer run of the suite's workflow, event and branch is on the head.
    pub(super) fn replaced_suite(&self, branch: Option<&CheckBranch>, run: Option<&CheckWorkflowRun>) -> bool {
        run_key(branch, run).is_some_and(|(key, id)| self.newest.get(&key).is_some_and(|newest| *newest > id))
    }

    /// A newer run of the check's workflow reports a check of its name, or any newer run does when its name was
    /// never expanded.
    pub(super) fn replaced_check(&self, check: &CheckContext) -> bool {
        let (Some((key, id)), Some(name)) = (check_key(check), check.name.as_deref()) else { return false };
        if name.contains("${{") {
            return self.newest.get(&key).is_some_and(|newest| *newest > id);
        }
        self.names.get(&key).is_some_and(|seen| seen.iter().any(|(other, n)| *other > id && n == name))
    }
}

fn check_key(check: &CheckContext) -> Option<(RunKey, i64)> {
    let suite = check.check_suite.as_ref()?;
    run_key(suite.branch.as_ref(), suite.workflow_run.as_ref())
}

/// A run's workflow, event and branch, and its id; None when GitHub named no workflow or run id.
fn run_key(branch: Option<&CheckBranch>, run: Option<&CheckWorkflowRun>) -> Option<(RunKey, i64)> {
    let run = run?;
    let workflow = run.workflow.as_ref()?.database_id?;
    let branch = branch.map(|b| b.name.clone()).unwrap_or_default();
    Some(((workflow, run.event.clone().unwrap_or_default(), branch), run.database_id?))
}

/// A suite run by a push to a ref other than the PR's head branch (a tag's deploy).
pub(super) fn pushed_elsewhere(branch: Option<&CheckBranch>, run: Option<&CheckWorkflowRun>, head_ref: &str) -> bool {
    run.and_then(|r| r.event.as_deref()) == Some("push") && branch.is_some_and(|b| b.name != head_ref)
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
fn cancelled(check: &Value) -> bool {
    matches!(check.get("conclusion").and_then(Value::as_str), Some("cancelled" | "stale"))
}

/// Some stored check failed, and every failed one was cancelled or superseded.
pub fn only_cancelled(checks: &[Value]) -> bool {
    let mut failed = checks.iter().filter(|c| stored_state(c) == CiState::Failure).peekable();
    failed.peek().is_some() && failed.all(cancelled)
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

    /// A head red from a workflow that never ran a job says why in its `pr.ci` run, as no check names it.
    #[test]
    fn a_run_red_without_a_failed_check_says_why() {
        let lint = json!({"name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS",
            "completedAt": "2026-11-04T11:30:00Z"});
        let broken = json!({"status": "COMPLETED", "conclusion": "STARTUP_FAILURE", "app": {"slug": "github-actions"}});
        let commit = json!({"oid": "6e0167e", "checkSuites": {"nodes": [broken]},
            "statusCheckRollup": {"state": "SUCCESS", "contexts": {"nodes": [lint]}}});
        let node = json!({"number": 1, "title": "t", "url": "https://github.com/o/r/pull/1", "state": "OPEN",
            "isDraft": false, "createdAt": "2026-11-04T11:00:00Z", "headRefName": "b", "headRefOid": "6e0167e",
            "commits": {"nodes": [{"commit": commit}]}});
        let node: PrNode = serde_json::from_value(node).unwrap();
        let who = Who { self_logins: &[], author_id: None, work_id: None, stale_before: None };
        let at = "2026-11-04T12:00:00Z".parse().unwrap();
        let run = snapshot("o/r", &node, who, at, CiFacts::default()).ci_run.unwrap();
        assert!(!run.ok && run.failed.is_empty(), "{run:?}");
        assert!(run.reason.as_deref().is_some_and(|r| r.contains("failed before running a job")), "{run:?}");
    }

    #[test]
    fn open_and_merged_prs_keep_their_changed_files() {
        let repos: Value = serde_json::from_str(include_str!("../../fixtures/gh/graphql-repos.json")).unwrap();
        let mut node = repos.pointer("/data/open/nodes/0").unwrap().clone();
        let now: Ts = "2026-11-04T12:00:00Z".parse().unwrap();
        let who = || Who { self_logins: &[], author_id: None, work_id: None, stale_before: None };
        let open = snapshot("r", &serde_json::from_value(node.clone()).unwrap(), who(), now, CiFacts::default());
        assert_eq!(open.pr.detail.files.len(), 2, "the council reads an open PR's paths (migration numbers)");
        node["state"] = "MERGED".into();
        let merged = snapshot("r", &serde_json::from_value(node).unwrap(), who(), now, CiFacts::default());
        assert_eq!(merged.pr.detail.files, vec!["internal/dnssec/rollover.go", "migrations/0042_ds.sql"]);
        assert_eq!(merged.pr.detail.changed_files, Some(2));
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
        let at = "2026-11-04T12:00:00Z".parse().unwrap();
        let snap = snapshot("r", &serde_json::from_value(node).unwrap(), who, at, CiFacts::default());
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
    let (state, checks) = pr_checks(Some(&rollup), "feature", &NewestRuns::default());
    assert_eq!(state, CiState::None);
    assert!(checks.is_empty());
    assert_eq!(pr_checks(Some(&rollup), "v1.2.3", &NewestRuns::default()).0, CiState::Failure);
}
