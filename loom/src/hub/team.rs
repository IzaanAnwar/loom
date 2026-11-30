//! `POST /hub/v1/team` (CER-632): one exchange per link pass. A laptop hands over its live claims, the receipts of
//! envelopes it received, the envelopes whose receipts it wants and the teammates' items it waits on; it gets back
//! every other person's claims, who owns what on the team board, those receipts and those items' merge and ship
//! times. The hub signs the laptop in from its token, so a laptop speaks only for its own person.

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};

use super::HubState;
use super::api::{ApiResult, blocking, unauthorized};
use crate::domain::team::shared::{MAX_CLAIMS, MAX_DEPS, MAX_LIST, TeamState, TeamSync, check_session};
use crate::error::Error;

pub async fn exchange(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(mut req): Json<TeamSync>,
) -> ApiResult<Response> {
    let Some(raw) = headers
        .get(header::AUTHORIZATION)
        .and_then(|h| h.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| t.starts_with(super::TOKEN_PREFIX) && t.len() < 200)
        .map(str::to_string)
    else {
        return Ok(unauthorized("a laptop token is required (Authorization: Bearer)"));
    };
    if req.claims.as_ref().is_some_and(|c| c.len() > MAX_CLAIMS)
        || [req.receipts.len(), req.sent.len()].iter().any(|n| *n > MAX_LIST)
        || req.deps.len() > MAX_DEPS
    {
        return Err(Error::usage(format!(
            "at most {MAX_CLAIMS} claims, {MAX_DEPS} waits and {MAX_LIST} receipts or sent ids per exchange"
        ))
        .into());
    }
    // A receipt names the session it reached by room name, or none.
    for r in &mut req.receipts {
        if check_session(r.session.as_deref()).is_err() {
            r.session = None;
        }
    }
    for c in req.claims.iter().flatten() {
        c.check()?;
    }
    let (db, now) = (s.db.clone(), s.now());
    let state = blocking(move || {
        let Some(token) = db.use_token(&super::http::sha256_hex(&raw), now)? else { return Ok(None) };
        let me = token.person_id.clone();
        if let Some(claims) = &req.claims {
            db.put_team_claims(&token.id, &me, claims, now)?;
        }
        db.put_receipts(&me, &req.receipts)?;
        let since = now.minus(crate::domain::ops::claim::CLAIM_TTL);
        Ok(Some(TeamState {
            claims: db.team_claims(&me, since)?,
            owners: db.team_owners()?,
            receipts: db.receipts_for(&me, &req.sent)?,
            deps: db.dep_states(&req.deps)?,
        }))
    })
    .await?;
    match state {
        Some(st) => Ok(Json(st).into_response()),
        None => Ok(unauthorized("this laptop token is unknown or revoked")),
    }
}
