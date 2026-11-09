use std::borrow::Cow;

use axum::body::Body;
use axum::http::{StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

use super::api;

/// The Svelte build (`web/dist` at the repo root), embedded in release builds so the binary needs no node.
#[derive(RustEmbed)]
#[folder = "../web/dist"]
struct Bundle;

const NOT_BUILT: &str = "loom: the web bundle is not built. Run `make -C loom install` and restart `loom serve`.";

/// Static files, and `index.html` for any other page path so the SPA routes client-side.
pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path == "api" || path.starts_with("api/") {
        return api::not_found().await.into_response();
    }
    if !path.is_empty()
        && let Some(file) = Bundle::get(path)
    {
        return respond(path, file.data);
    }
    if path.rsplit('/').next().is_some_and(|last| last.contains('.')) {
        return StatusCode::NOT_FOUND.into_response();
    }
    match Bundle::get("index.html") {
        Some(file) => respond("index.html", file.data),
        None => (StatusCode::SERVICE_UNAVAILABLE, NOT_BUILT).into_response(),
    }
}

fn respond(path: &str, data: Cow<'static, [u8]>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    let body = match data {
        Cow::Borrowed(b) => Body::from(b),
        Cow::Owned(v) => Body::from(v),
    };
    ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], body)
        .into_response()
}
