//! Every Jira call loom makes, through the Atlassian CLI (`acli`) as the user signed in to it (D-633: their own OAuth
//! login, no token in loom). Arguments are passed as an argv, never through a shell; JQL holds only checked keys and
//! names. Each call has the deadline its caller gives (the Jira sync's is at least two minutes unless the user chose
//! a timeout); a call marked a read is retried once after a timeout.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::gh::cmd::{Failure, Tool, run_with};

pub const ACLI: Tool = Tool {
    program: "acli",
    env: &[("NO_COLOR", "1")],
    auth_hints: &["not authenticated", "unauthorized", "401", "auth login", "not logged in", "token expired"],
    service: "Jira",
    sign_in: "Run `acli jira auth status`, then `acli jira auth login --web` if it says so",
};

/// The fields every read asks for; `acli` refuses `updated`, `parent` and `fixVersions` in a search.
pub const FIELDS: &str = "key,summary,status,assignee,labels,issuetype";
pub const FIELDS_WITH_DESCRIPTION: &str = "key,summary,status,assignee,labels,issuetype,description";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Issue {
    pub key: String,
    #[serde(default)]
    pub fields: Fields,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Fields {
    pub summary: String,
    pub status: Option<Status>,
    pub assignee: Option<Account>,
    pub labels: Vec<String>,
    pub issuetype: Option<Named>,
    pub description: Option<Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Status {
    pub name: String,
    #[serde(rename = "statusCategory")]
    pub category: Option<Category>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Category {
    pub key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Account {
    #[serde(rename = "accountId")]
    pub account_id: String,
    #[serde(rename = "displayName")]
    pub display_name: String,
    #[serde(rename = "emailAddress")]
    pub email: Option<String>,
}

impl Account {
    /// Whether `[jira.accounts]`'s value names this account: its id, or its email when Jira shows one.
    pub fn is(&self, configured: &str) -> bool {
        self.account_id.eq_ignore_ascii_case(configured)
            || self.email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(configured))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Named {
    pub name: String,
}

impl Issue {
    pub fn status(&self) -> &str {
        self.fields.status.as_ref().map(|s| s.name.as_str()).unwrap_or_default()
    }

    pub fn category(&self) -> &str {
        self.fields.status.as_ref().and_then(|s| s.category.as_ref()).map(|c| c.key.as_str()).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Comment {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub author: Option<Account>,
    #[serde(default)]
    pub body: Value,
}

#[derive(Deserialize)]
struct Comments {
    #[serde(default)]
    comments: Vec<Comment>,
}

/// A Jira call's deadline when the user chose no timeout of their own: the sync's, a dry run's site lookup and the
/// hub's.
pub(crate) const MIN_DEADLINE: Duration = Duration::from_secs(120);
const READ_RETRY_BACKOFF: Duration = Duration::from_secs(2);

/// Whether a call only reads, said by each caller: only a read is retried after a timeout.
#[derive(Clone, Copy, PartialEq)]
enum Access {
    Read,
    Write,
}

fn call(
    access: Access,
    args: &[&str],
    stdin: Option<&[u8]>,
    deadline: Duration,
    subject: Option<&str>,
) -> Result<Vec<u8>, String> {
    let mut what = format!("acli {}", args.iter().take(3).copied().collect::<Vec<_>>().join(" "));
    if let Some(subject) = subject {
        what.push_str(&format!(" for {subject}"));
    }
    let read_only = access == Access::Read;
    let result = retry_read_timeout(read_only, || run_with(&ACLI, args, stdin, deadline), std::thread::sleep);
    match result {
        Ok(o) if o.success => Ok(o.stdout),
        Ok(o) => Err(format!("{what} failed: {}", first_line(&o.stderr, &o.stdout))),
        Err(f @ Failure::Spawn(_)) => {
            Err(format!("{} (is the Atlassian CLI installed and on PATH?)", f.text_for(&ACLI, &what)))
        }
        Err(f) => Err(f.text_for(&ACLI, &what)),
    }
}

// A timed-out write may have reached Jira. The next sync reads Jira before planning writes again.
fn retry_read_timeout<T>(
    read_only: bool,
    mut request: impl FnMut() -> Result<T, Failure>,
    wait: impl FnOnce(Duration),
) -> Result<T, Failure> {
    match request() {
        Err(Failure::Timeout(_)) if read_only => {
            wait(READ_RETRY_BACKOFF);
            request()
        }
        result => result,
    }
}

fn first_line(stderr: &str, stdout: &[u8]) -> String {
    let out = String::from_utf8_lossy(stdout);
    let text = if stderr.trim().is_empty() { out.as_ref() } else { stderr };
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no output").chars().take(200).collect()
}

/// The site `acli` is signed in to, or why it isn't.
pub fn signed_in_site(deadline: Duration) -> Result<String, String> {
    let out = call(Access::Read, &["jira", "auth", "status"], None, deadline, None)?;
    let text = String::from_utf8_lossy(&out);
    if !text.contains("Authenticated") || text.contains("✗") {
        return Err(format!("Jira: acli is not signed in ({}). {}", text.trim(), ACLI.sign_in));
    }
    text.lines()
        .find_map(|l| l.trim().strip_prefix("Site:").map(|s| s.trim().to_string()))
        .ok_or_else(|| "acli jira auth status named no site".to_string())
}

/// Every issue matching `jql`, all pages.
pub fn search(jql: &str, fields: &str, deadline: Duration) -> Result<Vec<Issue>, String> {
    let out = call(
        Access::Read,
        &["jira", "workitem", "search", "--jql", jql, "--fields", fields, "--paginate", "--json"],
        None,
        deadline,
        Some(jql),
    )?;
    if out.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    // acli prints `[null]` for a search that matches nothing.
    let rows: Vec<Option<Issue>> =
        serde_json::from_slice(&out).map_err(|e| format!("acli search: not the JSON loom reads ({e})"))?;
    Ok(rows.into_iter().flatten().collect())
}

/// What a new card is created with.
#[derive(Clone, Debug, PartialEq)]
pub struct Create {
    pub project: String,
    pub issue_type: String,
    pub summary: String,
    pub description: Value,
    pub labels: Vec<String>,
    pub assignee: Option<String>,
    pub parent: Option<String>,
    /// The due date ("2026-12-03"), set only here: acli's edit can't change it on an existing card.
    pub due: Option<String>,
}

impl Create {
    /// The `--from-json` body a create with a due date is made from: the due date goes in as an extra field.
    pub fn body(&self) -> Value {
        let mut b = json!({"projectKey": self.project, "type": self.issue_type, "summary": self.summary,
            "description": self.description});
        if !self.labels.is_empty() {
            b["labels"] = json!(self.labels);
        }
        if let Some(p) = &self.parent {
            b["parentIssueId"] = p.clone().into();
        }
        if let Some(d) = &self.due {
            b["additionalAttributes"] = json!({"duedate": d});
        }
        b
    }

    pub fn argv(&self) -> Vec<String> {
        if self.due.is_some() {
            return ["jira", "workitem", "create", "--from-json", "/dev/stdin", "--json"].map(String::from).into();
        }
        let mut a: Vec<String> = ["jira", "workitem", "create", "--project", &self.project, "--type", &self.issue_type]
            .into_iter()
            .map(String::from)
            .collect();
        a.extend(["--summary".into(), self.summary.clone(), "--description".into(), self.description.to_string()]);
        if !self.labels.is_empty() {
            a.extend(["--label".into(), self.labels.join(",")]);
        }
        if let Some(p) = &self.parent {
            a.extend(["--parent".into(), p.clone()]);
        }
        a.push("--json".into());
        a
    }
}

/// The new issue's key. `acli workitem create --assignee` takes only an email, while `[jira.accounts]` holds account
/// ids, so the assignee is set by an edit right after the create.
pub fn create(c: &Create, deadline: Duration) -> Result<String, String> {
    let argv = c.argv();
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    let body = c.due.is_some().then(|| c.body().to_string());
    let out = call(Access::Write, &args, body.as_deref().map(str::as_bytes), deadline, None)?;
    let v: Value = serde_json::from_slice(&out).map_err(|e| format!("acli create: not the JSON loom reads ({e})"))?;
    let key = v
        .get("key")
        .and_then(Value::as_str)
        .filter(|k| super::is_key(k))
        .map(str::to_string)
        .ok_or_else(|| "acli create answered with no issue key".to_string())?;
    // A failed assign keeps the key: an error here would leave the issue unmapped and the next sync would create a
    // duplicate, while the next sync's update sets a missing assignee anyway.
    if let Some(a) = &c.assignee
        && let Err(e) = edit(&Edit { key: key.clone(), assignee: Some(a.clone()), ..Default::default() }, deadline)
    {
        crate::errln!("loom: {key} was created but not assigned yet: {e}");
    }
    Ok(key)
}

/// The fields one edit changes; None leaves a field as it is. acli's edit (1.3.x) has no raw-field map, so the due
/// date and priority of an existing card can't be kept current: the card's text carries the dates (`progress`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edit {
    pub key: String,
    pub summary: Option<String>,
    pub description: Option<Value>,
    pub assignee: Option<String>,
    pub labels_to_add: Vec<String>,
    pub labels_to_remove: Vec<String>,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.summary.is_none()
            && self.description.is_none()
            && self.assignee.is_none()
            && self.labels_to_add.is_empty()
            && self.labels_to_remove.is_empty()
    }

    /// The `--from-json` body `acli jira workitem edit` reads.
    pub fn body(&self) -> Value {
        let mut b = json!({"issues": [self.key]});
        if let Some(s) = &self.summary {
            b["summary"] = s.clone().into();
        }
        if let Some(d) = &self.description {
            b["description"] = d.clone();
        }
        if let Some(a) = &self.assignee {
            b["assignee"] = a.clone().into();
        }
        if !self.labels_to_add.is_empty() {
            b["labelsToAdd"] = json!(self.labels_to_add);
        }
        if !self.labels_to_remove.is_empty() {
            b["labelsToRemove"] = json!(self.labels_to_remove);
        }
        b
    }
}

pub fn edit(e: &Edit, deadline: Duration) -> Result<(), String> {
    let body = e.body().to_string();
    let out = call(
        Access::Write,
        &["jira", "workitem", "edit", "--from-json", "/dev/stdin", "--yes", "--json"],
        Some(body.as_bytes()),
        deadline,
        Some(&e.key),
    )?;
    let v: Value = serde_json::from_slice(&out).unwrap_or(Value::Null);
    match (v.get("totalCount").and_then(Value::as_u64), v.get("successCount").and_then(Value::as_u64)) {
        (Some(t), Some(s)) if s < t => Err(format!("acli edit of {} did not apply: {}", e.key, first_line("", &out))),
        _ => Ok(()),
    }
}

pub fn transition(key: &str, status: &str, deadline: Duration) -> Result<(), String> {
    let args = ["jira", "workitem", "transition", "--key", key, "--status", status, "--yes", "--json"];
    call(Access::Write, &args, None, deadline, Some(key)).map(|_| ())
}

pub fn comments(key: &str, deadline: Duration) -> Result<Vec<Comment>, String> {
    let args = ["jira", "workitem", "comment", "list", "--key", key, "--json"];
    let out = call(Access::Read, &args, None, deadline, Some(key))?;
    serde_json::from_slice::<Comments>(&out)
        .map(|c| c.comments)
        .map_err(|e| format!("acli comment list: not the JSON loom reads ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issues_parse_from_what_acli_prints() {
        let text = r#"[{"key":"ENG-7","id":"1","fields":{"summary":"S","labels":["a"],
            "status":{"name":"In Progress","statusCategory":{"key":"indeterminate"}},
            "assignee":{"accountId":"abc","displayName":"Ana"},"issuetype":{"name":"Story"},"description":null}}]"#;
        let v: Vec<Issue> = serde_json::from_str(text).unwrap();
        assert_eq!((v[0].status(), v[0].category()), ("In Progress", "indeterminate"));
        assert!(v[0].fields.assignee.as_ref().unwrap().is("ABC"));
    }

    #[test]
    fn an_edit_names_only_what_changes() {
        let e = Edit { key: "ENG-1".into(), labels_to_add: vec!["loom".into()], ..Default::default() };
        assert_eq!(e.body(), json!({"issues": ["ENG-1"], "labelsToAdd": ["loom"]}));
        assert!(Edit { key: "ENG-1".into(), ..Default::default() }.is_empty());
        let e = Edit { key: "ENG-1".into(), labels_to_remove: vec!["at-risk".into()], ..Default::default() };
        assert_eq!(e.body(), json!({"issues": ["ENG-1"], "labelsToRemove": ["at-risk"]}));
    }
}

#[cfg(test)]
#[test]
fn a_slow_read_retries_once_with_backoff() {
    let mut calls = 0;
    let result = retry_read_timeout(
        true,
        || {
            calls += 1;
            if calls == 1 { Err(Failure::Timeout(MIN_DEADLINE)) } else { Ok("ABC-42") }
        },
        |delay| assert_eq!(delay, READ_RETRY_BACKOFF),
    );
    assert_eq!(result, Ok("ABC-42"));
    assert_eq!(calls, 2);
    let result = retry_read_timeout::<()>(
        false,
        || Err(Failure::Timeout(MIN_DEADLINE)),
        |_| {
            panic!("a timed-out write cannot be retried safely");
        },
    );
    assert_eq!(result, Err(Failure::Timeout(MIN_DEADLINE)));
}
