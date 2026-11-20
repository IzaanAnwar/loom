//! CER-351: the doc reader's API. `GET /api/docs/view?path=` renders a document, `GET /api/docs/file/<path>` sends
//! its bytes (for images, PDF, HTML and a document's own images), `GET /api/docs/recent` lists what agents opened.
//! Every path passes `doc::Roots::resolve`; nothing a document holds runs on the board's origin.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::Shared;
use super::api::ApiResult;
use super::markdown::{self, Heading, RAW, encode_path};
use crate::clock::Ts;
use crate::doc::{self, Kind};
use crate::domain::ops;
use crate::error::Error;

const MAX_ROWS: usize = 5000;
const RECENT: usize = 50;

#[derive(Deserialize)]
pub struct ViewQuery {
    path: Option<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct DocView {
    pub path: String,
    pub name: String,
    pub dir: String,
    pub kind: Option<Kind>,
    pub size: u64,
    pub modified: Option<Ts>,
    /// The bytes, for the browser to show (images, PDF, HTML) or to open as they are.
    pub raw: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub toc: Vec<Heading>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub front_matter: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The file's extension, for highlighting code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<Vec<Vec<String>>>,
    pub truncated: bool,
}

#[derive(Serialize)]
pub struct Recent {
    pub roots: Vec<String>,
    pub docs: Vec<ops::doc::Opened>,
}

/// The real file a document's raw URL names.
pub fn raw_url(real: &Path) -> String {
    format!("{RAW}{}", encode_path(&real.to_string_lossy()))
}

fn modified(meta: &std::fs::Metadata) -> Option<Ts> {
    let ms = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis();
    Some(Ts::from_unix_ms(ms as i64))
}

/// Everything the reader page needs for one document.
pub fn view(roots: &doc::Roots, path: &Path) -> crate::error::Result<DocView> {
    let d = roots.resolve(path)?;
    let meta = std::fs::metadata(&d.path)?;
    let dir = d.path.parent().unwrap_or(Path::new("/"));
    let mut v = DocView {
        path: d.path.to_string_lossy().into_owned(),
        name: d.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        dir: dir.to_string_lossy().into_owned(),
        kind: Some(d.kind),
        size: d.size,
        modified: modified(&meta),
        raw: raw_url(&d.path),
        ..DocView::default()
    };
    if !d.kind.is_text() {
        return Ok(v);
    }
    let (_, text) = roots.read_text(&d.path)?;
    match d.kind {
        Kind::Markdown => {
            let r = markdown::render_doc(&text, dir);
            (v.html, v.toc, v.front_matter) = (Some(r.html), r.toc, r.front_matter);
        }
        Kind::Csv | Kind::Tsv => {
            let (rows, cut) = doc::table(&text, d.kind == Kind::Tsv, MAX_ROWS)?;
            (v.rows, v.truncated) = (Some(rows), cut);
        }
        Kind::Code => {
            v.language = d.path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
            v.text = Some(text);
        }
        _ => v.text = Some(text),
    }
    Ok(v)
}

/// `GET /api/docs/view?path=/abs/file.md`
pub async fn get_view(State(s): State<Shared>, Query(q): Query<ViewQuery>) -> ApiResult<Json<DocView>> {
    let path = q.path.filter(|p| !p.is_empty()).ok_or_else(|| Error::usage("path is required"))?;
    let roots = s.docs.clone();
    let v = tokio::task::spawn_blocking(move || view(&roots, Path::new(&path)))
        .await
        .map_err(|e| Error::internal(format!("doc view: {e}")))??;
    Ok(Json(v))
}

/// A raw file never runs on the board: HTML and SVG are sandboxed with no scripts (same origin, so their images
/// load), text is plain text, and only the board may frame any of it.
fn policy(kind: Kind) -> (&'static str, &'static str) {
    match kind {
        Kind::Html => (
            "text/html; charset=utf-8",
            "sandbox allow-same-origin; default-src 'none'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; \
             font-src 'self' data:; frame-ancestors 'self'",
        ),
        Kind::Pdf => ("application/pdf", "frame-ancestors 'self'"),
        Kind::Image => ("", "sandbox; default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'self'"),
        _ => ("text/plain; charset=utf-8", "sandbox; default-src 'none'; frame-ancestors 'self'"),
    }
}

/// `GET /api/docs/file/<absolute path>`
pub async fn get_file(State(s): State<Shared>, UrlPath(rest): UrlPath<String>) -> ApiResult<Response> {
    let roots = s.docs.clone();
    let path = PathBuf::from(format!("/{}", rest.trim_start_matches('/')));
    let (d, bytes) = tokio::task::spawn_blocking(move || {
        let d = roots.resolve(&path)?;
        if d.size > doc::MAX_RAW {
            return Err(Error::refused(format!("{} is over {} MB", path.display(), doc::MAX_RAW / (1024 * 1024))));
        }
        let bytes = std::fs::read(&d.path)?;
        Ok((d, bytes))
    })
    .await
    .map_err(|e| Error::internal(format!("doc file: {e}")))??;
    let (mime, csp) = policy(d.kind);
    let mime =
        if mime.is_empty() { mime_guess::from_path(&d.path).first_or_octet_stream().to_string() } else { mime.into() };
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CONTENT_SECURITY_POLICY, csp.to_string()),
            (header::X_FRAME_OPTIONS, "SAMEORIGIN".to_string()),
            (header::CACHE_CONTROL, "no-cache".to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// `GET /api/docs/recent`: the folders the reader serves, and the documents agents opened, newest first.
pub async fn get_recent(State(s): State<Shared>) -> ApiResult<Json<Recent>> {
    let docs = s.db.read(|r, _| ops::doc::recent(r, RECENT)).await?;
    let roots = s.docs.clone();
    let roots = tokio::task::spawn_blocking(move || roots.allowed())
        .await
        .map_err(|e| Error::internal(format!("doc roots: {e}")))?;
    Ok(Json(Recent { roots: roots.iter().map(|r| r.to_string_lossy().into_owned()).collect(), docs }))
}
