//! The hub's HTTP API. Laptops and the desktop app call `/hub/v1/*` with a bearer laptop token. Everything else is
//! refused: no token, a revoked one or a wrong one is 401.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model::*;
use super::{HubState, board, cards, charts, insights};
use crate::clock::Ts;
use crate::domain::team::{Envelope, Pulled};
use crate::error::{Error, ErrorCode, Result};

/// The most envelopes or facts one call takes or returns.
pub const BATCH_MAX: usize = 1_000;
/// The biggest fact's data a laptop may send.
pub const FACT_DATA_MAX: usize = 4_096;

pub struct ApiError(Error);

impl From<Error> for ApiError {
    fn from(e: Error) -> ApiError {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self.0.code {
            ErrorCode::Usage | ErrorCode::NotFound => StatusCode::BAD_REQUEST,
            ErrorCode::Refused => StatusCode::FORBIDDEN,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        if status == StatusCode::INTERNAL_SERVER_ERROR {
            crate::errln!("loom hub: {}", self.0.message);
        }
        (status, Json(json!({"error": {"message": self.0.message}}))).into_response()
    }
}

pub(super) type ApiResult<T> = std::result::Result<T, ApiError>;

pub(super) fn unauthorized(why: &str) -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": why}}))).into_response()
}

/// Runs a store call off the async workers.
/// A fact's text as the credential check reads it: one `key: value` line per string, not the JSON on one line, where
/// quotes and commas glue a title's last word to the next field and look like a password.
fn as_lines(v: &Value) -> String {
    fn walk(key: &str, v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => out.push(if key.is_empty() { s.clone() } else { format!("{key}: {s}") }),
            Value::Array(a) => a.iter().for_each(|x| walk(key, x, out)),
            Value::Object(m) => m.iter().for_each(|(k, x)| walk(k, x, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    walk("", v, &mut out);
    out.join("\n")
}

pub(super) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| Error::internal(e.to_string()))?
}

/// The person a laptop's bearer token belongs to; None for no, a revoked or an unknown token.
async fn laptop(s: &HubState, headers: &HeaderMap) -> Result<Option<String>> {
    Ok(laptop_token(s, headers).await?.map(|t| t.person_id))
}

/// The live laptop token a request carries.
pub(super) async fn laptop_token(s: &HubState, headers: &HeaderMap) -> Result<Option<LaptopToken>> {
    let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| t.starts_with(super::TOKEN_PREFIX) && t.len() < 200)
        .map(str::to_string)
    else {
        return Ok(None);
    };
    let (db, now) = (s.db.clone(), s.now());
    blocking(move || db.use_token(&super::http::sha256_hex(&raw), now)).await
}

macro_rules! need {
    ($e:expr, $why:expr) => {
        match $e {
            Some(p) => p,
            None => return Ok(unauthorized($why)),
        }
    };
}

// ---- laptops

pub async fn whoami(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    let t = need!(laptop_token(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    Ok(Json(json!({"person": t.person_id, "prefix": s.cfg.prefix, "token": t.id})).into_response())
}

pub async fn send(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(envelopes): Json<Vec<Envelope>>,
) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    if envelopes.len() > BATCH_MAX {
        return Err(Error::usage(format!("at most {BATCH_MAX} envelopes per call")).into());
    }
    // Every recipient must be a person on this hub (round 7): mail for nobody is refused, per envelope, with a
    // reason the laptop keeps, never acknowledged and kept forever.
    let (db, tos) = (s.db.clone(), envelopes.iter().map(|e| e.to.person.clone()).collect::<Vec<_>>());
    let unknown: Vec<String> = blocking(move || {
        let mut out = Vec::new();
        for t in tos {
            if !out.contains(&t) && db.person(&t)?.is_none() {
                out.push(t);
            }
        }
        Ok(out)
    })
    .await?;
    let mut rows = Vec::new();
    for e in &envelopes {
        e.check()?;
        if e.from.person != p {
            return Err(Error::refused(format!("{p}'s laptop sends only as {p}, not as {}", e.from.person)).into());
        }
        if unknown.contains(&e.to.person) {
            return Err(Error::usage(format!("envelope {}: no person {} on this hub", e.id, e.to.person)).into());
        }
        rows.push((
            e.id.clone(),
            e.from.person.clone(),
            e.to.person.clone(),
            serde_json::to_string(e).map_err(Error::from)?,
        ));
    }
    let acks: Vec<Envelope> = envelopes.iter().filter(|e| super::accepts_handoff(e)).cloned().collect();
    let (db, now) = (s.db.clone(), s.now());
    let added = blocking(move || {
        // Only an accept stored now moves an outcome: a resent batch never moves it again.
        let mut fresh = Vec::new();
        for ack in acks {
            if db.envelope(&ack.id)?.is_none() {
                fresh.push(ack);
            }
        }
        let n = db.insert_envelopes(&rows, now)?;
        for ack in &fresh {
            super::reassign_on_accept(&*db, ack, now)?;
        }
        Ok(n)
    })
    .await?;
    Ok(Json(json!({"accepted": envelopes.len(), "new": added})).into_response())
}

#[derive(Deserialize)]
pub struct After {
    after: Option<String>,
}

pub async fn pull(State(s): State<Arc<HubState>>, headers: HeaderMap, Query(q): Query<After>) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let after: i64 = match q.after.as_deref() {
        Some(c) => c.parse().map_err(|_| Error::usage(format!("{c:?} is not a cursor of this hub")))?,
        None => 0,
    };
    let db = s.db.clone();
    let (rows, last) = blocking(move || db.envelopes_for(&p, after, BATCH_MAX)).await?;
    let envelopes: Vec<Envelope> = rows.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
    Ok(Json(Pulled { envelopes, cursor: Some(last.to_string()) }).into_response())
}

pub async fn facts(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(mut facts): Json<Vec<Fact>>,
) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    if facts.len() > BATCH_MAX {
        return Err(Error::usage(format!("at most {BATCH_MAX} facts per call")).into());
    }
    for f in &mut facts {
        // The hub keeps only the kinds it knows, whatever a laptop's rules let out (refuse by default).
        if !super::FACT_KINDS.contains(&f.kind.as_str()) {
            return Err(Error::refused(format!("the hub takes no {:?} facts", f.kind)).into());
        }
        if f.id.is_empty() || f.id.len() > 64 || f.data.to_string().len() > FACT_DATA_MAX {
            return Err(Error::usage("a fact has an id of up to 64 characters and at most 4 KB of data").into());
        }
        let key = f.data.get("key").and_then(Value::as_str);
        if f.kind.starts_with(cards::SNAP_PREFIX) && key.is_none_or(|k| k.is_empty() || k.len() > 200) {
            return Err(Error::usage("a snapshot fact names what it is of (data.key, up to 200 characters)").into());
        }
        if let Some(what) = crate::domain::mask::credential_in(&as_lines(&f.data)) {
            return Err(Error::refused(format!("a fact looks like it carries a credential ({what})")).into());
        }
        if let Some(bad) = pr_links(&f.data).into_iter().find(|u| !safe_link(u)) {
            return Err(Error::usage(format!("a PR link is an https:// URL, not {:?}", cut(bad, 80))).into());
        }
        f.person_id = p.clone();
    }
    let (db, now) = (s.db.clone(), s.now());
    let added = blocking(move || {
        let n = db.insert_facts(&facts)?;
        let mut touched: Vec<String> = facts.iter().filter_map(|f| f.outcome_id.clone()).collect();
        touched.sort();
        touched.dedup();
        board::settle(&*db, &touched, now)?;
        Ok(n)
    })
    .await?;
    Ok(Json(json!({"new": added})).into_response())
}

/// Every PR link a fact carries: `data.pr`, and `data.prs` as URLs or as rows with a `url`. Anything else there is
/// no link (a non-string comes back empty, so it is refused too).
fn pr_links(data: &Value) -> Vec<&str> {
    let mut out: Vec<&str> = data.get("pr").map(|v| v.as_str().unwrap_or("")).into_iter().collect();
    for x in data.get("prs").and_then(Value::as_array).into_iter().flatten() {
        out.push(if x.is_object() {
            x.get("url").and_then(Value::as_str).unwrap_or("")
        } else {
            x.as_str().unwrap_or("")
        });
    }
    out
}

/// A link the board may render: https:// with a host, and no whitespace or control characters.
fn safe_link(u: &str) -> bool {
    u.strip_prefix("https://").is_some_and(|rest| {
        !rest.is_empty() && !rest.starts_with('/') && !u.chars().any(|c| c.is_whitespace() || c.is_control())
    })
}

fn cut(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

pub async fn my_outcomes(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let db = s.db.clone();
    let rows = blocking(move || {
        let mut os = db.outcomes_of(&p)?;
        os.retain(|outcome| outcome.id.parse::<crate::contract::SharedId>().is_err());
        for o in &mut os {
            o.card = db.card(&o.id)?;
        }
        Ok(os)
    })
    .await?;
    Ok(Json(rows).into_response())
}

#[derive(Deserialize)]
pub struct ReserveReq {
    kind: ReservationKind,
    repo: String,
    /// A migration number, or an area (a top folder); for a migration with no key, the next free number.
    key: Option<String>,
    branch: Option<String>,
}

pub async fn reserve(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(r): Json<ReserveReq>,
) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    if r.repo.is_empty() || r.repo.len() > 100 || r.key.as_ref().is_some_and(|k| k.is_empty() || k.len() > 200) {
        return Err(Error::usage("a reservation names a repo and a key").into());
    }
    let (db, now) = (s.db.clone(), s.now());
    let out = blocking(move || {
        let key = match (&r.key, r.kind) {
            (Some(k), kind) => canonical_key(kind, k)?,
            (None, ReservationKind::Migration) => (db.max_migration(&r.repo)?.unwrap_or(0) + 1).to_string(),
            (None, ReservationKind::Area) => return Err(Error::usage("an area reservation names its area")),
        };
        let row =
            Reservation { kind: r.kind, repo: r.repo.clone(), key, person_id: p.clone(), branch: r.branch, at: now };
        Ok(match db.reserve(&row)? {
            None => json!({"taken": true, "reservation": row}),
            Some(h) if h.person_id == p => json!({"taken": true, "reservation": h}),
            Some(h) => json!({"taken": false, "held_by": h}),
        })
    })
    .await?;
    let status = if out["taken"] == json!(true) { StatusCode::OK } else { StatusCode::CONFLICT };
    Ok((status, Json(out)).into_response())
}

/// One reservation per thing however it is written: a migration number as its number (`01` is `1`), an
/// area without surrounding slashes.
pub fn canonical_key(kind: ReservationKind, key: &str) -> Result<String> {
    let k = key.trim();
    match kind {
        ReservationKind::Migration => k
            .parse::<u64>()
            .ok()
            .filter(|_| !k.is_empty() && k.chars().all(|c| c.is_ascii_digit()))
            .map(|n| n.to_string())
            .ok_or_else(|| Error::usage("a migration reservation's key is its number")),
        ReservationKind::Area => {
            let a = k.trim_matches('/');
            if a.is_empty() || a.len() > 200 {
                return Err(Error::usage("an area reservation names its area"));
            }
            Ok(a.to_string())
        }
    }
}

#[derive(Deserialize)]
pub struct ReleaseReq {
    kind: ReservationKind,
    repo: String,
    key: String,
}

pub async fn release(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(r): Json<ReleaseReq>,
) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let db = s.db.clone();
    let key = canonical_key(r.kind, &r.key)?;
    let gone = blocking(move || db.release(r.kind, &r.repo, &key, &p)).await?;
    Ok(Json(json!({"released": gone})).into_response())
}

// ---- the shared board for laptops and the desktop app

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Split {
    modules: Vec<cards::CardInput>,
    /// One Jira story per module, made by the hub's Jira sync.
    #[serde(default)]
    jira_stories: bool,
}

/// A laptop's agent splits a card it planned (`loom link split`), as the laptop's person.
pub async fn laptop_split(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Split>,
) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now, prefix) = (s.db.clone(), s.now(), s.cfg.prefix.clone());
    let made = blocking(move || {
        // A shared id (what `loom hub cards` shows) names the card behind that shared item.
        let card = match id.parse::<crate::contract::SharedId>() {
            Ok(shared) => db.shared_outcome(shared)?.ok_or_else(|| Error::not_found("shared item", &id))?,
            Err(_) => id,
        };
        cards::split(&*db, &prefix, &p, &card, b.modules, b.jira_stories, now)
    })
    .await?;
    s.wake_jira();
    Ok((StatusCode::CREATED, Json(made)).into_response())
}

/// The same board for a laptop token (`loom hub cards`), read-only.
pub async fn laptop_cards(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || cards::board(&*db, now)).await?).into_response())
}

pub async fn overview(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || cards::overview(&*db, now)).await?).into_response())
}

pub async fn people(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || cards::people(&*db, now)).await?).into_response())
}

#[derive(Deserialize)]
pub struct Window {
    days: Option<u64>,
    day: Option<String>,
}

pub async fn team_insights(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(w): Query<Window>,
) -> ApiResult<Response> {
    need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now) = (s.db.clone(), s.now());
    let days = w.days.unwrap_or(30).clamp(1, 365);
    let since = now.minus(std::time::Duration::from_secs(days * 86_400));
    Ok(Json(blocking(move || insights::insights(&*db, since, now)).await?).into_response())
}

#[derive(Deserialize)]
pub struct Weeks {
    weeks: Option<u32>,
}

/// The team's Insights by week (`HubInsights`).
pub async fn charts(State(s): State<Arc<HubState>>, headers: HeaderMap, Query(w): Query<Weeks>) -> ApiResult<Response> {
    need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || charts::charts(&*db, now, w.weeks.unwrap_or(12))).await?).into_response())
}

pub async fn daily(State(s): State<Arc<HubState>>, headers: HeaderMap, Query(w): Query<Window>) -> ApiResult<Response> {
    need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now) = (s.db.clone(), s.now());
    let start: Ts = match w.day.as_deref() {
        Some(d) => format!("{d}T00:00:00Z").parse().map_err(|_| Error::usage(format!("{d:?} is no YYYY-MM-DD day")))?,
        None => format!("{}T00:00:00Z", &now.to_string()[..10]).parse()?,
    };
    Ok(Json(blocking(move || insights::daily(&*db, start)).await?).into_response())
}

pub async fn health() -> Json<Value> {
    Json(json!({"ok": true}))
}

#[cfg(test)]
mod fact_text_tests {
    use super::as_lines;
    use serde_json::json;

    #[test]
    fn a_title_ending_in_a_pr_ref_is_no_credential() {
        let data = json!({"title": "Homepage says what we sell: plain headline, product cards with prices that go straight to login (landing#139)", "horizon": "next", "state": "todo"});
        assert!(crate::domain::mask::credential_in(&data.to_string()).is_some(), "the old check read the JSON line");
        assert_eq!(crate::domain::mask::credential_in(&as_lines(&data)), None);
    }

    #[test]
    fn a_real_login_and_password_is_still_caught() {
        let data = json!({"note": "login for QA owner@example.test Fake9#pass"});
        assert!(crate::domain::mask::credential_in(&as_lines(&data)).is_some());
    }
}
