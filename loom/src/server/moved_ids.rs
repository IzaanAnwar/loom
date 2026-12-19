//! An id `loom work rekey` moved, in a request's path or query, is rewritten to its item's id now before routing,
//! so every route (`/api/work/{id}`, `?work=`, a room thread) reads the item an old link or bookmark names.

use axum::extract::{Request, State};
use axum::http::Uri;
use axum::middleware::Next;
use axum::response::Response;

use super::Shared;
use crate::domain::item_key::{ItemKeys, resolve_target};

pub async fn rewrite(State(s): State<Shared>, mut req: Request, next: Next) -> Response {
    let Some(target) = req.uri().path_and_query().map(|p| p.as_str().to_string()).filter(|t| may_name_item(t)) else {
        return next.run(req).await;
    };
    let now = s.db.read(move |r, ctx| resolve_target(r, &ItemKeys::load(ctx.cfg, r)?, &target)).await;
    if let Ok(Some(now)) = now
        && let Ok(uri) = now.parse::<Uri>()
    {
        *req.uri_mut() = uri;
    }
    next.run(req).await
}

/// Whether a part of `target` could be an item id (a letter, then `-` and a digit somewhere): most requests name
/// none and skip the read.
fn may_name_item(target: &str) -> bool {
    target.split(['/', '?', '&', '=', ',']).any(|part| {
        part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && part.split_once('-').is_some_and(|(_, n)| n.as_bytes().first().is_some_and(u8::is_ascii_digit))
    })
}
