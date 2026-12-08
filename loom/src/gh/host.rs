//! CER-783: the one interface every call to a git host goes through. GitHub is the only host so far. It is reached
//! through its own API with the token `loom github connect` put in the system's store, or through the `gh` CLI until
//! that token exists, so a machine set up before Connect GitHub keeps syncing. The query texts are GitHub's; another
//! host (GitLab) is another implementation of `GitHost`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::Method;
use serde_json::{Value, json};

use super::api::{Api, DeviceCode, Endpoints, HostRepo};
use super::{GhConfig, cmd, is_slug};
use crate::contract::{GithubRepo, GithubStatus};
use crate::error::{Error, Result};

/// A listing or sign-in check from a person's command or the app.
pub const ASK_DEADLINE: Duration = Duration::from_secs(60);
const NO_CLIENT_ID: &str = "Connect GitHub needs an OAuth app: create one on your GitHub (Settings > Developer settings \
    > OAuth Apps, with Device Flow enabled) and set its client id with `loom config set gh.client_id <id>`";

/// An issue or PR on the host.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// `owner/name`.
    pub repo: String,
    pub number: i64,
    /// Its web URL, which the `gh` CLI takes.
    pub url: String,
    pub is_pr: bool,
}

impl Target {
    /// From `https://<host>/<owner>/<name>/issues/<n>` or `…/pull/<n>`.
    pub fn from_url(url: &str) -> Option<Target> {
        let rest = url.strip_prefix("https://")?;
        let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
        match parts.as_slice() {
            [_, owner, name, kind @ ("issues" | "pull"), n] if is_slug(owner) && is_slug(name) => Some(Target {
                repo: format!("{owner}/{name}"),
                number: n.parse().ok().filter(|n| *n > 0)?,
                url: url.to_string(),
                is_pr: *kind == "pull",
            }),
            _ => None,
        }
    }
}

pub trait GitHost: Send + Sync {
    /// How the host is reached: `api` or `gh`.
    fn via(&self) -> &'static str;
    /// The JSON body of a GraphQL query (PR search and sync, PR by number, CI checks, reviews, merges, deploy runs,
    /// tags, threads); a GraphQL error is in the body for the caller to read.
    fn graphql(&self, query: &str, deadline: Duration) -> std::result::Result<Vec<u8>, String>;
    fn viewer(&self, deadline: Duration) -> std::result::Result<String, String>;
    /// The signed-in person's repos and their organizations' repos.
    fn repos(&self, deadline: Duration) -> std::result::Result<Vec<HostRepo>, String>;
    /// A comment on an issue or PR; its URL when the host names it.
    fn comment(&self, t: &Target, body: &str, deadline: Duration) -> std::result::Result<String, String>;
    fn issue_open(&self, t: &Target, deadline: Duration) -> std::result::Result<bool, String>;
    fn close_issue(&self, t: &Target, comment: &str, deadline: Duration) -> std::result::Result<(), String>;
    fn pr_body(&self, t: &Target, deadline: Duration) -> std::result::Result<String, String>;
    fn set_pr_body(&self, t: &Target, body: &str, deadline: Duration) -> std::result::Result<(), String>;
    /// Starts a `workflow_dispatch` workflow on `git_ref`.
    fn dispatch(
        &self,
        repo: &str,
        workflow: &str,
        git_ref: &str,
        inputs: &BTreeMap<String, String>,
        deadline: Duration,
    ) -> std::result::Result<(), String>;
}

pub enum GitHub {
    Api(Api),
    /// The `gh` CLI as the user running loom: today's path, until Connect GitHub has a token.
    Cli,
}

fn gh(args: &[&str], stdin: Option<&[u8]>, deadline: Duration) -> std::result::Result<String, String> {
    match cmd::run(args, stdin, deadline) {
        Ok(o) if o.success => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Ok(o) if o.stderr.is_empty() => Err(String::from_utf8_lossy(&o.stdout).trim().chars().take(300).collect()),
        Ok(o) => Err(o.stderr),
        Err(f) => Err(f.text(&format!("gh {}", args[..2.min(args.len())].join(" ")))),
    }
}

fn safe_word(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl GitHost for GitHub {
    fn via(&self) -> &'static str {
        match self {
            GitHub::Api(_) => "api",
            GitHub::Cli => "gh",
        }
    }

    fn graphql(&self, query: &str, deadline: Duration) -> std::result::Result<Vec<u8>, String> {
        match self {
            GitHub::Api(a) => a.graphql(query, deadline),
            GitHub::Cli => cmd::graphql(query, deadline),
        }
    }

    fn viewer(&self, deadline: Duration) -> std::result::Result<String, String> {
        match self {
            GitHub::Api(a) => a.viewer(deadline),
            GitHub::Cli => Ok(gh(&["api", "user", "--jq", ".login"], None, deadline)?.trim().to_string())
                .and_then(|l| if l.is_empty() { Err("gh named no signed-in user".into()) } else { Ok(l) }),
        }
    }

    fn repos(&self, deadline: Duration) -> std::result::Result<Vec<HostRepo>, String> {
        match self {
            GitHub::Api(a) => a.repos(deadline),
            GitHub::Cli => {
                let out = gh(
                    &[
                        "api",
                        "--paginate",
                        "user/repos?per_page=100&affiliation=owner,collaborator,organization_member&sort=full_name",
                        "--jq",
                        ".[] | {full_name, private, archived}",
                    ],
                    None,
                    deadline,
                )?;
                let mut repos: Vec<HostRepo> = out.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
                repos.sort_by_key(|r| r.full_name.to_ascii_lowercase());
                Ok(repos)
            }
        }
    }

    fn comment(&self, t: &Target, body: &str, deadline: Duration) -> std::result::Result<String, String> {
        match self {
            GitHub::Api(a) => {
                let path = format!("repos/{}/issues/{}/comments", t.repo, t.number);
                let v = a.rest(Method::POST, &path, Some(&json!({"body": body})), deadline)?;
                Ok(v.get("html_url").and_then(Value::as_str).unwrap_or_default().to_string())
            }
            GitHub::Cli => {
                let what = if t.is_pr { "pr" } else { "issue" };
                let out = gh(&[what, "comment", &t.url, "--body-file", "-"], Some(body.as_bytes()), deadline)?;
                Ok(out.lines().map(str::trim).find(|l| l.starts_with("https://")).unwrap_or_default().to_string())
            }
        }
    }

    fn issue_open(&self, t: &Target, deadline: Duration) -> std::result::Result<bool, String> {
        match self {
            GitHub::Api(a) => {
                let v = a.rest(Method::GET, &format!("repos/{}/issues/{}", t.repo, t.number), None, deadline)?;
                Ok(v.get("state").and_then(Value::as_str) == Some("open"))
            }
            GitHub::Cli => Ok(gh(&["issue", "view", &t.url, "--json", "state", "--jq", ".state"], None, deadline)?.trim() == "OPEN"),
        }
    }

    fn close_issue(&self, t: &Target, comment: &str, deadline: Duration) -> std::result::Result<(), String> {
        match self {
            GitHub::Api(a) => {
                self.comment(t, comment, deadline)?;
                let path = format!("repos/{}/issues/{}", t.repo, t.number);
                a.rest(Method::PATCH, &path, Some(&json!({"state": "closed"})), deadline).map(|_| ())
            }
            GitHub::Cli => gh(&["issue", "close", &t.url, "--comment", comment], None, deadline).map(|_| ()),
        }
    }

    fn pr_body(&self, t: &Target, deadline: Duration) -> std::result::Result<String, String> {
        match self {
            GitHub::Api(a) => {
                let v = a.rest(Method::GET, &format!("repos/{}/pulls/{}", t.repo, t.number), None, deadline)?;
                Ok(v.get("body").and_then(Value::as_str).unwrap_or_default().to_string())
            }
            GitHub::Cli => gh(&["pr", "view", &t.url, "--json", "body", "--jq", ".body"], None, deadline),
        }
    }

    fn set_pr_body(&self, t: &Target, body: &str, deadline: Duration) -> std::result::Result<(), String> {
        match self {
            GitHub::Api(a) => {
                let path = format!("repos/{}/pulls/{}", t.repo, t.number);
                a.rest(Method::PATCH, &path, Some(&json!({"body": body})), deadline).map(|_| ())
            }
            GitHub::Cli => gh(&["pr", "edit", &t.url, "--body-file", "-"], Some(body.as_bytes()), deadline).map(|_| ()),
        }
    }

    fn dispatch(
        &self,
        repo: &str,
        workflow: &str,
        git_ref: &str,
        inputs: &BTreeMap<String, String>,
        deadline: Duration,
    ) -> std::result::Result<(), String> {
        match self {
            GitHub::Api(a) => {
                if !safe_word(workflow) {
                    return Err(format!("GitHub's API takes a workflow's file name or id (e2e.yml), not {workflow:?}"));
                }
                let path = format!("repos/{repo}/actions/workflows/{workflow}/dispatches");
                a.rest(Method::POST, &path, Some(&json!({"ref": git_ref, "inputs": inputs})), deadline).map(|_| ())
            }
            GitHub::Cli => {
                let mut args =
                    vec!["workflow".to_string(), "run".into(), workflow.into(), "--repo".into(), repo.into(), "--ref".into(), git_ref.into()];
                for (k, v) in inputs {
                    args.extend(["-f".to_string(), format!("{k}={v}")]);
                }
                let argv: Vec<&str> = args.iter().map(String::as_str).collect();
                gh(&argv, None, deadline).map(|_| ())
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Setup {
    host: String,
    keychain: bool,
}

static SETUP: Mutex<Option<Setup>> = Mutex::new(None);
static CURRENT: Mutex<Option<(Setup, Arc<dyn GitHost>)>> = Mutex::new(None);

/// Which GitHub this process talks to, and whether it may read the token from the system's store (never for a test
/// database, so a suite can't reach the real GitHub with the owner's sign-in). Until it is called: the `gh` CLI.
pub fn configure(gh: &GhConfig, keychain: bool) {
    let next = Setup { host: gh.host.clone(), keychain };
    if let Ok(mut s) = SETUP.lock() {
        *s = Some(next);
    }
}

/// The host every GitHub call goes through: the API when a token is stored for the configured host, else `gh`. The
/// token is read once per process, on the first call that needs GitHub.
pub fn current() -> Arc<dyn GitHost> {
    let setup = SETUP.lock().ok().and_then(|s| s.clone()).unwrap_or_default();
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, h)) = cur.as_ref()
        && *s == setup
    {
        return h.clone();
    }
    let host: Arc<dyn GitHost> = match setup.keychain.then(|| signed_in(&setup.host)) {
        Some(Ok(Some(api))) => Arc::new(GitHub::Api(api)),
        _ => Arc::new(GitHub::Cli),
    };
    *cur = Some((setup, host.clone()));
    host
}

/// Forgets the host picked, so the next call reads the store again (after a sign-in or sign-out).
pub fn reset() {
    if let Ok(mut c) = CURRENT.lock() {
        *c = None;
    }
}

pub fn graphql(query: &str, deadline: Duration) -> std::result::Result<Vec<u8>, String> {
    current().graphql(query, deadline)
}

/// The store's account for a host's token.
fn account(ep: &Endpoints) -> String {
    format!("github:{}", ep.host.to_ascii_lowercase())
}

/// The API client for `host` when a token is stored for it.
pub fn signed_in(host: &str) -> std::result::Result<Option<Api>, String> {
    let ep = Endpoints::for_host(host)?;
    let token = crate::server::token::secret::get(&account(&ep)).map_err(|e| e.message)?;
    token.filter(|t| !t.trim().is_empty()).map(|t| Api::new(ep, t.trim().to_string())).transpose()
}

/// Starts Connect GitHub: the code to enter and where.
pub fn connect_start(gh: &GhConfig) -> Result<(Endpoints, DeviceCode)> {
    let client_id = gh.client_id.trim();
    if client_id.is_empty() {
        return Err(Error::usage(NO_CLIENT_ID));
    }
    let ep = Endpoints::for_host(&gh.host).map_err(Error::usage)?;
    let code = super::api::device_start(&ep, client_id).map_err(Error::internal)?;
    Ok((ep, code))
}

/// Checks the new token names a user, then keeps it in the system's store; the signed-in login.
pub fn connect_finish(ep: &Endpoints, token: String) -> Result<String> {
    let api = Api::new(ep.clone(), token.clone()).map_err(Error::internal)?;
    let login = api.viewer(ASK_DEADLINE).map_err(Error::internal)?;
    crate::server::token::secret::put(&account(ep), &token, "loom GitHub sign-in")?;
    reset();
    Ok(login)
}

/// Removes the stored token; true when there was one.
pub fn disconnect(gh: &GhConfig) -> Result<bool> {
    let ep = Endpoints::for_host(&gh.host).map_err(Error::usage)?;
    let had = crate::server::token::secret::delete(&account(&ep))?;
    reset();
    Ok(had)
}

/// How loom reaches GitHub now, and as whom.
pub fn status(gh: &GhConfig) -> GithubStatus {
    let host = Endpoints::for_host(&gh.host).map(|e| e.host).unwrap_or_else(|_| gh.host.clone());
    let mut s = GithubStatus {
        host,
        via: "none".into(),
        login: None,
        error: None,
        client_id_set: !gh.client_id.trim().is_empty(),
        repos: gh.full_repos().unwrap_or_default(),
    };
    let (via, login) = match signed_in(&gh.host) {
        Ok(Some(api)) => ("api", api.viewer(ASK_DEADLINE)),
        Ok(None) => ("gh", GitHub::Cli.viewer(ASK_DEADLINE)),
        Err(e) => ("none", Err(e)),
    };
    match login {
        Ok(l) => {
            s.via = via.into();
            s.login = Some(l);
        }
        Err(e) if via == "api" => {
            s.via = via.into();
            s.error = Some(e);
        }
        Err(e) => s.error = Some(e),
    }
    s
}

/// The repos to pick from, each with its `[gh.repos]` key when it is configured already.
pub fn repos(gh: &GhConfig) -> Result<Vec<GithubRepo>> {
    let listed = current().repos(ASK_DEADLINE).map_err(Error::internal)?;
    Ok(listed
        .into_iter()
        .map(|r| GithubRepo {
            key: gh.resolve(&r.full_name).map(|(k, _)| k),
            full_name: r.full_name,
            private: r.private,
            archived: r.archived,
        })
        .collect())
}

/// A `[gh.repos]` key from free text: lower case, `[a-z0-9_-]`.
fn key_word(s: &str) -> String {
    s.to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '-' }).collect()
}

/// The `[gh.repos]` entries picking `picks` adds, as (key, `owner/name`): each must be one of `listed`, an already
/// configured repo adds nothing, and the key is the repo's name unless that is taken (then `owner-name`).
pub fn pick_entries(gh: &GhConfig, listed: &[GithubRepo], picks: &[String]) -> Result<Vec<(String, String)>> {
    let mut taken: BTreeSet<String> = gh.repos.keys().cloned().collect();
    let mut out = Vec::new();
    for p in picks {
        let repo = listed
            .iter()
            .find(|r| r.full_name.eq_ignore_ascii_case(p.trim()))
            .ok_or_else(|| Error::usage(format!("{p} is not one of the repos your GitHub sign-in can see")))?;
        if repo.key.is_some() || out.iter().any(|(_, f): &(String, String)| f.eq_ignore_ascii_case(&repo.full_name)) {
            continue;
        }
        let (owner, name) =
            repo.full_name.split_once('/').ok_or_else(|| Error::internal(format!("not owner/name: {}", repo.full_name)))?;
        let key = [key_word(name), key_word(&format!("{owner}-{name}"))]
            .into_iter()
            .find(|k| !taken.contains(k))
            .ok_or_else(|| Error::usage(format!("no free [gh.repos] key for {}: rename one", repo.full_name)))?;
        taken.insert(key.clone());
        out.push((key, repo.full_name.clone()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(names: &[&str]) -> Vec<GithubRepo> {
        names.iter().map(|n| GithubRepo { full_name: n.to_string(), private: true, archived: false, key: None }).collect()
    }

    #[test]
    fn targets_come_from_issue_and_pr_urls() {
        let t = Target::from_url("https://github.com/acme/app/pull/7").unwrap();
        assert_eq!((t.repo.as_str(), t.number, t.is_pr), ("acme/app", 7, true));
        let i = Target::from_url("https://github.acme.example/acme/app/issues/12").unwrap();
        assert_eq!((i.repo.as_str(), i.number, i.is_pr), ("acme/app", 12, false));
        for bad in ["https://github.com/acme/app/pull/x", "http://github.com/a/b/pull/1", "https://github.com/a\"/b/issues/1"] {
            assert_eq!(Target::from_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn picks_become_owner_name_entries_with_free_keys() {
        let mut gh = GhConfig { owner: "acme".into(), ..Default::default() };
        gh.repos.insert("app".into(), "acme-app".into());
        let mut list = listed(&["acme/acme-app", "acme/web", "Other/app", "acme/docs.site"]);
        list[0].key = Some("app".into());
        let picks: Vec<String> = ["acme/acme-app", "acme/web", "other/app", "acme/docs.site", "acme/web"].map(String::from).into();
        let got = pick_entries(&gh, &list, &picks).unwrap();
        assert_eq!(
            got,
            [
                ("web".to_string(), "acme/web".to_string()),
                ("other-app".into(), "Other/app".into()),
                ("docs-site".into(), "acme/docs.site".into()),
            ]
        );
        assert!(pick_entries(&gh, &list, &["stranger/repo".to_string()]).is_err(), "only repos the sign-in sees");
    }

    #[test]
    fn without_setup_the_gh_cli_is_used() {
        assert_eq!(current().via(), "gh");
    }
}
