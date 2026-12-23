//! The labels `loom work rekey` gave items, at the board's door (`item_key::Labels`): every JSON answer names each
//! moved item by its label now. Requests pass as sent; whatever names an item is read as one where it is looked
//! up (`store::label::resolve`).

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use super::Shared;
use crate::domain::item_key::Labels;
use crate::error::Error;

pub async fn labeled(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let labels = match s.db.read(|r, _| Labels::load(r)).await {
        Ok(l) if !l.is_empty() => l,
        _ => return next.run(req).await,
    };
    outbound(&labels, next.run(req).await).await
}

async fn outbound(labels: &Labels, res: Response) -> Response {
    if !is_json(res.headers()) {
        return res;
    }
    let (mut parts, body) = res.into_parts();
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return super::api::ApiError(Error::internal("an answer could not be read")).into_response();
    };
    let Ok(mut v) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, Body::from(bytes));
    };
    labels.json(&mut v);
    parts.headers.remove(header::CONTENT_LENGTH);
    let out = serde_json::to_vec(&v).map(Body::from).unwrap_or_else(|_| Body::from(bytes));
    Response::from_parts(parts, out)
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().is_some_and(|t| t.trim() == "application/json"))
}
