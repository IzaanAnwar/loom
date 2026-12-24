//! The yard's GitHub ruleset: it refuses creating or updating any `yard/**` branch, for anyone. A backstop where
//! GitHub offers rulesets (a public repo, or a paid plan); the yard's fences are the plot's own config and loom's
//! merge and release guards.

use std::time::Duration;

use serde_json::{Value, json};

/// The ruleset's name, which finds it again on the repo.
pub const NAME: &str = "loom: yard work stays local";
/// What `--apply` says when GitHub's plan for the repo has no rulesets.
pub const NO_PLAN: &str =
    "GitHub refuses rulesets on this repo's plan; the yard is fenced locally and by loom's merge guard";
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

/// Creates the ruleset on `full` (`owner/name`) or brings loom's existing one to `body`; returns its id. It acts as
/// the repo owner's own gh account when gh is signed in to it, whichever account gh has active.
pub fn apply(host: &str, full: &str) -> Result<i64, String> {
    let owner = full.split('/').next().unwrap_or_default();
    let token = owner_token(host, owner);
    let env: Vec<(&str, &str)> = token.as_deref().map(|t| ("GH_TOKEN", t)).into_iter().collect();
    let call = |args: &[&str], stdin: Option<&[u8]>| gh(host, &env, args, stdin);
    let listed = call(&["api", &format!("repos/{full}/rulesets?per_page=100")], None)?;
    let existing = listed
        .as_array()
        .and_then(|all| all.iter().find(|r| r.get("name").and_then(Value::as_str) == Some(NAME)))
        .and_then(|r| r.get("id").and_then(Value::as_i64));
    let (method, path) = match existing {
        Some(id) => ("PUT", format!("repos/{full}/rulesets/{id}")),
        None => ("POST", format!("repos/{full}/rulesets")),
    };
    let body = body().to_string();
    let made = call(&["api", "-X", method, &path, "--input", "-"], Some(body.as_bytes()))?;
    made.get("id").and_then(Value::as_i64).ok_or_else(|| format!("GitHub answered without a ruleset id: {made}"))
}

/// The token of gh's account `owner`, when gh is signed in to it.
fn owner_token(host: &str, owner: &str) -> Option<String> {
    let args = ["auth", "token", "--hostname", host, "--user", owner];
    let out = crate::gh::cmd::run_on(host, &args, None, DEADLINE).ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.success && !token.is_empty()).then_some(token)
}

fn gh(host: &str, env: &[(&str, &str)], args: &[&str], stdin: Option<&[u8]>) -> Result<Value, String> {
    let what = format!("gh {}", args[1..].join(" "));
    let out = crate::gh::cmd::run_on_env(host, env, args, stdin, DEADLINE).map_err(|f| plan(f.text(&what)))?;
    if !out.success {
        let why = if out.stderr.is_empty() { String::from_utf8_lossy(&out.stdout).into_owned() } else { out.stderr };
        return Err(plan(format!("{what}: {}", why.trim())));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("{what}: not JSON ({e})"))
}

/// GitHub's refusal over the repo's plan, in one plain sentence; any other failure as it came.
fn plan(why: String) -> String {
    let plan = why.contains("Upgrade to GitHub Pro") || why.contains("make this repository public");
    if why.contains("HTTP 403") && plan { NO_PLAN.to_string() } else { why }
}
