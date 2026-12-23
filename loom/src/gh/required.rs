//! The base branches' required checks as GitHub's REST API names them, where GraphQL hides the protection rule from
//! a viewer who doesn't administer the repo. Each read is kept in the store for `FRESH`, so a sync asks about each
//! branch rarely; a read GitHub refused is kept too, so it isn't asked again every minute.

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
/// A read older than this is dropped from the store.
const KEEP: Duration = Duration::from_secs(24 * 3600);

/// One branch, as `(owner/name, branch)`.
pub type Branch = (String, String);

/// One branch's read: its required checks, or what GitHub said instead.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Read {
    pub at: Ts,
    pub checks: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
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

    /// When `repo`'s `branch` was last read, refused or not.
    fn read_at(&self, repo: &str, branch: &str) -> Option<Ts> {
        self.0.get(&key(repo, branch)).map(|r| r.at)
    }

    /// With `reads` added, without reads older than a day.
    pub fn with(mut self, reads: &[(Branch, Read)], now: Ts) -> Required {
        for ((repo, branch), read) in reads {
            self.0.insert(key(repo, branch), read.clone());
        }
        self.0.retain(|_, r| now.secs_since(r.at) < KEEP.as_secs() as i64);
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

/// The base branches to read over REST: those of open PRs where GraphQL shows no protection rule, whose last read
/// (refused or not) is older than `FRESH`, or older than the last check of a head that reads green, as a check
/// required since that read would otherwise go unseen. The read lands in the same sync, before the head is judged.
pub fn wanted(resp: &Response, have: &Required, now: Ts) -> Vec<Branch> {
    let Some(data) = resp.data.as_ref() else { return Vec::new() };
    let mut out: Vec<Branch> = Vec::new();
    for (repo, n) in data.prs() {
        let Some(branch) = n.base_ref_name.as_deref().filter(|_| hidden(n)) else { continue };
        let stale = have.read_at(repo, branch).is_none_or(|at| {
            now.secs_since(at) >= FRESH.as_secs() as i64 || ci::green_since(n).is_some_and(|green| at < green)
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

/// Reads each branch's required checks from GitHub, at `at`.
pub fn read(branches: &[Branch], at: Ts, deadline: Duration) -> Vec<(Branch, Read)> {
    if branches.is_empty() {
        return Vec::new();
    }
    let host = super::host::current();
    let read = |(repo, branch): &Branch| outcome(host.branch(repo, branch, deadline), at);
    branches.iter().map(|b| (b.clone(), read(b))).collect()
}

/// One branch read as kept: its required checks, or GitHub's refusal, which leaves them unknown.
fn outcome(answer: std::result::Result<Value, String>, at: Ts) -> Read {
    match answer.and_then(|v| parse(&v)) {
        Ok(checks) => Read { at, checks: Some(checks), error: None },
        Err(e) => Read { at, checks: None, error: Some(e) },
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
        Read { at, checks: Some(checks.iter().map(|c| c.to_string()).collect()), error: None }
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

    /// A read GitHub refused leaves the checks unknown, so GitHub's merge block still stands in, and is kept as
    /// fresh as any other, so it isn't asked again every minute.
    #[test]
    fn a_refused_read_stays_unknown_and_is_kept() {
        let now = at("2026-12-22T18:00:00Z");
        let then = now.minus(Duration::from_secs(60));
        let refused = outcome(Err("gh: Not Found (HTTP 404)".into()), then);
        assert_eq!((refused.checks.as_ref(), refused.error.is_some()), (None, true));
        let not_found = outcome(Ok(json!({"message": "Branch not found", "status": "404"})), then);
        assert_eq!(not_found.checks, None, "an answer with no protection is no list");
        let have = one(refused);
        assert!(have.checks("o/r", "main", now).is_none());
        let r = resp(json!([pr(1, "main", json!({}))]));
        assert!(wanted(&r, &have, now).is_empty(), "refused a minute ago");
        assert_eq!(wanted(&r, &have, now.plus(FRESH)).len(), 1, "asked again once it is stale");
    }

    /// A head whose checks read green, `state` its rollup, its last check done at 17:06.
    fn checked(state: &str, extra: Value) -> Value {
        let check = json!({"name": "e2e", "status": "COMPLETED", "conclusion": "SUCCESS",
            "completedAt": "2026-12-22T17:06:00Z"});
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
