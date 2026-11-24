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

/// The board build this binary serves: the hashed entry script `index.html` loads ("/assets/index-3f9a.js"). An open
/// tab compares it with its own and offers a reload after an install (CER-503: the owner kept the old board until a
/// hard refresh). None when no bundle is embedded.
pub fn build_id() -> Option<String> {
    let index = Bundle::get("index.html")?;
    entry_script(std::str::from_utf8(&index.data).ok()?)
}

fn entry_script(html: &str) -> Option<String> {
    let at = html.find("type=\"module\"")?;
    let tag_start = html[..at].rfind("<script")?;
    let tag = &html[tag_start..tag_start + html[tag_start..].find('>')?];
    let src = tag.split("src=\"").nth(1)?.split('"').next()?;
    Some(src.to_string())
}

fn respond(path: &str, data: Cow<'static, [u8]>) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    // Hashed assets never change under their name; everything else (index.html first) is checked on every load.
    let cache = if path.starts_with("assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    let body = match data {
        Cow::Borrowed(b) => Body::from(b),
        Cow::Owned(v) => Body::from(v),
    };
    ([(header::CONTENT_TYPE, mime.as_ref().to_string()), (header::CACHE_CONTROL, cache.to_string())], body)
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_is_the_entry_script() {
        let html = r#"<head><script type="module" crossorigin src="/assets/index-Bx3f9a.js"></script>
            <link rel="stylesheet" href="/assets/index-C1.css"></head>"#;
        assert_eq!(entry_script(html).as_deref(), Some("/assets/index-Bx3f9a.js"));
        assert_eq!(entry_script("<p>no bundle</p>"), None);
    }

    #[test]
    fn index_html_is_checked_on_every_load_and_hashed_assets_are_cached() {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let page = rt.block_on(serve("/board".parse().unwrap()));
        if page.status() == StatusCode::OK {
            assert_eq!(page.headers()[header::CACHE_CONTROL], "no-cache", "a new install reaches the next load");
        }
        let asset = respond("assets/index-Bx3f9a.js", Cow::Borrowed(b"x"));
        assert_eq!(asset.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
        assert_eq!(respond("index.html", Cow::Borrowed(b"x")).headers()[header::CACHE_CONTROL], "no-cache");
    }
}
