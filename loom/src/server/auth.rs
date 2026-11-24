use std::net::IpAddr;

use axum::Json;
use axum::extract::{Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use super::{Shared, login};
use crate::error::{Error, ErrorBody};
use crate::store::Store;

pub const COOKIE: &str = "loom_token";

/// What a request must match: the token cookie, a Host naming this server, and for writes its Origin.
pub struct Auth {
    token: String,
    port: u16,
    /// Set only by `--bind` with a non-loopback address.
    bind: Option<IpAddr>,
}

impl Auth {
    pub fn new(token: String, port: u16, bind: Option<IpAddr>) -> Auth {
        Auth { token, port, bind: bind.filter(|ip| !ip.is_loopback()) }
    }

    /// Loopback names only, so a DNS name rebound to 127.0.0.1 is refused.
    fn host_ok(&self, host: &str) -> bool {
        let Some((name, port)) = host.rsplit_once(':') else { return false };
        if port.parse() != Ok(self.port) {
            return false;
        }
        if matches!(name, "127.0.0.1" | "localhost" | "[::1]") {
            return true;
        }
        let Ok(ip) = name.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() else { return false };
        self.bind.is_some_and(|b| b.is_unspecified() || b == ip)
    }

    fn cookie_ok(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(';'))
            .filter_map(|kv| kv.trim().strip_prefix(COOKIE)?.strip_prefix('='))
            .any(|v| same(v, &self.token))
    }

    fn set_cookie(&self) -> String {
        format!("{COOKIE}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000", self.token)
    }
}

pub(super) fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub async fn guard(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let headers = req.headers();
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default().to_string();
    if !s.auth.host_ok(&host) {
        return refuse(StatusCode::FORBIDDEN, "the Host header does not name this server");
    }
    if matches!(req.uri().path(), "/login" | "/login/probe") {
        return next.run(req).await;
    }
    let origin = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok());
    // A guest's routes take its bearer token (checked by each handler), never the cookie; a bearer token opens
    // nothing else (CER-477).
    if super::guest::is_guest_path(req.uri().path()) {
        if origin.is_some_and(|o| o != format!("http://{host}")) {
            return refuse(StatusCode::FORBIDDEN, "cross-origin guest call refused");
        }
        return next.run(req).await;
    }
    if headers.contains_key(header::AUTHORIZATION) {
        return refuse(StatusCode::FORBIDDEN, "a guest token opens only /guest and /api/guest/*");
    }
    if !s.auth.cookie_ok(headers) {
        if req.uri().path().starts_with("/api/") {
            return refuse(StatusCode::UNAUTHORIZED, "not signed in: open the board with `loom ui`");
        }
        return (StatusCode::UNAUTHORIZED, Html(SIGN_IN)).into_response();
    }
    let safe = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    if !safe && origin != Some(&format!("http://{host}")) {
        return refuse(StatusCode::FORBIDDEN, "cross-origin write refused");
    }
    next.run(req).await
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(ErrorBody { error: Error::refused(message) })).into_response()
}

const SIGN_IN: &str = "<!doctype html><meta charset=utf-8><title>loom</title>\
<p style=\"font:15px system-ui;margin:3rem\">Not signed in, or the sign-in link was used or expired. Run <code>loom ui</code> to open the board.</p>";

#[derive(Deserialize)]
pub struct LoginQuery {
    c: Option<String>,
    /// Where to land after signing in: a path on this board (`loom doc open`), never another site.
    next: Option<String>,
}

#[derive(Deserialize)]
pub struct ProbeQuery {
    n: Option<String>,
}

/// `GET /login/probe?n=<nonce>`: the proof that this server holds the token, for the Host it was asked on
/// (the guard has already checked it names this server), in `x-loom-proof`.
pub async fn probe(State(s): State<Shared>, Query(q): Query<ProbeQuery>, headers: HeaderMap) -> Response {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    match q.n.filter(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit())) {
        Some(n) => ([("x-loom-proof", login::proof(&s.auth.token, &n, host))], StatusCode::NO_CONTENT).into_response(),
        None => StatusCode::BAD_REQUEST.into_response(),
    }
}

/// `loom ui` opens `/login?c=<one-time code>`; a valid code sets the cookie, once.
pub async fn login(State(s): State<Shared>, Query(q): Query<LoginQuery>) -> Response {
    let port = s.auth.port;
    let redeemed = match q.c {
        Some(code) => {
            s.db.call(move |app| {
                let now = app.clock.now();
                app.db.write(|tx| login::redeem(tx, port, &code, now))
            })
            .await
            .unwrap_or(false)
        }
        None => false,
    };
    if !redeemed {
        return (StatusCode::UNAUTHORIZED, Html(SIGN_IN)).into_response();
    }
    ([(header::SET_COOKIE, s.auth.set_cookie())], Redirect::to(&landing(q.next.as_deref()))).into_response()
}

fn landing(next: Option<&str>) -> String {
    match next {
        Some(n) if n.starts_with('/') && !n.starts_with("//") && !n.contains(['\\', '\r', '\n']) => n.to_string(),
        _ => "/".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        let a = Auth::new("t".into(), 7878, None);
        assert!(a.host_ok("127.0.0.1:7878") && a.host_ok("localhost:7878") && a.host_ok("[::1]:7878"));
        assert!(!a.host_ok("127.0.0.1:7879"));
        assert!(!a.host_ok("evil.example:7878"));
        assert!(!a.host_ok("192.168.1.5:7878"));
        assert!(!a.host_ok("127.0.0.1"));
        let lan = Auth::new("t".into(), 7878, Some("192.168.1.5".parse().unwrap()));
        assert!(
            lan.host_ok("192.168.1.5:7878") && !lan.host_ok("192.168.1.6:7878") && !lan.host_ok("evil.example:7878")
        );
    }

    #[test]
    fn sign_in_lands_only_on_this_board() {
        assert_eq!(landing(Some("/docs?path=/w/a.md")), "/docs?path=/w/a.md");
        for bad in ["//evil.example/x", "https://evil.example", "/\\evil.example", "docs", "/a\r\nSet-Cookie: x"] {
            assert_eq!(landing(Some(bad)), "/", "{bad}");
        }
        assert_eq!(landing(None), "/");
    }

    #[test]
    fn cookie() {
        let a = Auth::new("abc".into(), 1, None);
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, "x=1; loom_token=abc".parse().unwrap());
        assert!(a.cookie_ok(&h));
        h.insert(header::COOKIE, "loom_token=abd".parse().unwrap());
        assert!(!a.cookie_ok(&h));
        assert!(a.set_cookie().contains("HttpOnly; SameSite=Strict"));
    }
}
