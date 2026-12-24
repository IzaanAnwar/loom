//! The yard's fence on GitHub: a repo ruleset that refuses creating or updating any `yard/**` branch, for anyone.
//! It closes what a plot can't: a push to an explicit URL with the owner's own credentials.

use std::time::Duration;

use serde_json::{Value, json};

/// The ruleset's name, which finds it again on the repo.
pub const NAME: &str = "loom: yard work stays local";
const DEADLINE: Duration = Duration::from_secs(30);

/// The ruleset as GitHub's REST API takes it.
pub fn body() -> Value {
    json!({
        "name": NAME,
        "target": "branch",
        "enforcement": "active",
        "bypass_actors": [],
        "conditions": {"ref_name": {"include": ["refs/heads/yard/**"], "exclude": []}},
        "rules": [{"type": "creation"}, {"type": "update"}],
    })
}

/// Creates the ruleset on `full` (`owner/name`) or brings loom's existing one to `body`; returns its id.
pub fn apply(host: &str, full: &str) -> Result<i64, String> {
    let listed = gh(host, &["api", &format!("repos/{full}/rulesets")], None)?;
    let existing = listed
        .as_array()
        .and_then(|all| all.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(NAME)))
        .and_then(|r| r.get("id").and_then(Value::as_i64));
    let (method, path) = match existing {
        Some(id) => ("PUT", format!("repos/{full}/rulesets/{id}")),
        None => ("POST", format!("repos/{full}/rulesets")),
    };
    let body = body().to_string();
    let made = gh(host, &["api", "-X", method, &path, "--input", "-"], Some(body.as_bytes()))?;
    made.get("id").and_then(Value::as_i64).ok_or_else(|| format!("GitHub answered without a ruleset id: {made}"))
}

fn gh(host: &str, args: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
    let out = crate::gh::cmd::run_on(host, args, stdin, DEADLINE).map_err(|f| f.text(&format!("gh {}", args[1])))?;
    if !out.success {
        let why = if out.stderr.is_empty() { String::from_utf8_lossy(&out.stdout).into_owned() } else { out.stderr };
        return Err(format!("gh {}: {}", args[1..].join(" "), why.trim()));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("gh {}: not JSON ({e})", args[1]))
}
