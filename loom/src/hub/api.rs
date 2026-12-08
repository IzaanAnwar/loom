//! The hub's HTTP API. Laptops call `/hub/v1/*` with a bearer laptop token; people call `/hub/api/*` from the team
//! board with a signed-in cookie. Everything else is refused: no token, a revoked one or a wrong one is 401.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model::*;
use super::{HubState, board, cards, charts, insights, oidc, story};
use crate::clock::Ts;
use crate::domain::team::{Envelope, Pulled};
use crate::error::{Error, ErrorCode, Result};

/// The most envelopes or facts one call takes or returns.
pub const BATCH_MAX: usize = 1_000;
/// The biggest fact's data a laptop may send.
pub const FACT_DATA_MAX: usize = 4_096;
const COOKIE: &str = "loom_hub";
/// F-71: the sign-in in flight, bound to the browser that started it (its state, HttpOnly, ten minutes).
const LOGIN_COOKIE: &str = "loom_hub_login";
const LOGIN_SECS: u64 = 600;
/// CER-746: the hub page a sign-in returns to, kept beside the login cookie and checked again when read.
const NEXT_COOKIE: &str = "loom_hub_next";
const SESSION_HOURS: u64 = 12;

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
            eprintln!("loom hub: {}", self.0.message);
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

fn cookie_value(headers: &HeaderMap) -> Option<String> {
    cookie_named(headers, COOKIE)
}

fn cookie_named(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get_all(header::COOKIE).iter().filter_map(|h| h.to_str().ok()).flat_map(|h| h.split(';')).find_map(|c| {
        let (k, v) = c.trim().split_once('=')?;
        (k == name && !v.is_empty() && v.len() < 200).then(|| v.to_string())
    })
}

/// The signed-in person of a board request; a write must also come from the hub's own origin.
pub(super) async fn person(s: &HubState, headers: &HeaderMap, write: bool) -> Result<Option<String>> {
    if write {
        let origin = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok());
        if origin != Some(s.origin().as_str()) {
            return Err(Error::refused("cross-origin write refused"));
        }
    }
    let Some(c) = cookie_value(headers) else { return Ok(None) };
    let (db, now) = (s.db.clone(), s.now());
    blocking(move || db.web_session(&super::http::sha256_hex(&c), now)).await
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
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    Ok(Json(json!({"person": p, "prefix": s.cfg.prefix})).into_response())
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
        rows.push((e.id.clone(), e.from.person.clone(), e.to.person.clone(), serde_json::to_string(e).map_err(Error::from)?));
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
        out.push(if x.is_object() { x.get("url").and_then(Value::as_str).unwrap_or("") } else { x.as_str().unwrap_or("") });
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
        let row = Reservation { kind: r.kind, repo: r.repo.clone(), key, person_id: p.clone(), branch: r.branch, at: now };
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

/// F-70: one reservation per thing however it is written: a migration number as its number (`01` is `1`), an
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

// ---- people (the team board)

pub async fn me(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    let db = s.db.clone();
    let row = blocking(move || db.person(&p)).await?;
    Ok(Json(row).into_response())
}

/// CER-632: who and where an outcome can go: the people on the hub and the repos outcomes and facts name.
pub async fn directory(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    let out = blocking(move || {
        let people: Vec<Value> = db.people()?.into_iter().map(|p| json!({"id": p.id, "name": p.name})).collect();
        let mut repos: Vec<String> = db
            .outcomes(now.minus(std::time::Duration::from_secs(90 * 86_400)))?
            .into_iter()
            .filter_map(|o| o.repo)
            .chain(db.reservations(None)?.into_iter().map(|r| r.repo))
            .collect();
        repos.sort();
        repos.dedup();
        Ok(json!({"people": people, "repos": repos}))
    })
    .await?;
    Ok(Json(out).into_response())
}

pub async fn team_board(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || board::board(&*db, now)).await?).into_response())
}

/// CER-638: a new card (`CardCreate`), landing on its assignee's laptop as an item.
pub async fn new_outcome(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(n): Json<cards::CardInput>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now, prefix) = (s.db.clone(), s.now(), s.cfg.prefix.clone());
    let c = blocking(move || cards::create(&*db, &prefix, &p, n, now)).await?;
    if c.jira_wanted {
        s.wake_jira();
    }
    Ok((StatusCode::CREATED, Json(c)).into_response())
}

#[derive(Deserialize)]
pub struct Assign {
    assignee: Option<String>,
}

pub async fn assign(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(a): Json<Assign>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    let c = blocking(move || cards::assign(&*db, &p, &id, a.assignee, now)).await?;
    Ok(Json(c).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Split {
    modules: Vec<cards::CardInput>,
    /// CER-646: one Jira story per module, made by the hub's Jira sync.
    #[serde(default)]
    jira_stories: bool,
}

/// CER-638: a feature's modules, each a card of its own.
pub async fn split(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Split>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now, prefix) = (s.db.clone(), s.now(), s.cfg.prefix.clone());
    let made = blocking(move || cards::split(&*db, &prefix, &p, &id, b.modules, b.jira_stories, now)).await?;
    s.wake_jira();
    Ok((StatusCode::CREATED, Json(made)).into_response())
}

/// CER-646: a laptop's agent splits a card it planned (`loom link split`), as the laptop's person.
pub async fn laptop_split(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<Split>,
) -> ApiResult<Response> {
    let p = need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now, prefix) = (s.db.clone(), s.now(), s.cfg.prefix.clone());
    let made = blocking(move || cards::split(&*db, &prefix, &p, &id, b.modules, b.jira_stories, now)).await?;
    s.wake_jira();
    Ok((StatusCode::CREATED, Json(made)).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommentBody {
    body: String,
}

/// CER-646: a comment on a card, as the signed-in person.
pub async fn comment(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<CommentBody>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    let c = blocking(move || story::comment(&*db, &p, &id, &b.body, now)).await?;
    Ok((StatusCode::CREATED, Json(c)).into_response())
}

/// CER-646: its author edits a comment.
pub async fn edit_comment(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((id, cid)): Path<(String, String)>,
    Json(b): Json<CommentBody>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || story::edit_comment(&*db, &p, &id, &cid, &b.body, now)).await?).into_response())
}

/// CER-646: its author deletes a comment.
pub async fn delete_comment(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((id, cid)): Path<(String, String)>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || story::delete_comment(&*db, &p, &id, &cid, now)).await?).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinkBody {
    kind: story::LinkKind,
    card: String,
}

/// CER-646: links a card to another (blocks, blocked by, relates to); both show it.
pub async fn link(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(b): Json<LinkBody>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    if b.card.is_empty() || b.card.len() > 64 {
        return Err(Error::usage("a link names the other card, such as TEAM-12").into());
    }
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || story::link(&*db, &p, &id, b.kind, &b.card, now)).await?).into_response())
}

pub async fn unlink(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path((id, other)): Path<(String, String)>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || story::unlink(&*db, &p, &id, &other, now)).await?).into_response())
}

/// The most texts one render call takes, and the longest text.
const RENDER_MAX: usize = 600;
const RENDER_TEXT_MAX: usize = 64 * 1024;

/// CER-646: card words and comments as sanitised HTML (the laptop board's renderer), for signed-in people.
pub async fn render(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(req): Json<crate::domain::input::RenderRequest>,
) -> ApiResult<Response> {
    need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    if req.items.len() > RENDER_MAX || req.items.iter().any(|i| i.text.len() > RENDER_TEXT_MAX) {
        return Err(Error::usage(format!("render takes at most {RENDER_MAX} texts of up to 64 KB")).into());
    }
    let out: Vec<crate::domain::input::RenderedText> = req
        .items
        .iter()
        .map(|i| crate::domain::input::RenderedText {
            html: crate::server::markdown::render(&i.text),
            preview: i.cut.and_then(|n| crate::server::markdown::cut(&i.text, n)).map(crate::server::markdown::render),
        })
        .collect();
    Ok(Json(out).into_response())
}

pub async fn preview(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(req): Json<crate::domain::input::PreviewRequest>,
) -> ApiResult<Response> {
    need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    if req.body_md.len() > RENDER_TEXT_MAX {
        return Err(Error::usage("a preview is at most 64 KB").into());
    }
    Ok(Json(crate::domain::input::Preview { html: crate::server::markdown::render(&req.body_md) }).into_response())
}

/// CER-638: changes a card's fields; `pause: null` resumes it.
pub async fn edit(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(e): Json<cards::CardEdit>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    // An ask, or a key linked by hand (its story gets the hub's section), runs the Jira sync now.
    let asks = e.jira_story == Some(true) || matches!(e.jira_key, Some(Some(_)));
    let c = blocking(move || cards::edit(&*db, &p, &id, e, now)).await?;
    if asks {
        s.wake_jira();
    }
    Ok(Json(c).into_response())
}

/// CER-638: the commitment board.
pub async fn hub_cards(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || cards::board(&*db, now)).await?).into_response())
}

/// CER-746: the same board for a laptop token (`loom hub cards`), read-only.
pub async fn laptop_cards(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    need!(laptop(&s, &headers).await?, "a laptop token is required (Authorization: Bearer)");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || cards::board(&*db, now)).await?).into_response())
}

/// CER-646: one card with its whole history and its comments, read when its panel opens.
pub async fn card_story(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    Ok(Json(blocking(move || story::story(&*db, &id, now)).await?).into_response())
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

/// CER-640: the team's Insights by week (`HubInsights`).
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

pub async fn tokens(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, false).await?, "not signed in: /hub/login");
    let db = s.db.clone();
    Ok(Json(blocking(move || db.tokens_of(&p)).await?).into_response())
}

#[derive(Deserialize)]
pub struct NewToken {
    name: String,
}

pub async fn new_token(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(n): Json<NewToken>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    let (row, raw) = blocking(move || super::issue_token(&*db, &p, &n.name, now)).await?;
    // The token is shown once, here; the hub keeps only its hash.
    Ok((StatusCode::CREATED, Json(json!({"token": raw, "id": row.id, "name": row.name}))).into_response())
}

pub async fn revoke_token(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let p = need!(person(&s, &headers, true).await?, "not signed in: /hub/login");
    let (db, now) = (s.db.clone(), s.now());
    let done = blocking(move || db.revoke_token(&p, &id, now)).await?;
    Ok(Json(json!({"revoked": done})).into_response())
}

// ---- sign-in

/// CER-746: a hub page path a sign-in may return to: under `/hub/`, never another site, an API or the sign-in
/// itself. Anything else is None (the caller goes to `/hub`).
pub fn safe_next(raw: &str) -> Option<&str> {
    let rest = raw.strip_prefix("/hub/")?;
    let plain = raw.bytes().all(|b| b.is_ascii_alphanumeric() || b"/-_.~@".contains(&b));
    let first = rest.split('/').next().unwrap_or("");
    let reserved = ["api", "v1", "login", "callback", "logout"].contains(&first);
    (plain && !rest.is_empty() && !raw.contains("//") && !raw.contains("..") && !reserved).then_some(raw)
}

#[derive(Deserialize)]
pub struct LoginQuery {
    next: Option<String>,
}

pub async fn login(State(s): State<Arc<HubState>>, Query(q): Query<LoginQuery>) -> ApiResult<Response> {
    let Some(cfg) = s.cfg.oidc.clone() else {
        return Err(Error::refused("this hub has no sign-in provider: start it with --oidc-issuer and --oidc-client-id").into());
    };
    let (db, now) = (s.db.clone(), s.now());
    let secure = cfg.public_url.starts_with("https://");
    let (url, state) = blocking(move || {
        let ep = oidc::discover(&cfg)?;
        let (state, nonce, verifier) = (super::random(24)?, super::random(24)?, super::random(48)?);
        db.put_login_state(&state, &nonce, &verifier, now.plus(std::time::Duration::from_secs(LOGIN_SECS)))?;
        Ok((oidc::authorize_url(&cfg, &ep, &state, &nonce, &verifier), state))
    })
    .await?;
    let cookie = format!(
        "{LOGIN_COOKIE}={state}; Path=/hub; HttpOnly; SameSite=Lax; Max-Age={LOGIN_SECS}{}",
        if secure { "; Secure" } else { "" }
    );
    let next = match q.next.as_deref().and_then(safe_next) {
        Some(n) => format!(
            "{NEXT_COOKIE}={n}; Path=/hub; HttpOnly; SameSite=Lax; Max-Age={LOGIN_SECS}{}",
            if secure { "; Secure" } else { "" }
        ),
        None => format!("{NEXT_COOKIE}=; Path=/hub; HttpOnly; SameSite=Lax; Max-Age=0"),
    };
    Ok((AppendHeaders([(header::SET_COOKIE, cookie), (header::SET_COOKIE, next)]), Redirect::to(&url)).into_response())
}

#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    state: Option<String>,
}

/// F-76: every callback answer, success or refusal, ends the sign-in in flight: the login cookie goes.
pub async fn callback(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Query(c): Query<Callback>,
) -> Response {
    let mut res = match finish_sign_in(s, headers, c).await {
        Ok(r) => r,
        Err(e) => e.into_response(),
    };
    for name in [LOGIN_COOKIE, NEXT_COOKIE] {
        let done = format!("{name}=; Path=/hub; HttpOnly; SameSite=Lax; Max-Age=0");
        if let Ok(v) = axum::http::HeaderValue::from_str(&done) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res
}

async fn finish_sign_in(s: Arc<HubState>, headers: HeaderMap, c: Callback) -> ApiResult<Response> {
    let (Some(cfg), Some(code), Some(state)) = (s.cfg.oidc.clone(), c.code, c.state) else {
        return Ok(unauthorized("sign-in refused"));
    };
    // F-71: only the browser that started this sign-in may finish it; checked before the code is traded.
    let bound = cookie_named(&headers, LOGIN_COOKIE).is_some_and(|v| constant_eq(v.as_bytes(), state.as_bytes()));
    if !bound {
        return Ok(unauthorized("sign-in refused: start it again from /hub/login in this browser"));
    }
    let back = cookie_named(&headers, NEXT_COOKIE).filter(|n| safe_next(n).is_some()).unwrap_or_else(|| "/hub".into());
    let (db, now) = (s.db.clone(), s.now());
    let secure = s.cfg.oidc.as_ref().is_some_and(|o| o.public_url.starts_with("https://"));
    let raw = blocking(move || {
        let (_nonce, verifier) =
            db.take_login_state(&state, now)?.ok_or_else(|| Error::refused("the sign-in expired or was used"))?;
        let ep = oidc::discover(&cfg)?;
        let who = oidc::finish(&cfg, &ep, &code, &verifier)?;
        let p = super::admit(&*db, &cfg, &who, now)?;
        let raw = super::random(32)?;
        db.put_web_session(&super::http::sha256_hex(&raw), &p.id, now.plus(std::time::Duration::from_secs(SESSION_HOURS * 3600)))?;
        Ok(raw)
    })
    .await?;
    let cookie = format!(
        "{COOKIE}={raw}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{}",
        SESSION_HOURS * 3600,
        if secure { "; Secure" } else { "" }
    );
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to(&back)).into_response())
}

pub async fn logout(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    if let Some(c) = cookie_value(&headers) {
        let db = s.db.clone();
        blocking(move || db.drop_web_session(&super::http::sha256_hex(&c))).await?;
    }
    let cookie = format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0");
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({"signed_out": true}))).into_response())
}

/// Compares without stopping at the first difference.
fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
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
