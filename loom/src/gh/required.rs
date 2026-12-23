//! The base branches' required checks as GitHub's REST API names them, where GraphQL hides the protection rule from
//! a viewer who doesn't administer the repo. Each read is kept in the store for `FRESH`, so a sync asks about each
//! branch rarely; a read GitHub refused is kept too, so it isn't asked again every minute.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

    /// The required checks of `repo`'s `branch`, when REST named them.
    pub fn checks(&self, repo: &str, branch: &str) -> Option<&[String]> {
        self.0.get(&key(repo, branch))?.checks.as_deref()
    }

    fn fresh(&self, repo: &str, branch: &str, now: Ts) -> bool {
        self.0.get(&key(repo, branch)).is_some_and(|r| now.secs_since(r.at) < FRESH.as_secs() as i64)
    }

    /// Adds `reads` and keeps the list in the store, without reads older than a day.
    pub fn store(mut self, tx: &mut dyn Tx, reads: &[(Branch, Read)], now: Ts) -> Result<Required> {
        if reads.is_empty() {
            return Ok(self);
        }
        for ((repo, branch), read) in reads {
            self.0.insert(key(repo, branch), read.clone());
        }
        self.0.retain(|_, r| now.secs_since(r.at) < KEEP.as_secs() as i64);
        tx.set_meta(KEY, &serde_json::to_string(&self).unwrap_or_default())?;
        Ok(self)
    }
}

/// The base branches whose required checks only REST can name, and that `have` holds no fresh read of: those of open
/// PRs where GraphQL shows no protection rule to a viewer who doesn't administer the repo.
pub fn wanted(resp: &Response, have: &Required, now: Ts) -> Vec<Branch> {
    let Some(data) = resp.data.as_ref() else { return Vec::new() };
    let mut out: Vec<Branch> = Vec::new();
    for (repo, n) in data.prs() {
        let Some(branch) = n.base_ref_name.as_deref().filter(|_| hidden(n)) else { continue };
        let b = (repo.to_string(), branch.to_string());
        if !have.fresh(repo, branch, now) && !out.contains(&b) {
            out.push(b);
        }
    }
    out
}

/// An open PR whose base branch's rule GraphQL may be hiding.
fn hidden(n: &PrNode) -> bool {
    let rule_shown = n.base_ref.as_ref().is_some_and(|b| b.branch_protection_rule.is_some());
    n.state == "OPEN" && !rule_shown && !super::ci::administers(n)
}

/// Reads each branch's required checks from GitHub, at `at`.
pub fn read(branches: &[Branch], at: Ts, deadline: Duration) -> Vec<(Branch, Read)> {
    if branches.is_empty() {
        return Vec::new();
    }
    let host = super::host::current();
    let one = |repo: &str, branch: &str| host.branch(repo, branch, deadline).and_then(|v| parse(&v));
    let read = |(repo, branch): &Branch| match one(repo, branch) {
        Ok(checks) => Read { at, checks: Some(checks), error: None },
        Err(e) => Read { at, checks: None, error: Some(e) },
    };
    branches.iter().map(|b| (b.clone(), read(b))).collect()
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

    /// Only open PRs whose rule GraphQL may hide want a read, each base once, and a fresh read is reused.
    #[test]
    fn only_hidden_rules_without_a_fresh_read_are_asked_for() {
        let now: Ts = "2026-12-22T18:00:00Z".parse().unwrap();
        let shown = json!({"baseRef": {"branchProtectionRule": {"requiredStatusCheckContexts": []}}});
        let admin = json!({"baseRepository": {"viewerPermission": "ADMIN"}});
        let r = resp(json!([
            pr(1, "main", json!({})),
            pr(2, "main", json!({})),
            pr(3, "dev", shown),
            pr(4, "rel", admin),
            pr(5, "old", json!({"state": "MERGED"}))
        ]));
        assert_eq!(wanted(&r, &Required::default(), now), [("o/r".to_string(), "main".to_string())]);
        let read = Read { at: now.minus(Duration::from_secs(60)), checks: Some(vec!["e2e".into()]), error: None };
        let have = Required(BTreeMap::from([(key("o/r", "main"), read.clone())]));
        assert!(wanted(&r, &have, now).is_empty(), "read a minute ago");
        assert_eq!(have.checks("o/r", "main"), Some(&["e2e".to_string()][..]));
        let stale = Required(BTreeMap::from([(key("o/r", "main"), Read { at: now.minus(FRESH), ..read })]));
        assert_eq!(wanted(&r, &stale, now).len(), 1, "read half an hour ago");
    }
}
