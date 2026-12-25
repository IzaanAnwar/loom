//! The one interface every call to a git host goes through. GitHub is the only host so far. It is reached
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
use crate::clock::Ts;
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
    /// From `<web>/<owner>/<name>/issues/<n>` or `…/pull/<n>`, on the GitHub this process talks to (`web()`).
    pub fn from_url(url: &str) -> Option<Target> {
        Target::on(&web(), url)
    }

    /// The same on the GitHub whose web base is `web`; an issue or PR of another host is none.
    pub fn on(web: &str, url: &str) -> Option<Target> {
        let rest = url.get(..web.len()).filter(|p| p.eq_ignore_ascii_case(web)).and(url.get(web.len()..))?;
        let parts: Vec<&str> = rest.strip_prefix('/')?.trim_end_matches('/').split('/').collect();
        match parts.as_slice() {
            [owner, name, kind @ ("issues" | "pull"), n] if is_slug(owner) && is_slug(name) => Some(Target {
                repo: format!("{owner}/{name}"),
                number: n.parse().ok().filter(|n| *n > 0)?,
                url: url.to_string(),
                is_pr: *kind == "pull",
            }),
            _ => None,
        }
    }
}

/// A PR's REST file list, with the head and base it stood at as read right after.
pub struct PrFiles {
    pub files: Vec<Value>,
    pub head: String,
    pub base: String,
}

pub trait GitHost: Send + Sync {
    /// The JSON body of a GraphQL query (PR search and sync, PR by number, CI checks, reviews, merges, deploy runs,
    /// tags, threads); a GraphQL error is in the body for the caller to read.
    fn graphql(&self, query: &str, deadline: Duration) -> std::result::Result<Vec<u8>, String>;
    fn viewer(&self, deadline: Duration) -> std::result::Result<String, String>;
    /// The signed-in person's repos and their organizations' repos.
    fn repos(&self, deadline: Duration) -> std::result::Result<Vec<HostRepo>, String>;
    /// A repo's open issues (never its PRs), at most `limit`, each as `gh issue list --json` shapes it
    /// (`number`, `title`, `body`, `labels`, `assignees`, `createdAt`, `state`, `stateReason`).
    fn open_issues(&self, repo: &str, limit: usize, deadline: Duration) -> std::result::Result<Vec<Value>, String>;
    /// One issue in the same shape.
    fn issue(&self, repo: &str, number: i64, deadline: Duration) -> std::result::Result<Value, String>;
    /// A comment on an issue or PR; its URL when the host names it.
    fn comment(&self, t: &Target, body: &str, deadline: Duration) -> std::result::Result<String, String>;
    fn issue_open(&self, t: &Target, deadline: Duration) -> std::result::Result<bool, String>;
    fn close_issue(&self, t: &Target, comment: &str, deadline: Duration) -> std::result::Result<(), String>;
    fn pr_body(&self, t: &Target, deadline: Duration) -> std::result::Result<String, String>;
    fn set_pr_body(&self, t: &Target, body: &str, deadline: Duration) -> std::result::Result<(), String>;
    /// A PR's changed files as GitHub's REST list gives them (`filename`, `status`, `previous_filename`), up to its
    /// 3000, and the PR's head and base as read after them.
    fn pr_files(&self, repo: &str, number: i64, deadline: Duration) -> std::result::Result<PrFiles, String>;
    /// GitHub's id for a repo (`owner/name`).
    fn repo_id(&self, repo: &str, deadline: Duration) -> std::result::Result<i64, String>;
    /// A branch as GitHub's REST API shows it (`protected`, and `protection` with its required checks), and when
    /// GitHub answered by its own clock (the `Date` header), when it said.
    fn branch(&self, repo: &str, branch: &str, deadline: Duration) -> std::result::Result<(Value, Option<Ts>), String>;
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
    /// The `gh` CLI as the user running loom: today's path, until Connect GitHub has a token. It names the
    /// configured host to `gh` (`GH_HOST`), so a GitHub Enterprise Server config never talks to github.com.
    Cli(Endpoints),
}

impl GitHub {
    fn gh(&self, args: &[&str], stdin: Option<&[u8]>, deadline: Duration) -> std::result::Result<String, String> {
        let GitHub::Cli(ep) = self else { return Err("the gh CLI is not how this host is reached".into()) };
        gh_on(ep, args, stdin, deadline)
    }
}

fn gh_on(ep: &Endpoints, args: &[&str], stdin: Option<&[u8]>, deadline: Duration) -> std::result::Result<String, String> {
    match cmd::run_on(&ep.host, args, stdin, deadline) {
        Ok(o) if o.success => Ok(String::from_utf8_lossy(&o.stdout).to_string()),
        Ok(o) if o.stderr.is_empty() => Err(String::from_utf8_lossy(&o.stdout).trim().chars().take(300).collect()),
        Ok(o) => Err(o.stderr),
        Err(f) => Err(f.text(&format!("gh {}", args[..2.min(args.len())].join(" ")))),
    }
}

const ISSUE_FIELDS: &str = "number,title,body,labels,assignees,createdAt,state,stateReason";

/// A REST issue in the shape `gh issue list --json` gives it, so both ways read the same.
fn issue_shape(v: &Value) -> Value {
    let names = |list: &str, field: &str| -> Vec<Value> {
        v.get(list).and_then(Value::as_array).into_iter().flatten()
            .filter_map(|x| x.get(field).cloned()).map(|n| json!({field: n})).collect()
    };
    let upper = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_ascii_uppercase);
    json!({
        "number": v.get("number"),
        "title": v.get("title"),
        "body": v.get("body").and_then(Value::as_str).unwrap_or_default(),
        "labels": names("labels", "name"),
        "assignees": names("assignees", "login"),
        "createdAt": v.get("created_at"),
        "state": upper("state"),
        "stateReason": upper("state_reason"),
    })
}

/// `gh api --include`'s output split into its `Date` header and its body; all body when it has no header block.
fn included(out: &str) -> (Option<String>, &str) {
    if !out.starts_with("HTTP/") {
        return (None, out);
    }
    let (head, body) = out.split_once("\r\n\r\n").or_else(|| out.split_once("\n\n")).unwrap_or((out, ""));
    let date = head.lines().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.trim().eq_ignore_ascii_case("date").then(|| value.trim().to_string())
    });
    (date, body)
}

fn safe_word(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl GitHost for GitHub {
    fn graphql(&self, query: &str, deadline: Duration) -> std::result::Result<Vec<u8>, String> {
        match self {
            GitHub::Api(a) => a.graphql(query, deadline),
            GitHub::Cli(ep) => cmd::graphql_on(&ep.host, query, deadline),
        }
    }

    fn viewer(&self, deadline: Duration) -> std::result::Result<String, String> {
        match self {
            GitHub::Api(a) => a.viewer(deadline),
            GitHub::Cli(_) => Ok(self.gh(&["api", "user", "--jq", ".login"], None, deadline)?.trim().to_string())
                .and_then(|l| if l.is_empty() { Err("gh named no signed-in user".into()) } else { Ok(l) }),
        }
    }

    fn repos(&self, deadline: Duration) -> std::result::Result<Vec<HostRepo>, String> {
        match self {
            GitHub::Api(a) => a.repos(deadline),
            GitHub::Cli(_) => {
                let out = self.gh(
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

    fn open_issues(&self, repo: &str, limit: usize, deadline: Duration) -> std::result::Result<Vec<Value>, String> {
        match self {
            GitHub::Api(a) => {
                Ok(a.open_issues(repo, limit, deadline)?.iter().map(issue_shape).collect())
            }
            GitHub::Cli(_) => {
                let limit = limit.to_string();
                let out = self.gh(&["issue", "list", "-R", repo, "--state", "open", "--limit", &limit, "--json", ISSUE_FIELDS], None, deadline)?;
                serde_json::from_str(&out).map_err(|e| format!("gh issue list -R {repo}: {e}"))
            }
        }
    }

    fn issue(&self, repo: &str, number: i64, deadline: Duration) -> std::result::Result<Value, String> {
        match self {
            GitHub::Api(a) => Ok(issue_shape(&a.rest(Method::GET, &format!("repos/{repo}/issues/{number}"), None, deadline)?)),
            GitHub::Cli(_) => {
                let out = self.gh(&["issue", "view", &number.to_string(), "-R", repo, "--json", ISSUE_FIELDS], None, deadline)?;
                serde_json::from_str(&out).map_err(|e| format!("gh issue view {number} -R {repo}: {e}"))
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
            GitHub::Cli(_) => {
                let what = if t.is_pr { "pr" } else { "issue" };
                let out = self.gh(&[what, "comment", &t.url, "--body-file", "-"], Some(body.as_bytes()), deadline)?;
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
            GitHub::Cli(_) => Ok(self.gh(&["issue", "view", &t.url, "--json", "state", "--jq", ".state"], None, deadline)?.trim() == "OPEN"),
        }
    }

    fn close_issue(&self, t: &Target, comment: &str, deadline: Duration) -> std::result::Result<(), String> {
        match self {
            GitHub::Api(a) => {
                self.comment(t, comment, deadline)?;
                let path = format!("repos/{}/issues/{}", t.repo, t.number);
                a.rest(Method::PATCH, &path, Some(&json!({"state": "closed"})), deadline).map(|_| ())
            }
            GitHub::Cli(_) => self.gh(&["issue", "close", &t.url, "--comment", comment], None, deadline).map(|_| ()),
        }
    }

    fn pr_body(&self, t: &Target, deadline: Duration) -> std::result::Result<String, String> {
        match self {
            GitHub::Api(a) => {
                let v = a.rest(Method::GET, &format!("repos/{}/pulls/{}", t.repo, t.number), None, deadline)?;
                Ok(v.get("body").and_then(Value::as_str).unwrap_or_default().to_string())
            }
            GitHub::Cli(_) => self.gh(&["pr", "view", &t.url, "--json", "body", "--jq", ".body"], None, deadline),
        }
    }

    fn set_pr_body(&self, t: &Target, body: &str, deadline: Duration) -> std::result::Result<(), String> {
        match self {
            GitHub::Api(a) => {
                let path = format!("repos/{}/pulls/{}", t.repo, t.number);
                a.rest(Method::PATCH, &path, Some(&json!({"body": body})), deadline).map(|_| ())
            }
            GitHub::Cli(_) => self.gh(&["pr", "edit", &t.url, "--body-file", "-"], Some(body.as_bytes()), deadline).map(|_| ()),
        }
    }

    fn pr_files(&self, repo: &str, number: i64, deadline: Duration) -> std::result::Result<PrFiles, String> {
        const PAGES: usize = 30;
        let pr = format!("repos/{repo}/pulls/{number}");
        let files = match self {
            GitHub::Api(a) => {
                let mut out = Vec::new();
                for page in 1..=PAGES {
                    let v = a.rest(Method::GET, &format!("{pr}/files?per_page=100&page={page}"), None, deadline)?;
                    let batch = v.as_array().cloned().unwrap_or_default();
                    let last = batch.len() < 100;
                    out.extend(batch);
                    if last {
                        break;
                    }
                }
                out
            }
            GitHub::Cli(_) => {
                let path = format!("{pr}/files?per_page=100");
                let out = self.gh(&["api", "--paginate", &path, "--jq", ".[]"], None, deadline)?;
                let lines = out.lines().filter(|l| !l.trim().is_empty());
                lines
                    .map(serde_json::from_str)
                    .collect::<std::result::Result<Vec<Value>, _>>()
                    .map_err(|e| e.to_string())?
            }
        };
        let after = match self {
            GitHub::Api(a) => a.rest(Method::GET, &pr, None, deadline)?,
            GitHub::Cli(_) => {
                serde_json::from_str(&self.gh(&["api", &pr], None, deadline)?).map_err(|e| e.to_string())?
            }
        };
        let sha = |at: &str| after.pointer(at).and_then(Value::as_str).unwrap_or_default().to_string();
        Ok(PrFiles { files, head: sha("/head/sha"), base: sha("/base/sha") })
    }

    fn repo_id(&self, repo: &str, deadline: Duration) -> std::result::Result<i64, String> {
        let path = format!("repos/{repo}");
        let found = match self {
            GitHub::Api(a) => a.rest(Method::GET, &path, None, deadline)?,
            GitHub::Cli(_) => {
                serde_json::from_str(&self.gh(&["api", &path], None, deadline)?).map_err(|e| e.to_string())?
            }
        };
        found.get("id").and_then(Value::as_i64).ok_or_else(|| format!("GitHub gave no id for {repo}"))
    }

    fn branch(&self, repo: &str, branch: &str, deadline: Duration) -> std::result::Result<(Value, Option<Ts>), String> {
        if !branch.split('/').all(safe_word) {
            return Err(format!("loom won't ask GitHub about the branch name {branch:?}"));
        }
        let path = format!("repos/{repo}/branches/{branch}");
        let (v, date) = match self {
            GitHub::Api(a) => a.rest_dated(Method::GET, &path, None, deadline)?,
            GitHub::Cli(_) => {
                let out = self.gh(&["api", &path, "--include"], None, deadline)?;
                let (date, body) = included(&out);
                (serde_json::from_str(body).map_err(|e| e.to_string())?, date)
            }
        };
        Ok((v, date.as_deref().and_then(Ts::from_http_date)))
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
            GitHub::Cli(_) => {
                let mut args =
                    vec!["workflow".to_string(), "run".into(), workflow.into(), "--repo".into(), repo.into(), "--ref".into(), git_ref.into()];
                for (k, v) in inputs {
                    args.extend(["-f".to_string(), format!("{k}={v}")]);
                }
                let argv: Vec<&str> = args.iter().map(String::as_str).collect();
                self.gh(&argv, None, deadline).map(|_| ())
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Setup {
    host: String,
    keychain: bool,
    /// No signed-in GitHub at all, not even the `gh` CLI's own sign-in (a desktop instance pinned to scratch files).
    isolated: bool,
}

/// What an isolated instance gets for every GitHub call: a refusal, never the user's sign-in.
struct Isolated;

const ISOLATED: &str = "this instance runs on scratch files (--db) and never uses your GitHub sign-in";

impl GitHost for Isolated {
    fn pr_files(&self, _: &str, _: i64, _: Duration) -> std::result::Result<PrFiles, String> {
        Err(ISOLATED.into())
    }
    fn repo_id(&self, _: &str, _: Duration) -> std::result::Result<i64, String> {
        Err(ISOLATED.into())
    }
    fn branch(&self, _: &str, _: &str, _: Duration) -> std::result::Result<(Value, Option<Ts>), String> {
        Err(ISOLATED.into())
    }
    fn graphql(&self, _: &str, _: Duration) -> std::result::Result<Vec<u8>, String> {
        Err(ISOLATED.into())
    }
    fn viewer(&self, _: Duration) -> std::result::Result<String, String> {
        Err(ISOLATED.into())
    }
    fn repos(&self, _: Duration) -> std::result::Result<Vec<HostRepo>, String> {
        Err(ISOLATED.into())
    }
    fn open_issues(&self, _: &str, _: usize, _: Duration) -> std::result::Result<Vec<Value>, String> {
        Err(ISOLATED.into())
    }
    fn issue(&self, _: &str, _: i64, _: Duration) -> std::result::Result<Value, String> {
        Err(ISOLATED.into())
    }
    fn comment(&self, _: &Target, _: &str, _: Duration) -> std::result::Result<String, String> {
        Err(ISOLATED.into())
    }
    fn issue_open(&self, _: &Target, _: Duration) -> std::result::Result<bool, String> {
        Err(ISOLATED.into())
    }
    fn close_issue(&self, _: &Target, _: &str, _: Duration) -> std::result::Result<(), String> {
        Err(ISOLATED.into())
    }
    fn pr_body(&self, _: &Target, _: Duration) -> std::result::Result<String, String> {
        Err(ISOLATED.into())
    }
    fn set_pr_body(&self, _: &Target, _: &str, _: Duration) -> std::result::Result<(), String> {
        Err(ISOLATED.into())
    }
    fn dispatch(&self, _: &str, _: &str, _: &str, _: &BTreeMap<String, String>, _: Duration) -> std::result::Result<(), String> {
        Err(ISOLATED.into())
    }
}

static SETUP: Mutex<Option<Setup>> = Mutex::new(None);
static CURRENT: Mutex<Option<(Setup, Arc<dyn GitHost>)>> = Mutex::new(None);

/// Which GitHub this process talks to, and whether it may read the token from the system's store (never for a test
/// database, so a suite can't reach the real GitHub with the owner's sign-in). Until it is called: the `gh` CLI.
pub fn configure(gh: &GhConfig, keychain: bool) {
    let next = Setup { host: gh.host.clone(), keychain, isolated: false };
    if let Ok(mut s) = SETUP.lock() {
        *s = Some(next);
    }
}

thread_local! {
    /// A desktop instance's own setup. Each instance runs its calls on its own thread,
    /// so opening a second one (a test database, say) never changes what the first may read, nor the reverse.
    static INSTANCE: std::cell::RefCell<Option<Setup>> = const { std::cell::RefCell::new(None) };
}

/// `configure` for this thread only (a desktop instance's worker): it wins over the process's setup here. A thread
/// once isolated stays isolated.
pub fn configure_thread(gh: &GhConfig, keychain: bool) {
    INSTANCE.with(|i| {
        let isolated = i.borrow().as_ref().is_some_and(|s| s.isolated);
        *i.borrow_mut() = Some(Setup { host: gh.host.clone(), keychain: keychain && !isolated, isolated });
    });
}

/// This thread reaches no signed-in GitHub at all: neither loom's stored token nor the `gh` CLI's sign-in.
pub fn isolate_thread(gh: &GhConfig) {
    INSTANCE.with(|i| *i.borrow_mut() = Some(Setup { host: gh.host.clone(), keychain: false, isolated: true }));
}

fn setup() -> Setup {
    INSTANCE
        .with(|i| i.borrow().clone())
        .or_else(|| SETUP.lock().ok().and_then(|s| s.clone()))
        .unwrap_or_default()
}

/// The one gate on the system's store: only a process `configure`d for a real database (never a test one) reads
/// or writes a GitHub token there.
pub fn keychain_allowed() -> bool {
    setup().keychain
}

/// The web base of the GitHub this process talks to (github.com until `configure`).
pub fn web() -> String {
    super::web_base(&setup().host)
}

fn cli(host: &str) -> GitHub {
    GitHub::Cli(Endpoints::for_host(host).or_else(|_| Endpoints::for_host("")).expect("github.com has endpoints"))
}

/// The host every GitHub call goes through: the API when a token is stored for the configured host, else `gh`. The
/// token is read once per process, on the first call that needs GitHub.
pub fn current() -> Arc<dyn GitHost> {
    let setup = setup();
    let mut cur = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((s, h)) = cur.as_ref()
        && *s == setup
    {
        return h.clone();
    }
    let host: Arc<dyn GitHost> = match signed_in(&setup.host) {
        _ if setup.isolated => Arc::new(Isolated),
        Ok(Some(api)) => Arc::new(GitHub::Api(api)),
        _ => Arc::new(cli(&setup.host)),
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

/// The API client for `host` when a token is stored for it (none where the store is off limits).
pub fn signed_in(host: &str) -> std::result::Result<Option<Api>, String> {
    let ep = Endpoints::for_host(host)?;
    if !keychain_allowed() {
        return Ok(None);
    }
    let token = crate::server::token::secret::get(&account(&ep)).map_err(|e| e.message)?;
    token.filter(|t| !t.trim().is_empty()).map(|t| Api::new(ep, t.trim().to_string())).transpose()
}

/// The token git sends to `gh`'s GitHub: the one every other GitHub call uses, loom's own sign-in (`loom github
/// connect`) when one is stored (`true`), else the `gh` CLI's (`false`). None on an isolated instance, or with no
/// sign-in (a public repo still reads).
pub fn git_token(gh: &GhConfig) -> Option<(String, bool)> {
    if setup().isolated {
        return None;
    }
    let ep = Endpoints::for_host(&gh.host).ok()?;
    if keychain_allowed()
        && let Ok(Some(t)) = crate::server::token::secret::get(&account(&ep))
        && !t.trim().is_empty()
    {
        return Some((t.trim().to_string(), true));
    }
    let args = ["auth", "token", "--hostname", ep.host.as_str()];
    let out = super::cmd::run_on_env(&ep.host, &[], &args, None, Duration::from_secs(30)).ok()?;
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.success && !token.is_empty()).then_some((token, false))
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
    if !keychain_allowed() {
        return Err(Error::refused("this loom runs on a test database: it keeps no GitHub sign-in"));
    }
    let api = Api::new(ep.clone(), token.clone()).map_err(Error::internal)?;
    let login = api.viewer(ASK_DEADLINE).map_err(Error::internal)?;
    crate::server::token::secret::put(&account(ep), &token, "loom GitHub sign-in")?;
    reset();
    Ok(login)
}

/// Removes the stored token; true when there was one.
pub fn disconnect(gh: &GhConfig) -> Result<bool> {
    let ep = Endpoints::for_host(&gh.host).map_err(Error::usage)?;
    if !keychain_allowed() {
        return Ok(false);
    }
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
        _ if setup().isolated => ("none", Err(ISOLATED.to_string())),
        Ok(Some(api)) => ("api", api.viewer(ASK_DEADLINE)),
        Ok(None) => ("gh", cli(&gh.host).viewer(ASK_DEADLINE)),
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

    /// `gh api --include` gives the `Date` header before the body; a plain body has none.
    #[test]
    fn an_included_answer_gives_its_date_and_body() {
        let out = "HTTP/2.0 200 OK\r\nContent-Type: application/json\r\nDate: Tue, 23 Dec 2026 09:35:10 GMT\r\n\r\n{\"protected\":false}";
        assert_eq!(included(out), (Some("Tue, 23 Dec 2026 09:35:10 GMT".to_string()), "{\"protected\":false}"));
        assert_eq!(included("{\"protected\":false}"), (None, "{\"protected\":false}"));
    }

    fn listed(names: &[&str]) -> Vec<GithubRepo> {
        names.iter().map(|n| GithubRepo { full_name: n.to_string(), private: true, archived: false, key: None }).collect()
    }

    #[test]
    fn targets_come_from_issue_and_pr_urls_on_the_configured_host() {
        let t = Target::on("https://github.com", "https://github.com/acme/app/pull/7").unwrap();
        assert_eq!((t.repo.as_str(), t.number, t.is_pr), ("acme/app", 7, true));
        let ghes = "https://github.acme.example";
        let i = Target::on(ghes, "https://github.acme.example/acme/app/issues/12").unwrap();
        assert_eq!((i.repo.as_str(), i.number, i.is_pr), ("acme/app", 12, false));
        for bad in ["https://github.com/acme/app/pull/x", "http://github.com/a/b/pull/1", "https://github.com/a\"/b/issues/1",
            "https://github.com/../app/pull/1", "https://github.com/acme/./pull/1"]
        {
            assert_eq!(Target::on("https://github.com", bad), None, "{bad}");
        }
        assert_eq!(Target::on(ghes, "https://github.com/acme/app/pull/7"), None, "N3: another host's PR is no target");
        assert_eq!(Target::on("https://github.com", "https://github.com.evil.example/acme/app/pull/7"), None);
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

    /// `import gh-issues` reads through the host; the API's issues come in the shape `gh` gives,
    /// without the PRs GitHub lists among them.
    #[test]
    fn open_issues_through_the_api_read_as_gh_gives_them() {
        use super::super::api::fake::{ok, serve};
        let s = serve(|req, _| {
            assert!(req.path.starts_with("/api/v3/repos/acme/app/issues?state=open"), "{}", req.path);
            ok(r#"[{"number":3,"title":"Crash","body":null,"labels":[{"name":"bug"}],"assignees":[{"login":"ana"}],
                "created_at":"2026-11-01T10:00:00Z","state":"open","state_reason":null},
               {"number":4,"title":"A PR","pull_request":{},"created_at":"2026-11-01T10:00:00Z","state":"open"}]"#)
        });
        let api = Api::new(Endpoints::for_host(&s.base).unwrap(), "gho_test".into()).unwrap();
        let issues = GitHub::Api(api).open_issues("acme/app", 100, ASK_DEADLINE).unwrap();
        assert_eq!(issues.len(), 1, "{issues:?}");
        let issue: crate::cli::import::gh_issues::GhIssue = serde_json::from_value(issues[0].clone()).unwrap();
        assert_eq!((issue.number, issue.state.as_str(), issue.body.as_str()), (3, "OPEN", ""));
        assert_eq!(issue.labels[0].name, "bug");
        assert_eq!(issue.assignees[0].login, "ana");
    }

    #[test]
    fn the_gh_cli_names_the_configured_host() {
        let GitHub::Cli(ep) = cli("github.acme.example") else { panic!("the CLI") };
        assert_eq!(ep.host, "github.acme.example");
        let GitHub::Cli(ep) = cli("") else { panic!("the CLI") };
        assert_eq!(ep.host, "github.com");
    }

    /// Without `configure` for a real database, nothing reads or writes the system's store.
    #[test]
    fn without_setup_the_store_is_never_read() {
        assert!(!keychain_allowed());
        assert!(signed_in("").unwrap().is_none());
        assert!(connect_finish(&Endpoints::for_host("").unwrap(), "gho_x".into()).is_err());
    }

    /// Each desktop instance keeps its own GitHub setup on its own thread: an instance on a real
    /// database opened after a test one never lets the test one read the system's store, nor the reverse.
    #[test]
    fn each_instance_keeps_its_own_store_permission() {
        let gh = GhConfig::default();
        let (test_ready, test_wait) = std::sync::mpsc::channel();
        let (real_done, real_wait) = std::sync::mpsc::channel::<()>();
        let test = std::thread::spawn(move || {
            configure_thread(&GhConfig::default(), false);
            test_ready.send(()).unwrap();
            real_wait.recv().unwrap();
            keychain_allowed()
        });
        test_wait.recv().unwrap();
        let real = std::thread::spawn(move || {
            configure_thread(&gh, true);
            keychain_allowed()
        })
        .join()
        .unwrap();
        real_done.send(()).unwrap();
        assert!(real, "the real database's instance may read the store");
        assert!(!test.join().unwrap(), "the test instance still may not");
        assert!(!keychain_allowed(), "and a thread with no instance follows the process");
    }
}
