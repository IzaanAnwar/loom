//! GitHub's REST and GraphQL APIs over HTTPS from loom itself, signed in with the token from
//! `loom github connect`. No `gh` or `curl` process, so the desktop app syncs on a machine without either.
//! - Pages follow `Link: rel="next"`, and only on the API's own origin, so the token never goes anywhere else.
//! - A rate limit waits out `Retry-After` or `X-RateLimit-Reset` when that ends before the call's deadline.
//! - The token is never in an error, a log or a `Debug` print; a server echoing it back is scrubbed.
//! - GitHub Enterprise Server: the API is `https://<host>/api/v3` and GraphQL `https://<host>/api/graphql`.

use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::Method;
use reqwest::header::{ACCEPT, HeaderMap};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const DEFAULT_HOST: &str = "github.com";
/// What loom asks for: private repos' PRs, checks and comments, and the user's organizations.
pub const SCOPES: &str = "repo read:org";
const MAX_RESPONSE: u64 = 64 * 1024 * 1024;
/// 100 repos a page: 5,000 repos is far more than a person picks from.
const MAX_PAGES: usize = 50;
const MAX_RETRIES: u32 = 3;

/// Where one GitHub lives: github.com, or a GitHub Enterprise Server host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoints {
    /// As configured (`github.com`, `github.acme.example`): the keychain account and what messages name.
    pub host: String,
    pub web: String,
    pub api: String,
    pub graphql: String,
}

impl Endpoints {
    /// `[gh] host`: empty is github.com. A scheme is accepted only so tests can point at a fake server; plain http
    /// is refused anywhere but loopback.
    pub fn for_host(host: &str) -> Result<Endpoints, String> {
        let host = host.trim().trim_end_matches('/');
        let host = if host.is_empty() { DEFAULT_HOST } else { host };
        let web = if host.starts_with("https://") || host.starts_with("http://") {
            host.to_string()
        } else {
            format!("https://{host}")
        };
        let bare = web.split_once("://").map_or("", |(_, h)| h);
        if bare.is_empty() || !bare.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':')) {
            return Err(format!("not a GitHub host: {host:?} (gh.host is a host name such as github.acme.example)"));
        }
        crate::hub::http::check_url(&web).map_err(|e| e.message)?;
        if bare.eq_ignore_ascii_case(DEFAULT_HOST) {
            return Ok(Endpoints {
                host: DEFAULT_HOST.into(),
                web: "https://github.com".into(),
                api: "https://api.github.com".into(),
                graphql: "https://api.github.com/graphql".into(),
            });
        }
        Ok(Endpoints { host: host.to_string(), api: format!("{web}/api/v3"), graphql: format!("{web}/api/graphql"), web })
    }

    fn on_origin(&self, url: &str) -> bool {
        let o = origin(url);
        o.eq_ignore_ascii_case(origin(&self.api)) || o.eq_ignore_ascii_case(origin(&self.graphql))
    }
}

/// `scheme://authority` of a URL.
fn origin(url: &str) -> &str {
    let Some((scheme, rest)) = url.split_once("://") else { return url };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &url[..scheme.len() + 3 + end]
}

/// A repository the signed-in person can pick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRepo {
    /// `owner/name` in GitHub's own letter case.
    pub full_name: String,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub archived: bool,
}

/// One HTTP answer, any status.
struct Reply {
    status: u16,
    body: Vec<u8>,
    next: Option<String>,
    /// The `Date` header: when GitHub answered, by its clock.
    date: Option<String>,
}

fn http() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("loom")
        .build()
        .map_err(|_| "could not initialize HTTPS".to_string())
}

/// The signed-in API client.
pub struct Api {
    ep: Endpoints,
    token: String,
    http: reqwest::blocking::Client,
    sleep: Arc<dyn Fn(Duration) + Send + Sync>,
    now_secs: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl std::fmt::Debug for Api {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Api").field("ep", &self.ep).field("token", &"***").finish()
    }
}

impl Api {
    pub fn new(ep: Endpoints, token: String) -> Result<Api, String> {
        Ok(Api {
            ep,
            token,
            http: http()?,
            sleep: Arc::new(std::thread::sleep),
            now_secs: Arc::new(|| crate::clock::Clock::now(&crate::clock::SystemClock).unix_ms() / 1000),
        })
    }

    /// Tests wait without sleeping and read a fixed time.
    pub fn with_clock(
        mut self,
        sleep: impl Fn(Duration) + Send + Sync + 'static,
        now_secs: impl Fn() -> i64 + Send + Sync + 'static,
    ) -> Api {
        self.sleep = Arc::new(sleep);
        self.now_secs = Arc::new(now_secs);
        self
    }

    fn scrub(&self, s: String) -> String {
        if self.token.is_empty() { s } else { s.replace(&self.token, "***") }
    }

    /// One call, again after a rate limit that ends before `deadline`.
    fn send(&self, method: &Method, url: &str, body: Option<&Value>, deadline: Instant) -> Result<Reply, String> {
        if !self.ep.on_origin(url) {
            return Err(format!("loom sends its GitHub token only to {}; refused {}", origin(&self.ep.api), origin(url)));
        }
        let mut tries = 0;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(format!("GitHub ({}) gave no answer before the deadline", self.ep.host));
            }
            let mut req = self
                .http
                .request(method.clone(), url)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .bearer_auth(&self.token)
                .timeout(left);
            if let Some(b) = body {
                req = req.json(b);
            }
            let resp = req
                .send()
                .map_err(|e| self.scrub(format!("GitHub ({}) is out of reach: {}", self.ep.host, e.without_url())))?;
            let status = resp.status().as_u16();
            let wait = rate_wait(status, resp.headers(), (self.now_secs)());
            let next = header(resp.headers(), "link").and_then(|l| next_link(&l));
            let date = header(resp.headers(), "date");
            let mut buf = Vec::new();
            resp.take(MAX_RESPONSE + 1).read_to_end(&mut buf).map_err(|e| format!("reading GitHub's answer: {e}"))?;
            if buf.len() as u64 > MAX_RESPONSE {
                return Err("GitHub's answer is too large".into());
            }
            if let Some(w) = wait {
                tries += 1;
                if tries > MAX_RETRIES || w >= deadline.saturating_duration_since(Instant::now()) {
                    return Err(format!(
                        "GitHub's rate limit for this sign-in is spent; it resets in about {}s",
                        w.as_secs().max(1)
                    ));
                }
                (self.sleep)(w);
                continue;
            }
            return Ok(Reply { status, body: buf, next, date });
        }
    }

    fn check(&self, what: &str, r: Reply) -> Result<Reply, String> {
        if (200..300).contains(&r.status) {
            return Ok(r);
        }
        let msg = serde_json::from_slice::<Value>(&r.body)
            .ok()
            .and_then(|v| v.get("message").and_then(Value::as_str).map(|m| m.chars().take(200).collect::<String>()))
            .unwrap_or_default();
        Err(self.scrub(match r.status {
            401 => format!(
                "{what}: GitHub refused loom's sign-in (HTTP 401 {msg}). Run `loom github connect` (or Connect GitHub \
                 in the app) again"
            ),
            s => format!("{what} failed: HTTP {s} {msg}"),
        }))
    }

    /// The JSON body of a GraphQL query; a GraphQL error comes back in it for the caller to read.
    pub fn graphql(&self, query: &str, deadline: Duration) -> Result<Vec<u8>, String> {
        let r = self.send(&Method::POST, &self.ep.graphql.clone(), Some(&json!({"query": query})), Instant::now() + deadline)?;
        Ok(self.check("GitHub GraphQL", r)?.body)
    }

    /// One REST call on `path` (`repos/acme/app/issues/1`); `Null` for an empty answer (204).
    pub fn rest(&self, method: Method, path: &str, body: Option<&Value>, deadline: Duration) -> Result<Value, String> {
        self.rest_dated(method, path, body, deadline).map(|(v, _)| v)
    }

    /// A REST call's JSON answer and its `Date` header.
    pub fn rest_dated(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        deadline: Duration,
    ) -> Result<(Value, Option<String>), String> {
        let url = format!("{}/{}", self.ep.api, path.trim_start_matches('/'));
        let what = format!("GitHub {method} {}", path.split('?').next().unwrap_or(path));
        let r = self.check(&what, self.send(&method, &url, body, Instant::now() + deadline)?)?;
        if r.body.iter().all(u8::is_ascii_whitespace) {
            return Ok((Value::Null, r.date));
        }
        let v = serde_json::from_slice(&r.body).map_err(|e| format!("{what}: not JSON: {e}"))?;
        Ok((v, r.date))
    }

    /// Every item of a listed GET, page by page.
    pub fn pages(&self, path: &str, deadline: Duration) -> Result<Vec<Value>, String> {
        self.pages_kept(path, deadline, usize::MAX, |_| true)
    }

    /// The items `keep` takes from every page, at most `limit`: a later page is asked for only while more are
    /// needed, so one that fails after enough were read fails nothing.
    fn pages_kept(&self, path: &str, deadline: Duration, limit: usize, keep: impl Fn(&Value) -> bool) -> Result<Vec<Value>, String> {
        let at = Instant::now() + deadline;
        let what = format!("GitHub GET {}", path.split('?').next().unwrap_or(path));
        let mut url = format!("{}/{}", self.ep.api, path.trim_start_matches('/'));
        let mut out = Vec::new();
        for _ in 0..MAX_PAGES {
            if out.len() >= limit {
                break;
            }
            let r = self.check(&what, self.send(&Method::GET, &url, None, at)?)?;
            let page: Vec<Value> = serde_json::from_slice(&r.body).map_err(|e| format!("{what}: not a list: {e}"))?;
            out.extend(page.into_iter().filter(|v| keep(v)));
            match r.next {
                Some(next) => url = next,
                None => break,
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    /// A repo's open issues (pull requests left out), at most `limit`.
    pub fn open_issues(&self, repo: &str, limit: usize, deadline: Duration) -> Result<Vec<Value>, String> {
        let path = format!("repos/{repo}/issues?state=open&per_page=100");
        self.pages_kept(&path, deadline, limit, |v| v.get("pull_request").is_none())
    }

    pub fn viewer(&self, deadline: Duration) -> Result<String, String> {
        let v = self.rest(Method::GET, "user", None, deadline)?;
        v.get("login").and_then(Value::as_str).map(str::to_string).ok_or_else(|| "GitHub named no signed-in user".into())
    }

    /// The person's own repos, those they collaborate on, and their organizations' repos they can see.
    pub fn repos(&self, deadline: Duration) -> Result<Vec<HostRepo>, String> {
        let items =
            self.pages("user/repos?per_page=100&affiliation=owner,collaborator,organization_member&sort=full_name", deadline)?;
        let mut repos: Vec<HostRepo> = items.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
        repos.sort_by_key(|r| r.full_name.to_ascii_lowercase());
        repos.dedup_by(|a, b| a.full_name.eq_ignore_ascii_case(&b.full_name));
        Ok(repos)
    }
}

fn header(h: &HeaderMap, name: &str) -> Option<String> {
    h.get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
}

/// How long to wait before trying again, when the answer is a rate limit: `Retry-After` seconds, else until
/// `X-RateLimit-Reset` once `X-RateLimit-Remaining` is 0.
fn rate_wait(status: u16, h: &HeaderMap, now_secs: i64) -> Option<Duration> {
    if status != 403 && status != 429 {
        return None;
    }
    if let Some(secs) = header(h, "retry-after").and_then(|v| v.trim().parse::<u64>().ok()) {
        return Some(Duration::from_secs(secs));
    }
    if header(h, "x-ratelimit-remaining").is_some_and(|v| v.trim() == "0") {
        let reset = header(h, "x-ratelimit-reset").and_then(|v| v.trim().parse::<i64>().ok())?;
        return Some(Duration::from_secs(reset.saturating_sub(now_secs).max(0) as u64 + 1));
    }
    None
}

/// The `rel="next"` URL of a `Link` header.
fn next_link(link: &str) -> Option<String> {
    link.split(',').find_map(|part| {
        let (url, params) = part.split_once(';')?;
        params
            .split(';')
            .any(|p| p.trim().replace(' ', "") == "rel=\"next\"")
            .then(|| url.trim().trim_start_matches('<').trim_end_matches('>').to_string())
    })
}

/// The code a person enters at `verification_uri` to sign loom in. The device code stays in loom.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeviceCode {
    #[serde(skip_serializing)]
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
}

/// One look at whether the person has entered the code.
#[derive(PartialEq)]
pub enum Poll {
    Pending,
    /// Asked to poll less often: the new interval (0 when GitHub named none).
    SlowDown(u64),
    Token(String),
}

/// Never the token, whatever prints it.
impl std::fmt::Debug for Poll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Poll::Pending => f.write_str("Pending"),
            Poll::SlowDown(n) => f.debug_tuple("SlowDown").field(n).finish(),
            Poll::Token(_) => f.write_str("Token(***)"),
        }
    }
}

fn form_post(url: &str, form: &[(&str, &str)]) -> Result<Value, String> {
    crate::hub::http::check_url(url).map_err(|e| e.message)?;
    let resp = http()?
        .post(url)
        .header(ACCEPT, "application/json")
        .timeout(Duration::from_secs(30))
        .form(form)
        .send()
        .map_err(|e| format!("GitHub's sign-in is out of reach: {}", e.without_url()))?;
    let status = resp.status().as_u16();
    let mut buf = Vec::new();
    resp.take(1024 * 1024).read_to_end(&mut buf).map_err(|e| format!("reading GitHub's sign-in answer: {e}"))?;
    if !(200..300).contains(&status) {
        return Err(format!(
            "GitHub's sign-in answered HTTP {status}: is gh.client_id an OAuth app with device flow enabled, on this host?"
        ));
    }
    serde_json::from_slice(&buf).map_err(|_| "GitHub's sign-in answer is not JSON".to_string())
}

/// Starts the device flow for the OAuth app `client_id`.
pub fn device_start(ep: &Endpoints, client_id: &str) -> Result<DeviceCode, String> {
    let v = form_post(&format!("{}/login/device/code", ep.web), &[("client_id", client_id), ("scope", SCOPES)])?;
    if let Some(e) = v.get("error").and_then(Value::as_str) {
        return Err(format!("GitHub did not start the sign-in ({e}): enable Device Flow on the OAuth app of gh.client_id"));
    }
    serde_json::from_value(v).map_err(|_| "GitHub's sign-in answer had no device code".to_string())
}

pub fn device_poll(ep: &Endpoints, client_id: &str, device_code: &str) -> Result<Poll, String> {
    let v = form_post(
        &format!("{}/login/oauth/access_token", ep.web),
        &[
            ("client_id", client_id),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ],
    )?;
    if let Some(t) = v.get("access_token").and_then(Value::as_str).filter(|t| !t.is_empty()) {
        return Ok(Poll::Token(t.to_string()));
    }
    match v.get("error").and_then(Value::as_str) {
        Some("authorization_pending") => Ok(Poll::Pending),
        Some("slow_down") => Ok(Poll::SlowDown(v.get("interval").and_then(Value::as_u64).unwrap_or(0))),
        Some("expired_token") => Err("the sign-in code expired before it was entered: start again".into()),
        Some("access_denied") => Err("the sign-in was cancelled on GitHub".into()),
        Some(e) => Err(format!("GitHub refused the sign-in: {e}")),
        None => Err("GitHub's sign-in answer had no token".into()),
    }
}

/// Polls every `interval` until the person enters the code or it expires. `sleep` is the only wait, so the time
/// spent is the sum of the intervals (tests pass a no-op).
pub fn device_wait(ep: &Endpoints, client_id: &str, code: &DeviceCode, sleep: &dyn Fn(Duration)) -> Result<String, String> {
    let mut interval = code.interval.max(1);
    let mut waited = 0;
    while waited < code.expires_in {
        sleep(Duration::from_secs(interval));
        waited += interval;
        match device_poll(ep, client_id, &code.device_code)? {
            Poll::Pending => {}
            Poll::SlowDown(n) => interval = if n > interval { n } else { interval + 5 },
            Poll::Token(t) => return Ok(t),
        }
    }
    Err("the sign-in code expired before it was entered: start again".into())
}

#[cfg(test)]
pub(crate) mod fake {
    //! A fake GitHub on loopback: canned answers by path, every request kept for the asserts.
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Debug)]
    pub struct Seen {
        pub method: String,
        pub path: String,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    impl Seen {
        pub fn header(&self, name: &str) -> Option<&str> {
            self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
        }
    }

    pub struct Answer {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    pub fn ok(body: &str) -> Answer {
        Answer { status: 200, headers: vec![], body: body.to_string() }
    }

    pub struct Server {
        pub base: String,
        pub seen: Arc<Mutex<Vec<Seen>>>,
    }

    /// Answers each request with `answer(request, its index)`; `{base}` in an answer becomes the server's URL.
    pub fn serve(answer: impl Fn(&Seen, usize) -> Answer + Send + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
        let (log, b) = (seen.clone(), base.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
                let mut headers = Vec::new();
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.trim_end().split_once(':') {
                        headers.push((k.trim().to_string(), v.trim().to_string()));
                    }
                }
                let len = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.parse::<usize>().ok())
                    .unwrap_or(0);
                let mut body = vec![0u8; len];
                let _ = reader.read_exact(&mut body);
                let req = Seen { method, path, headers, body: String::from_utf8_lossy(&body).to_string() };
                let n = {
                    let mut l = log.lock().unwrap();
                    l.push(req.clone());
                    l.len() - 1
                };
                let a = answer(&req, n);
                let body = a.body.replace("{base}", &b);
                let mut out = format!("HTTP/1.1 {} X\r\nContent-Type: application/json\r\nConnection: close\r\n", a.status);
                for (k, v) in &a.headers {
                    out.push_str(&format!("{k}: {}\r\n", v.replace("{base}", &b)));
                }
                out.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
                let _ = stream.write_all(out.as_bytes());
            }
        });
        Server { base, seen }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{Answer, ok, serve};
    use super::*;
    use std::sync::Mutex;

    const TOKEN: &str = "gho_test_token_for_api_tests";
    const T: Duration = Duration::from_secs(10);

    fn client(base: &str) -> (Api, Arc<Mutex<Vec<Duration>>>) {
        let waits: Arc<Mutex<Vec<Duration>>> = Arc::default();
        let w = waits.clone();
        let api = Api::new(Endpoints::for_host(base).unwrap(), TOKEN.into())
            .unwrap()
            .with_clock(move |d| w.lock().unwrap().push(d), || 1_000);
        (api, waits)
    }

    #[test]
    fn github_com_and_enterprise_hosts_have_their_own_api_urls() {
        let com = Endpoints::for_host("").unwrap();
        assert_eq!((com.api.as_str(), com.graphql.as_str()), ("https://api.github.com", "https://api.github.com/graphql"));
        assert_eq!(Endpoints::for_host("GitHub.com").unwrap(), com);
        let ghes = Endpoints::for_host("github.acme.example").unwrap();
        assert_eq!(ghes.api, "https://github.acme.example/api/v3");
        assert_eq!(ghes.graphql, "https://github.acme.example/api/graphql");
        assert_eq!(ghes.web, "https://github.acme.example");
        for bad in ["http://github.acme.example", "acme.example/x", "a b", "user@acme.example"] {
            assert!(Endpoints::for_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_enterprise_server_is_called_on_its_own_api_paths() {
        let s = serve(|req, _| match req.path.as_str() {
            "/api/v3/user" => ok(r#"{"login":"octo"}"#),
            "/api/graphql" => ok(r#"{"data":{"viewer":{"login":"octo"}}}"#),
            _ => Answer { status: 404, headers: vec![], body: "{}".into() },
        });
        let (api, _) = client(&s.base);
        assert_eq!(api.viewer(T).unwrap(), "octo");
        let body = api.graphql("query { viewer { login } }", T).unwrap();
        assert!(String::from_utf8(body).unwrap().contains("octo"));
        let seen = s.seen.lock().unwrap();
        assert_eq!(seen[1].method, "POST");
        assert_eq!(serde_json::from_str::<Value>(&seen[1].body).unwrap()["query"], "query { viewer { login } }");
        assert!(seen.iter().all(|r| r.header("authorization") == Some(&format!("Bearer {TOKEN}"))));
    }

    #[test]
    fn the_repo_list_follows_every_page() {
        let s = serve(|req, _| {
            let page = |names: &[&str]| {
                let items: Vec<Value> = names.iter().map(|n| json!({"full_name": n, "private": true})).collect();
                Value::Array(items).to_string()
            };
            if req.path.contains("page=2") {
                ok(&page(&["acme/zeta", "Other/app"]))
            } else {
                assert!(req.path.contains("affiliation=owner,collaborator,organization_member"), "{}", req.path);
                Answer {
                    status: 200,
                    headers: vec![(
                        "Link".into(),
                        "<{base}/api/v3/user/repos?per_page=100&page=2>; rel=\"next\", <{base}/api/v3/user/repos?page=2>; rel=\"last\"".into(),
                    )],
                    body: page(&["acme/app", "acme/web"]),
                }
            }
        });
        let (api, _) = client(&s.base);
        let names: Vec<String> = api.repos(T).unwrap().into_iter().map(|r| r.full_name).collect();
        assert_eq!(names, ["acme/app", "acme/web", "acme/zeta", "Other/app"]);
        assert_eq!(s.seen.lock().unwrap().len(), 2);
    }

    /// Issues stop at the limit: a later page that fails is never asked for once enough
    /// non-PR issues were read.
    #[test]
    fn open_issues_stop_at_the_limit() {
        let s = serve(|req, _| {
            if req.path.contains("page=2") {
                return Answer { status: 502, headers: vec![], body: "{}".into() };
            }
            Answer {
                status: 200,
                headers: vec![("Link".into(), "<{base}/api/v3/repos/acme/app/issues?state=open&page=2>; rel=\"next\"".into())],
                body: json!([{"number": 1}, {"number": 2, "pull_request": {}}, {"number": 3}]).to_string(),
            }
        });
        let (api, _) = client(&s.base);
        let issues = api.open_issues("acme/app", 2, T).unwrap();
        assert_eq!(issues.iter().map(|v| v["number"].as_i64().unwrap()).collect::<Vec<_>>(), [1, 3]);
        assert_eq!(s.seen.lock().unwrap().len(), 1);
        assert!(api.open_issues("acme/app", 3, T).is_err(), "needing more still asks the next page");
    }

    #[test]
    fn a_next_page_elsewhere_never_gets_the_token() {
        let s = serve(|_, _| Answer {
            status: 200,
            headers: vec![("Link".into(), "<https://elsewhere.example/steal?page=2>; rel=\"next\"".into())],
            body: "[]".into(),
        });
        let (api, _) = client(&s.base);
        let e = api.pages("user/repos", T).unwrap_err();
        assert!(e.contains("only to") && !e.contains(TOKEN), "{e}");
        assert_eq!(s.seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_rate_limit_waits_and_tries_again() {
        let s = serve(|_, n| match n {
            0 => Answer { status: 429, headers: vec![("Retry-After".into(), "2".into())], body: "{}".into() },
            1 => Answer {
                status: 403,
                headers: vec![
                    ("X-RateLimit-Remaining".into(), "0".into()),
                    ("X-RateLimit-Reset".into(), "1004".into()),
                ],
                body: r#"{"message":"API rate limit exceeded"}"#.into(),
            },
            _ => ok(r#"{"login":"octo"}"#),
        });
        let (api, waits) = client(&s.base);
        assert_eq!(api.viewer(T).unwrap(), "octo");
        assert_eq!(*waits.lock().unwrap(), [Duration::from_secs(2), Duration::from_secs(5)]);
        assert_eq!(s.seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn a_rate_limit_past_the_deadline_fails_without_waiting() {
        let s = serve(|_, _| Answer { status: 429, headers: vec![("Retry-After".into(), "3600".into())], body: "{}".into() });
        let (api, waits) = client(&s.base);
        let e = api.viewer(T).unwrap_err();
        assert!(e.contains("rate limit"), "{e}");
        assert!(waits.lock().unwrap().is_empty());
    }

    #[test]
    fn the_token_never_shows_in_errors_or_debug() {
        let s = serve(|req, _| Answer {
            status: 401,
            headers: vec![],
            body: json!({"message": format!("bad credentials: {}", req.header("authorization").unwrap_or(""))}).to_string(),
        });
        let (api, _) = client(&s.base);
        let e = api.viewer(T).unwrap_err();
        assert!(e.contains("HTTP 401") && e.contains("loom github connect"), "{e}");
        assert!(!e.contains(TOKEN), "{e}");
        assert!(!format!("{api:?}").contains(TOKEN));
        let (down, _) = client("http://127.0.0.1:9");
        let e = down.graphql("query { viewer { login } }", T).unwrap_err();
        assert!(!e.contains(TOKEN), "{e}");
    }

    #[test]
    fn the_device_flow_polls_until_the_code_is_entered() {
        let s = serve(|req, n| match req.path.as_str() {
            "/login/device/code" => {
                assert!(req.body.contains("client_id=Iv1.acme") && req.body.contains("scope=repo+read%3Aorg"), "{}", req.body);
                ok(r#"{"device_code":"dc-1","user_code":"ABCD-1234","verification_uri":"{base}/login/device","expires_in":900,"interval":5}"#)
            }
            "/login/oauth/access_token" => {
                assert!(req.body.contains("device_code=dc-1"), "{}", req.body);
                match n {
                    1 => ok(r#"{"error":"authorization_pending"}"#),
                    2 => ok(r#"{"error":"slow_down","interval":10}"#),
                    _ => ok(r#"{"access_token":"gho_new","token_type":"bearer","scope":"repo,read:org"}"#),
                }
            }
            _ => Answer { status: 404, headers: vec![], body: "{}".into() },
        });
        let ep = Endpoints::for_host(&s.base).unwrap();
        let code = device_start(&ep, "Iv1.acme").unwrap();
        assert_eq!(code.user_code, "ABCD-1234");
        assert!(!serde_json::to_string(&code).unwrap().contains("dc-1"), "the device code stays in loom");
        assert_eq!(format!("{:?}", Poll::Token(TOKEN.into())), "Token(***)", "N1: no token in a Debug print");
        let slept: Mutex<Vec<u64>> = Mutex::default();
        let token = device_wait(&ep, "Iv1.acme", &code, &|d| slept.lock().unwrap().push(d.as_secs())).unwrap();
        assert_eq!(token, "gho_new");
        assert_eq!(*slept.lock().unwrap(), [5, 5, 10], "slow_down moves the interval to GitHub's");
    }

    #[test]
    fn a_device_code_that_expires_or_is_denied_stops() {
        let s = serve(|req, _| match req.path.as_str() {
            "/login/oauth/access_token" if req.body.contains("device_code=no") => ok(r#"{"error":"access_denied"}"#),
            _ => ok(r#"{"error":"authorization_pending"}"#),
        });
        let ep = Endpoints::for_host(&s.base).unwrap();
        let code = |dc: &str| DeviceCode {
            device_code: dc.into(),
            user_code: "X".into(),
            verification_uri: String::new(),
            expires_in: 20,
            interval: 5,
        };
        let e = device_wait(&ep, "Iv1.acme", &code("pending"), &|_| {}).unwrap_err();
        assert!(e.contains("expired"), "{e}");
        assert_eq!(s.seen.lock().unwrap().len(), 4, "20s of 5s intervals");
        assert!(device_wait(&ep, "Iv1.acme", &code("no"), &|_| {}).unwrap_err().contains("cancelled"));
    }

    #[test]
    fn link_headers_name_the_next_page() {
        let l = "<https://api.github.com/user/repos?page=2>; rel=\"next\", <https://api.github.com/user/repos?page=5>; rel=\"last\"";
        assert_eq!(next_link(l).as_deref(), Some("https://api.github.com/user/repos?page=2"));
        assert_eq!(next_link("<https://x/y?page=1>; rel=\"prev\""), None);
        assert_eq!(origin("https://api.github.com/graphql?x"), "https://api.github.com");
    }
}
