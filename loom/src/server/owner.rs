//! v3's owner surfaces: the Now page (the cockpit's queue and where questions go first), owner rules and the
//! runtime settings.

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;

use super::Shared;
use super::api::{ApiResult, Body};
use crate::clock::parse_duration;
use crate::domain::model::*;
use crate::domain::ops;
use crate::error::Error;

pub async fn now(State(s): State<Shared>) -> ApiResult<Json<ops::cockpit::Now>> {
    Ok(Json(s.db.read(ops::cockpit::now).await?))
}

/// `GET /api/decisions/:id/card`: one ask as every page shows it.
pub async fn decision_card(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<ops::cockpit::Card>> {
    Ok(Json(s.db.read(move |r, ctx| ops::cockpit::card_for(r, ctx, &id)).await?))
}

#[derive(Deserialize, Default)]
pub struct ExplainRequest {
    #[serde(default)]
    pub note: Option<String>,
}

/// `POST /api/decisions/:id/explain`: "Explain more": the asker is asked to reword it plainly; it stays open.
pub async fn explain(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<ExplainRequest>,
) -> ApiResult<Json<Decision>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::decide::explain(tx, ctx, &id, req.note.as_deref())).await?))
}

#[derive(Deserialize)]
pub struct PresenceEdit {
    /// `12h`; absent: back at the desk.
    pub away_for: Option<String>,
}

pub async fn presence(State(s): State<Shared>, Body(req): Body<PresenceEdit>) -> ApiResult<Json<ops::cockpit::Now>> {
    let away = req.away_for.as_deref().map(parse_duration).transpose()?;
    Ok(Json(
        s.db.write(move |tx, ctx| {
            ops::cockpit::set_away(tx, ctx, away.map(|d| ctx.now.plus(d)))?;
            ops::cockpit::now(&*tx, ctx)
        })
        .await?,
    ))
}

pub async fn rules(State(s): State<Shared>) -> ApiResult<Json<Vec<Rule>>> {
    Ok(Json(s.db.read(|r, _| ops::rule::list(r, true)).await?))
}

#[derive(Deserialize)]
pub struct RuleNew {
    pub text: String,
    pub source: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub when_words: Vec<String>,
    pub answer: Option<String>,
}

pub async fn add_rule(State(s): State<Shared>, Body(req): Body<RuleNew>) -> ApiResult<Json<Rule>> {
    let n = ops::rule::NewRule {
        text: req.text,
        source: req.source,
        scope: req.scope,
        when_words: req.when_words,
        answer: req.answer,
        proposed: false,
    };
    Ok(Json(s.db.write(move |tx, ctx| ops::rule::add(tx, ctx, &n)).await?))
}

pub async fn confirm_rule(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Rule>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::rule::confirm(tx, ctx, &id)).await?))
}

#[derive(Deserialize)]
pub struct Why {
    pub why: String,
}

pub async fn retire_rule(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<Why>,
) -> ApiResult<Json<Rule>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::rule::retire(tx, ctx, &id, &req.why)).await?))
}

pub async fn runtime_settings(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::settings::Setting>>> {
    Ok(Json(s.db.read(|r, ctx| ops::settings::list(r, ctx.cfg)).await?))
}

#[derive(Deserialize)]
pub struct SettingEdit {
    /// Absent: back to loom.toml's default.
    pub value: Option<String>,
    pub why: Option<String>,
    /// What the board showed the owner before he saved, as `setting_confirmation` gave it: for who merges, its exact
    /// repos.
    #[serde(default)]
    pub confirmed: Option<ops::proven::Confirmation>,
}

/// What the board must show the owner, and send back once he confirmed, before he saves `value` for `key`; null for
/// a setting that needs none, or a value that changes nothing (saved as it is, nothing is written). GitHub gives the
/// id of a repo loom synced no PR of.
pub async fn setting_confirmation(
    State(s): State<Shared>,
    Path(key): Path<String>,
    Body(req): Body<SettingEdit>,
) -> ApiResult<Json<Option<ops::proven::Confirmation>>> {
    if key.len() > 64 || !ops::settings::needs_confirmation(&key) {
        return Ok(Json(None));
    }
    let ids = repo_ids(&s, &key, req.value.clone()).await?;
    let confirmation =
        s.db.read(move |r, ctx| {
            ops::settings::confirmation(r, ctx.cfg, &key, ops::settings::Edit::To(req.value.as_deref()), &ids)
        })
        .await?;
    Ok(Json(confirmation))
}

pub async fn set_setting(
    State(s): State<Shared>,
    Path(key): Path<String>,
    Body(req): Body<SettingEdit>,
) -> ApiResult<Json<ops::settings::Setting>> {
    if key.len() > 64 {
        return Err(Error::usage("no such setting").into());
    }
    let ids_after = match req.confirmed {
        Some(_) => repo_ids(&s, &key, req.value.clone()).await?,
        None => ops::merge::RepoIds::new(),
    };
    Ok(Json(
        s.db.write(move |tx, ctx| match &req.confirmed {
            Some(c) => {
                let confirmed = ops::settings::Confirmed { confirmation: c, proven: None, ids_after: &ids_after };
                let edit = ops::settings::Edit::To(req.value.as_deref());
                ops::settings::set_confirmed(tx, ctx, &key, edit, req.why.as_deref(), &confirmed)
            }
            None => ops::settings::set(tx, ctx, &key, req.value.as_deref(), req.why.as_deref()),
        })
        .await?,
    ))
}

/// GitHub's ids for the repos `value` gives agents: the synced PRs', else GitHub's own, read off the async thread.
async fn repo_ids(s: &Shared, key: &str, value: Option<String>) -> ApiResult<ops::merge::RepoIds> {
    let key = key.to_string();
    let ids =
        s.db.read(move |r, ctx| ops::settings::grant_ids(r, ctx.cfg, &key, ops::settings::Edit::To(value.as_deref())))
            .await?;
    Ok(tokio::task::spawn_blocking(move || ids.complete(crate::gh::repo_id))
        .await
        .map_err(|e| Error::internal(e.to_string()))??)
}

pub async fn cards(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::cards::Card>>> {
    Ok(Json(super::api::shared_cards(&s).await?))
}

#[derive(Deserialize)]
pub struct PageView {
    pub page: String,
}

/// The board counts its own page views, locally (meta `pageview.<day>.<page>`), for `loom kpi v3`. No
/// third party, no person or session: a count per page and day.
pub async fn page_view(State(s): State<Shared>, Body(req): Body<PageView>) -> ApiResult<Json<serde_json::Value>> {
    let counted =
        s.db.write(move |tx, ctx| {
            let Some(key) = crate::kpi::v3::view_key(ctx.now, &req.page) else { return Ok(false) };
            if key.ends_with(".home") {
                crate::domain::ops::home::looked(tx, ctx.now)?;
            }
            let n: u64 = tx.meta(&key)?.and_then(|v| v.parse().ok()).unwrap_or(0);
            tx.set_meta(&key, &(n + 1).to_string())?;
            Ok(true)
        })
        .await?;
    Ok(Json(serde_json::json!({"counted": counted})))
}

/// What teammates sent the person, waiting to be opened (label, sender, size; never a value).
pub async fn team_sealed(State(s): State<Shared>) -> ApiResult<Json<Vec<crate::link::sealed::Waiting>>> {
    Ok(Json(s.db.read(|r, ctx| crate::link::sealed::waiting(r, ctx.now)).await?))
}

/// The person opens one, once: a secret's value as JSON, a file as a download. The hub is called off the
/// database thread, on a connection of its own.
pub async fn open_sealed(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<axum::response::Response> {
    use crate::domain::team::sealed::SealedKind;
    use axum::http::header;
    use axum::response::IntoResponse;
    if id.len() > 64 {
        return Err(Error::usage("no such send").into());
    }
    let (path, cfg) = s.db.call(|app| Ok((app.db.path().to_path_buf(), app.cfg.clone()))).await?;
    let o = tokio::task::spawn_blocking(move || {
        let mut app = crate::cli::app::App {
            db: crate::store::Db::open(&path)?,
            cfg,
            clock: crate::clock::from_env()?,
            caller: crate::cli::app::Caller::default(),
            json: false,
        };
        crate::link::sealed::take(&mut app, Source::Ui, &id)
    })
    .await
    .map_err(|e| Error::internal(e.to_string()))??;
    let w = &o.waiting;
    Ok(match w.kind {
        SealedKind::Secret => {
            let body = serde_json::json!({
                "id": w.id, "label": w.label, "from": w.from, "value": String::from_utf8_lossy(&o.bytes),
            });
            ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
        }
        SealedKind::File | SealedKind::Attachment => {
            let name = o.name.clone().unwrap_or_else(|| format!("{}.bin", w.id));
            let disposition = format!("attachment; filename=\"{}\"", name.replace('"', ""));
            (
                [
                    (header::CONTENT_TYPE, "application/octet-stream".to_string()),
                    (header::CONTENT_DISPOSITION, disposition),
                    (header::CACHE_CONTROL, "no-store".to_string()),
                ],
                o.bytes,
            )
                .into_response()
        }
    })
}
