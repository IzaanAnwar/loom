//! The owner-first room (CER-316): the owner's view, the desk threads, item status cards and files the owner
//! attaches. Every write here is the owner's: the board's token signed the request in.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};

use super::Shared;
use super::api::{ApiResult, Body};
use crate::domain::event::ty;
use crate::domain::ops::{self, artefact, desk, owner_room};
use crate::error::Error;
use crate::store::Store;

pub async fn overview(State(s): State<Shared>) -> ApiResult<Json<owner_room::OwnerRoom>> {
    Ok(Json(s.db.read(owner_room::overview).await?))
}

#[derive(Deserialize)]
pub struct SeenReq {
    #[serde(default)]
    pub work: Option<String>,
}

#[derive(Serialize)]
pub struct Seen {
    pub upto: i64,
}

/// The owner looked: at one item's status card, or at everything on the overview.
pub async fn seen(State(s): State<Shared>, Body(req): Body<SeenReq>) -> ApiResult<Json<Seen>> {
    let upto =
        s.db.write(move |tx, _| {
            let work = match req.work.as_deref() {
                Some(w) => Some(ops::need_work(&*tx, w)?.id),
                None => None,
            };
            owner_room::mark_seen(tx, work.as_deref())
        })
        .await?;
    Ok(Json(Seen { upto }))
}

/// The items in play read every item's proof matrix and the local clones, so the answer is kept until a fact, a
/// run or the owner's "seen" cursor moves (the train's cache), computed once however many requests miss together,
/// and on its own connection off the board's database thread, so a slow clone never holds the board (review S5).
pub async fn items(State(s): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let (key, seq, path, cfg, now) =
        s.db.call(|app| {
            let now = app.clock.now();
            let (key, seq) = app.db.read(|r| {
                let runs = crate::store::EventQuery {
                    kinds: [ty::RUN_STARTED, ty::RUN_ENDED, ty::RUN_LOST, ty::SESSION_ENDED].map(String::from).to_vec(),
                    newest_first: true,
                    limit: Some(1),
                    ..Default::default()
                };
                let seq = super::api::fact_seq(r)?.max(r.events(&runs)?.first().map_or(0, |e| e.seq));
                let seen: Vec<String> =
                    r.meta_prefix("room.seen")?.into_iter().map(|(k, v)| format!("{k}={v}")).collect();
                Ok((format!("room.items|{}", seen.join(",")), seq))
            })?;
            Ok((key, seq, app.db.path().to_path_buf(), app.cfg.clone(), now))
        })
        .await?;
    let v = s
        .facts
        .once(key, seq, || async move {
            tokio::task::spawn_blocking(move || {
                let mut db = crate::store::Db::open(&path)?;
                let items = db.read(|r| owner_room::items(r, &super::worker::owner(&cfg, now)))?;
                serde_json::to_value(items).map_err(|e| Error::internal(format!("room items: {e}")))
            })
            .await
            .map_err(|e| Error::internal(format!("room items: {e}")))?
        })
        .await?;
    Ok(Json(v))
}

pub async fn status(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<owner_room::ItemStatus>> {
    Ok(Json(s.db.read(move |r, ctx| owner_room::status_of(r, ctx, &id)).await?))
}

pub async fn threads(State(s): State<Shared>) -> ApiResult<Json<Vec<desk::Thread>>> {
    Ok(Json(s.db.read(desk::threads).await?))
}

#[derive(Deserialize)]
pub struct Before {
    #[serde(default)]
    pub before: Option<i64>,
}

pub async fn thread(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Query(q): Query<Before>,
) -> ApiResult<Json<desk::Page>> {
    Ok(Json(s.db.read(move |r, ctx| desk::stream(r, ctx, &id, q.before)).await?))
}

#[derive(Deserialize)]
pub struct UploadQuery {
    pub name: String,
}

/// What an upload hands back: the composer sends it with the message, which records it as an artefact.
#[derive(Serialize)]
pub struct Uploaded {
    pub name: String,
    #[serde(flatten)]
    pub stored: artefact::Stored,
}

/// `POST /api/room/uploads?name=shot.png` with the file as the body: kept by its content hash, an image or a text
/// file only (text scrubbed of credential-looking lines), at most `artefact::MAX_BYTES`, never run or served as a
/// page.
pub async fn upload(
    State(s): State<Shared>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> ApiResult<impl IntoResponse> {
    let name: String =
        q.name.rsplit(['/', '\\']).next().unwrap_or("file").chars().filter(|c| !c.is_control()).take(120).collect();
    let stored =
        s.db.call(move |app| {
            let dir = artefact::dir(app.db.path());
            artefact::store(&dir, &name, &body).map(|stored| Uploaded { name, stored })
        })
        .await?;
    Ok((StatusCode::CREATED, Json(stored)))
}

/// A file the message carries, as an upload named it.
#[derive(Clone, Debug, Deserialize)]
pub struct FileRef {
    pub name: String,
    pub sha256: String,
    pub ext: String,
}

/// The owner's attachments, checked against what an upload kept, recorded as artefacts on the item, and the paths
/// the receiving session reads.
pub fn attach(
    tx: &mut dyn crate::store::Tx,
    ctx: &ops::Ctx,
    dir: &std::path::Path,
    files: &[FileRef],
    work: Option<&str>,
    desk: Option<&str>,
) -> crate::error::Result<Vec<ops::msg::MsgFile>> {
    if files.len() > 10 {
        return Err(Error::usage("a message carries at most 10 files"));
    }
    let mut out = Vec::new();
    for f in files {
        let stored = artefact::kept(dir, &f.sha256, &f.ext)?;
        let on = artefact::On { work, msg: None, decision: None, desk };
        let a = artefact::record(tx, ctx, &f.name, &stored, &on, None)?;
        out.push(ops::msg::MsgFile {
            id: a.id,
            name: a.name,
            mime: stored.mime.clone(),
            bytes: stored.bytes,
            path: artefact::file(dir, &stored).display().to_string(),
        });
    }
    Ok(out)
}
