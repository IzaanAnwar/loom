//! CER-477: the guest routes. A guest sends its token as `Authorization: Bearer`; these routes take nothing else,
//! and the guard refuses a bearer token on every other route. `/guest` is a static page that reads the token from
//! the URL fragment, so it never reaches a server log or a Referer.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

use super::Shared;
use super::api::{ApiError, ApiResult, Body};
use crate::domain::ops::guest;
use crate::error::{Error, ErrorBody};

const PAGE: &str = include_str!("guest.html");
const SCRIPT: &str = include_str!("guest.js");

/// Calls per token per window: the page polls every 10 s, so this leaves room for sending without allowing a flood.
const LIMIT: u32 = 60;
const WINDOW: Duration = Duration::from_secs(60);
/// Windows kept before the oldest are dropped (unknown tokens each get one).
const KEPT: usize = 256;

pub fn is_guest_path(path: &str) -> bool {
    matches!(path, "/guest" | "/guest.js") || path.starts_with("/api/guest/")
}

/// A fixed window per token hash.
#[derive(Default)]
pub struct Limiter(Mutex<HashMap<String, (Instant, u32)>>);

impl Limiter {
    pub fn allow(&self, key: &str, now: Instant) -> bool {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= KEPT && !map.contains_key(key) {
            map.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
        }
        let entry = map.entry(key.to_string()).or_insert((now, 0));
        if now.duration_since(entry.0) >= WINDOW {
            *entry = (now, 0);
        }
        entry.1 += 1;
        entry.1 <= LIMIT
    }
}

pub async fn page() -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Html(PAGE)).into_response()
}

pub async fn script() -> Response {
    ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], SCRIPT)
        .into_response()
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(ErrorBody { error: Error::refused(message) })).into_response()
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = v.trim().split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim().to_string())
}

/// Runs `f` as the guest holding the request's token: 401 without an active one, 429 past the limit.
async fn as_guest<T, F>(s: &Shared, headers: &HeaderMap, busy: bool, f: F) -> ApiResult<Response>
where
    T: serde::Serialize + Send + 'static,
    F: FnOnce(&mut dyn crate::store::Tx, &crate::domain::ops::Ctx) -> crate::error::Result<T> + Send + 'static,
{
    let Some(token) = bearer(headers) else {
        return Ok(refuse(StatusCode::UNAUTHORIZED, "send the guest token as `Authorization: Bearer <token>`"));
    };
    if !s.guests.allow(&guest::hash(&token), Instant::now()) {
        return Err(ApiError(Error::capacity("too many guest calls; wait a minute")));
    }
    match s.db.as_guest(token, busy, f).await? {
        Some(v) => Ok(Json(v).into_response()),
        None => Ok(refuse(StatusCode::UNAUTHORIZED, "this guest token is unknown, revoked or expired")),
    }
}

pub async fn room(State(s): State<Shared>, headers: HeaderMap) -> ApiResult<Response> {
    as_guest(&s, &headers, false, |tx, ctx| guest::room(&*tx, ctx)).await
}

pub async fn send(
    State(s): State<Shared>,
    headers: HeaderMap,
    Body(req): Body<guest::GuestPost>,
) -> ApiResult<Response> {
    let res = as_guest(&s, &headers, true, move |tx, ctx| guest::post(tx, ctx, req)).await?;
    Ok(if res.status() == StatusCode::OK { (StatusCode::CREATED, res).into_response() } else { res })
}

#[derive(Deserialize)]
pub struct ReadReq {
    /// Marks unread messages up to `M-<upto>`; every unread one without it.
    #[serde(default)]
    upto: Option<Upto>,
}

/// `upto` as the page has it: the number, or the id `M-n`.
#[derive(Deserialize)]
#[serde(untagged)]
enum Upto {
    Seq(i64),
    Id(String),
}

pub async fn read(State(s): State<Shared>, headers: HeaderMap, Body(req): Body<ReadReq>) -> ApiResult<Response> {
    let upto = match req.upto {
        None => None,
        Some(Upto::Seq(n)) => Some(n),
        Some(Upto::Id(id)) => Some(
            id.trim()
                .strip_prefix("M-")
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| ApiError(Error::usage(format!("upto is a message id (M-n), not {id:?}"))))?,
        ),
    };
    as_guest(&s, &headers, false, move |tx, ctx| Ok(serde_json::json!({ "marked": guest::mark_read(tx, ctx, upto)? })))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limit_resets_each_window() {
        let l = Limiter::default();
        let t0 = Instant::now();
        assert!((0..LIMIT).all(|_| l.allow("a", t0)));
        assert!(!l.allow("a", t0), "over the limit");
        assert!(l.allow("b", t0), "per token");
        assert!(l.allow("a", t0 + WINDOW), "a new window");
    }

    #[test]
    fn only_the_guest_paths_skip_the_cookie() {
        assert!(is_guest_path("/guest") && is_guest_path("/guest.js") && is_guest_path("/api/guest/room"));
        assert!(!is_guest_path("/api/room") && !is_guest_path("/guests") && !is_guest_path("/api/guestroom"));
    }

    #[test]
    fn bearer_parses_the_scheme_in_any_case() {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, "bearer loomg_abc".parse().unwrap());
        assert_eq!(bearer(&h).as_deref(), Some("loomg_abc"));
        h.insert(header::AUTHORIZATION, "Basic x".parse().unwrap());
        assert_eq!(bearer(&h), None);
    }
}
