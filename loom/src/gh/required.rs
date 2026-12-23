//! The base branches' required checks as GitHub's REST API names them, where GraphQL hides the protection rule. Each
//! read is kept in the store for `FRESH`, so a sync asks about each branch rarely. A failed read never replaces a
//! list that named checks; it is noted and tried again after `RETRY`, so it isn't asked every minute either.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ci::{self, RestChecks};
use super::node::{PrNode, Response};
use crate::clock::Ts;
use crate::error::Result;
use crate::store::{Reader, Tx};

/// The store's key for every branch read.
pub const KEY: &str = "gh.required_checks";
/// How long a read stands before a sync asks again.
pub const FRESH: Duration = Duration::from_secs(30 * 60);
/// How long after a failed read a sync tries again.
pub const RETRY: Duration = Duration::from_secs(5 * 60);
/// A read older than this is dropped from the store.
const KEEP: Duration = Duration::from_secs(24 * 3600);

/// One branch, as `(owner/name, branch)`.
pub type Branch = (String, String);

/// One branch's read: its required checks, or what GitHub said instead.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Read {
    /// When GitHub named `checks`, by its clock where it said; with none, when loom asked.
    pub at: Ts,
    pub checks: Option<Vec<String>>,
    /// Why the latest attempt failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// When the latest attempt failed, where an earlier list that named checks still stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_at: Option<Ts>,
}

impl Read {
    /// The latest attempt, and whether it failed.
    fn last_try(&self) -> (Ts, bool) {
        (self.tried_at.unwrap_or(self.at), self.error.is_some())
    }

    /// This read after `next`: a failed attempt keeps the last good list, empty or not, as what it said still holds.
    fn then(self, next: Read) -> Read {
        match self.checks {
            Some(checks) if next.checks.is_none() => {
                Read { at: self.at, checks: Some(checks), error: next.error, tried_at: Some(next.at) }
            }
            _ => next,
        }
    }
}

/// Every branch read, by `owner/name:branch`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Required(BTreeMap<String, Read>);

fn key(repo: &str, branch: &str) -> String {
    format!("{repo}:{branch}")
}

impl Required {
    /// What the store holds; nothing when it holds no readable list.
    pub fn load(r: &dyn Reader) -> Result<Required> {
        Ok(r.meta(KEY)?.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
    }

    /// The required checks of `repo`'s `branch` as REST last named them, and when; none from a refused read or one
    /// older than a day.
    pub fn checks(&self, repo: &str, branch: &str, now: Ts) -> Option<RestChecks<'_>> {
        let read = self.0.get(&key(repo, branch)).filter(|r| now.secs_since(r.at) < KEEP.as_secs() as i64)?;
        Some(RestChecks { names: read.checks.as_deref()?, read_at: read.at })
    }

    /// When `repo`'s `branch` was last tried, and whether that failed.
    fn last_try(&self, repo: &str, branch: &str) -> Option<(Ts, bool)> {
        self.0.get(&key(repo, branch)).map(Read::last_try)
    }

    /// With `reads` added, without branches last tried over a day ago.
    pub fn with(mut self, reads: &[(Branch, Read)], now: Ts) -> Required {
        for ((repo, branch), read) in reads {
            let k = key(repo, branch);
            let merged = match self.0.remove(&k) {
                Some(old) => old.then(read.clone()),
                None => read.clone(),
            };
            self.0.insert(k, merged);
        }
        self.0.retain(|_, r| now.secs_since(r.last_try().0) < KEEP.as_secs() as i64);
        self
    }

    /// Adds `reads` and keeps the list in the store.
    pub fn store(self, tx: &mut dyn Tx, reads: &[(Branch, Read)], now: Ts) -> Result<Required> {
        if reads.is_empty() {
            return Ok(self);
        }
        let all = self.with(reads, now);
        tx.set_meta(KEY, &serde_json::to_string(&all).unwrap_or_default())?;
        Ok(all)
    }
}

/// The base branches to read over REST: those of open PRs where GraphQL shows no protection rule, last read longer
/// ago than `FRESH` (`RETRY` after a failure), or before the last check of a head that reads green, as a check
/// required since that read would otherwise go unseen. The read lands in the same sync, before the head is judged.
pub fn wanted(resp: &Response, have: &Required, now: Ts) -> Vec<Branch> {
    let Some(data) = resp.data.as_ref() else { return Vec::new() };
    let mut out: Vec<Branch> = Vec::new();
    for (repo, n) in data.prs() {
        let Some(branch) = n.base_ref_name.as_deref().filter(|_| hidden(n)) else { continue };
        let stale = have.last_try(repo, branch).is_none_or(|(at, failed)| {
            let wait = if failed { RETRY } else { FRESH };
            now.secs_since(at) >= wait.as_secs() as i64 || ci::green_since(n).is_some_and(|green| at < green)
        });
        let b = (repo.to_string(), branch.to_string());
        if stale && !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// An open PR whose base branch's protection rule GraphQL doesn't show: it hides it from all but admins, and from
/// a token without the right to read it.
fn hidden(n: &PrNode) -> bool {
    let rule_shown = n.base_ref.as_ref().is_some_and(|b| b.branch_protection_rule.is_some());
    n.state == "OPEN" && !rule_shown
}

/// Reads each branch's required checks from GitHub, asked at `at` by loom's clock.
pub fn read(branches: &[Branch], at: Ts, deadline: Duration) -> Vec<(Branch, Read)> {
    if branches.is_empty() {
        return Vec::new();
    }
    let host = super::host::current();
    let read = |(repo, branch): &Branch| outcome(host.branch(repo, branch, deadline), at);
    branches.iter().map(|b| (b.clone(), read(b))).collect()
}

/// One branch read: its required checks dated by GitHub's clock (its checks are dated by it too), else by loom's
/// `at`; or the failure, which names no checks.
fn outcome(answer: std::result::Result<(Value, Option<Ts>), String>, at: Ts) -> Read {
    let answer = answer.and_then(|(v, date)| Ok((parse(&v)?, date)));
    match answer {
        Ok((checks, date)) => Read { at: date.unwrap_or(at), checks: Some(checks), error: None, tried_at: None },
        Err(e) => Read { at, checks: None, error: Some(e), tried_at: None },
    }
}

/// The required checks REST's branch answer names: none for an unprotected branch, or one whose required checks are
/// off.
pub fn parse(v: &Value) -> std::result::Result<Vec<String>, String> {
    let protected = v.get("protected").and_then(Value::as_bool).ok_or("GitHub's branch answer has no `protected`")?;
    let rsc = v.pointer("/protection/required_status_checks");
    let off = rsc.and_then(|r| r.get("enforcement_level")).and_then(Value::as_str) == Some("off");
    if !protected || off {
        return Ok(Vec::new());
    }
    let Some(rsc) = rsc else { return Err("GitHub didn't show this branch's protection".into()) };
    let contexts = rsc.get("contexts").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    let checks = rsc.get("checks").and_then(Value::as_array).into_iter().flatten();
    let checks = checks.filter_map(|c| c.get("context").and_then(Value::as_str));
    let mut out: Vec<String> = Vec::new();
    for name in contexts.chain(checks) {
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_branch_answer_names_its_required_checks() {
        let v = json!({"protected": true, "protection": {"required_status_checks": {"enforcement_level": "non_admins",
            "contexts": ["build (linux)", "lint"], "checks": [{"context": "lint", "app_id": 15368}, {"context": "e2e"}]}}});
        assert_eq!(parse(&v).unwrap(), ["build (linux)", "lint", "e2e"]);
        assert_eq!(parse(&json!({"protected": false})).unwrap(), Vec::<String>::new());
        let off = json!({"protected": true, "protection": {"required_status_checks": {"enforcement_level": "off"}}});
        assert_eq!(parse(&off).unwrap(), Vec::<String>::new());
        assert!(parse(&json!({"protected": true})).is_err(), "protected, but its checks unshown");
        assert!(parse(&json!({"message": "Not Found"})).is_err());
    }

    fn resp(prs: Value) -> Response {
        serde_json::from_value(json!({"data": {"open": {"nodes": prs}}})).unwrap()
    }

    fn pr(n: i64, base: &str, extra: Value) -> Value {
        let mut v = json!({"repository": {"nameWithOwner": "o/r"}, "number": n, "title": "t",
            "url": format!("https://github.com/o/r/pull/{n}"), "state": "OPEN", "isDraft": false,
            "createdAt": "2026-12-22T17:00:00Z", "headRefName": format!("b{n}"), "baseRefName": base});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    fn at(t: &str) -> Ts {
        t.parse().unwrap()
    }

    fn found(at: Ts, checks: &[&str]) -> Read {
        Read { at, checks: Some(checks.iter().map(|c| c.to_string()).collect()), error: None, tried_at: None }
    }

    fn one(read: Read) -> Required {
        Required(BTreeMap::from([(key("o/r", "main"), read)]))
    }

    /// Every open PR whose rule GraphQL doesn't show wants a read, an admin's too (its token may not read the rule),
    /// each base once, and a fresh read is reused.
    #[test]
    fn every_hidden_rule_without_a_fresh_read_is_asked_for() {
        let now = at("2026-12-22T18:00:00Z");
        let shown = json!({"baseRef": {"branchProtectionRule": {"requiredStatusCheckContexts": []}}});
        let r = resp(json!([
            pr(1, "main", json!({})),
            pr(2, "main", json!({})),
            pr(3, "dev", shown),
            pr(4, "rel", json!({"baseRepository": {"viewerPermission": "ADMIN"}})),
            pr(5, "old", json!({"state": "MERGED"}))
        ]));
        let both = [("o/r".to_string(), "main".to_string()), ("o/r".to_string(), "rel".to_string())];
        assert_eq!(wanted(&r, &Required::default(), now), both);
        let have = one(found(now.minus(Duration::from_secs(60)), &["e2e"]));
        assert_eq!(wanted(&r, &have, now), both[1..], "main read a minute ago");
        assert_eq!(have.checks("o/r", "main", now).map(|c| c.names), Some(&["e2e".to_string()][..]));
        let stale = one(found(now.minus(FRESH), &["e2e"]));
        assert_eq!(wanted(&r, &stale, now), both, "main read half an hour ago");
    }

    /// A read GitHub refused, with no list before it, leaves the checks unknown, so GitHub's merge block still
    /// stands in; it is tried again after `RETRY`, not every minute.
    #[test]
    fn a_refused_read_stays_unknown_and_is_kept() {
        let now = at("2026-12-22T18:00:00Z");
        let then = now.minus(Duration::from_secs(60));
        let refused = outcome(Err("gh: Not Found (HTTP 404)".into()), then);
        assert_eq!((refused.checks.as_ref(), refused.error.is_some()), (None, true));
        let not_found = outcome(Ok((json!({"message": "Branch not found", "status": "404"}), None)), then);
        assert_eq!(not_found.checks, None, "an answer with no protection is no list");
        let have = one(refused);
        assert!(have.checks("o/r", "main", now).is_none());
        let r = resp(json!([pr(1, "main", json!({}))]));
        assert!(wanted(&r, &have, now).is_empty(), "refused a minute ago");
        assert_eq!(wanted(&r, &have, then.plus(RETRY)).len(), 1, "tried again after the retry wait");
    }

    /// A failed read never replaces a list that named checks: the checks it names still hold the head, as of when
    /// they were read, and the failure is tried again after `RETRY`. A list that named none gives way, leaving the
    /// checks unknown.
    #[test]
    fn a_failed_read_keeps_the_list_that_named_checks() {
        let (good, failed) = (at("2026-12-22T17:30:00Z"), at("2026-12-22T17:50:00Z"));
        let main = ("o/r".to_string(), "main".to_string());
        let timeout = [(main.clone(), outcome(Err("GitHub gave no answer before the deadline".into()), failed))];
        let kept = one(found(good, &["lint2"])).with(&timeout, failed);
        let list = kept.checks("o/r", "main", failed).unwrap();
        assert_eq!((list.names, list.read_at), (&["lint2".to_string()][..], good));
        let r = resp(json!([pr(1, "main", json!({}))]));
        assert!(wanted(&r, &kept, failed.plus(Duration::from_secs(60))).is_empty(), "tried a minute ago");
        assert_eq!(wanted(&r, &kept, failed.plus(RETRY)).len(), 1, "tried again after the retry wait");
        let read = [(main, found(failed.plus(RETRY), &["lint3"]))];
        let replaced = kept.with(&read, failed.plus(RETRY));
        assert_eq!(
            replaced.checks("o/r", "main", failed.plus(RETRY)).map(|c| c.names),
            Some(&["lint3".to_string()][..])
        );
        let none = one(found(good, &[])).with(&timeout, failed);
        let kept_empty = none.checks("o/r", "main", failed).map(|c| c.names.is_empty());
        assert_eq!(kept_empty, Some(true), "an empty list is kept through a failure too");
    }

    /// A read is dated by GitHub's clock when it answers with a `Date`, as the head's checks are, so a skewed local
    /// clock can't make a list read before a check count after it.
    #[test]
    fn a_read_is_dated_by_githubs_clock() {
        let (asked, github) = (at("2026-12-22T17:10:00Z"), at("2026-12-22T17:04:00Z"));
        let body = json!({"protected": false});
        assert_eq!(outcome(Ok((body.clone(), Some(github))), asked).at, github);
        assert_eq!(outcome(Ok((body, None)), asked).at, asked, "no date: loom's own");
    }

    /// A head whose checks read green, `state` its rollup, its one check run from 17:01 to 17:06.
    fn checked(state: &str, extra: Value) -> Value {
        let check = json!({"name": "e2e", "status": "COMPLETED", "conclusion": "SUCCESS",
            "startedAt": "2026-12-22T17:01:00Z", "completedAt": "2026-12-22T17:06:00Z"});
        let rollup = json!({"state": state, "contexts": {"nodes": [check]}});
        let mut v = pr(
            1,
            "main",
            json!({"commits": {"nodes": [{"commit": {"oid": "6e0167e", "statusCheckRollup": rollup}}]},
            "headRefOid": "6e0167e"}),
        );
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        v
    }

    /// A head that reads green on a list read before its last check finished has the branch read again in the
    /// same sync, whether GitHub blocks the PR or it awaits review, and once only.
    #[test]
    fn a_green_head_newer_than_the_read_is_read_again() {
        let now = at("2026-12-22T17:10:00Z");
        let before = one(found(at("2026-12-22T17:05:00Z"), &[]));
        let after = one(found(at("2026-12-22T17:07:00Z"), &[]));
        for extra in [json!({"mergeStateStatus": "BLOCKED"}), json!({"reviewDecision": "REVIEW_REQUIRED"})] {
            let r = resp(json!([checked("SUCCESS", extra.clone())]));
            assert_eq!(wanted(&r, &before, now).len(), 1, "{extra}: read while e2e ran");
            assert!(wanted(&r, &after, now).is_empty(), "{extra}: read since");
        }
        let running = resp(json!([checked("PENDING", json!({}))]));
        assert!(wanted(&running, &before, now).is_empty(), "not green yet: read when it is");
    }

    /// A list older than a day names nothing: the branch is read again before it counts.
    #[test]
    fn a_list_older_than_a_day_names_nothing() {
        let now = at("2026-12-23T18:00:00Z");
        let old = one(found(at("2026-12-22T17:00:00Z"), &["e2e"]));
        assert!(old.checks("o/r", "main", now).is_none());
        assert!(one(found(at("2026-12-23T17:00:00Z"), &["e2e"])).checks("o/r", "main", now).is_some());
    }

    /// A read added to the cache counts at once, so a second PR on the same base doesn't read it again.
    #[test]
    fn a_read_counts_for_the_next_pr_at_once() {
        let now = at("2026-12-22T18:00:00Z");
        let r = resp(json!([pr(1, "main", json!({}))]));
        let reads = [(("o/r".to_string(), "main".to_string()), found(now, &["e2e"]))];
        assert!(wanted(&r, &Required::default().with(&reads, now), now).is_empty());
    }
}
