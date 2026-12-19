//! The labels `loom work rekey` gave items, at the board's door (`item_key::Labels`). In: a label in an item route's
//! id segment, an item query field or an item field of a JSON body names its item by its created id; a docs path or
//! a title stays as sent. Out: every JSON answer names each moved item by its label now.

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use super::Shared;
use crate::domain::item_key::{ITEM_FIELDS, Labels};
use crate::error::Error;

/// The routes whose next path segment is an item id (`/api/work/{id}/…`).
const ITEM_ROUTES: &[&str] = &["/api/work/", "/api/epics/", "/api/plans/", "/api/room/threads/"];
/// The largest JSON body read: the board's requests are small.
const BODY_LIMIT: usize = 4 << 20;

pub async fn labeled(State(s): State<Shared>, req: Request, next: Next) -> Response {
    let labels = match s.db.read(|r, _| Labels::load(r)).await {
        Ok(l) if !l.is_empty() => l,
        _ => return next.run(req).await,
    };
    let req = match inbound(&labels, req).await {
        Ok(req) => req,
        Err(e) => return super::api::ApiError(e).into_response(),
    };
    outbound(&labels, next.run(req).await).await
}

async fn inbound(labels: &Labels, mut req: Request) -> Result<Request, Error> {
    if let Some(uri) = item_uri(labels, req.uri()) {
        *req.uri_mut() = uri;
    }
    if !is_json(req.headers()) {
        return Ok(req);
    }
    let (mut parts, body) = req.into_parts();
    let bytes = to_bytes(body, BODY_LIMIT).await.map_err(|e| Error::usage(format!("request body: {e}")))?;
    let bytes = match serde_json::from_slice::<Value>(&bytes) {
        Ok(mut v) => {
            labels.resolve_fields(&mut v);
            parts.headers.remove(header::CONTENT_LENGTH);
            Bytes::from(serde_json::to_vec(&v).map_err(|e| Error::internal(e.to_string()))?)
        }
        Err(_) => bytes,
    };
    Ok(Request::from_parts(parts, Body::from(bytes)))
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

/// `uri` with a label as its item's created id in an item route's id segment and in `ITEM_FIELDS` query fields;
/// `None` when nothing named a label.
fn item_uri(labels: &Labels, uri: &Uri) -> Option<Uri> {
    let path = uri.path();
    let mut new_path = None;
    for route in ITEM_ROUTES {
        if let Some(rest) = path.strip_prefix(route) {
            let (seg, tail) = rest.split_once('/').map_or((rest, ""), |(s, t)| (s, t));
            let item = labels.item(seg);
            if item != seg {
                let tail = if tail.is_empty() { String::new() } else { format!("/{tail}") };
                new_path = Some(format!("{route}{item}{tail}"));
            }
            break;
        }
    }
    let mut new_query = None;
    if let Some(q) = uri.query() {
        let mut changed = false;
        let pairs: Vec<String> = q
            .split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, v)) if ITEM_FIELDS.contains(&k) => {
                    let item = labels.item(v);
                    changed |= item != v;
                    format!("{k}={item}")
                }
                _ => pair.to_string(),
            })
            .collect();
        if changed {
            new_query = Some(pairs.join("&"));
        }
    }
    if new_path.is_none() && new_query.is_none() {
        return None;
    }
    let path = new_path.as_deref().unwrap_or(path);
    let target = match new_query.as_deref().or(uri.query()) {
        Some(q) => format!("{path}?{q}"),
        None => path.to_string(),
    };
    target.parse().ok()
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(';').next().is_some_and(|t| t.trim() == "application/json"))
}
