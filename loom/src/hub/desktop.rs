use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

use super::HubState;
use super::api::{ApiResult, blocking, laptop_token, unauthorized};
use crate::contract::{AgentPart, Frame, SharedDraft, SharedId, SharedOrder};
use crate::domain::ops::claim::check_session_name;
use crate::domain::team::rules::PresenceRow;
use crate::error::{Error, Result};

const INTERVAL: Duration = Duration::from_millis(350);

#[derive(Serialize, Deserialize)]
pub struct FeedPage {
    pub frames: Vec<Frame>,
    pub next_seq: i64,
}

#[derive(Deserialize)]
pub struct After {
    after: i64,
}

macro_rules! laptop {
    ($state:expr, $headers:expr) => {
        match laptop_token(&$state, &$headers).await? {
            Some(token) => token,
            None => return Ok(unauthorized("a laptop token is required (Authorization: Bearer)")),
        }
    };
}

pub async fn list(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    laptop!(s, headers);
    Ok(Json(blocking(move || s.db.shared_items()).await?).into_response())
}

pub async fn create(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(draft): Json<SharedDraft>) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    let item = blocking(move || s.db.shared_create(&token.person_id, draft, s.now())).await?;
    super::jira::wake();
    Ok(Json(item).into_response())
}

pub async fn order(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(order): Json<SharedOrder>) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    Ok(Json(blocking(move || s.db.shared_order(&token.person_id, order, s.now())).await?).into_response())
}

#[derive(Deserialize)]
pub struct Comment {
    text: String,
}

pub async fn comment(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<SharedId>,
    Json(input): Json<Comment>,
) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    Ok(Json(blocking(move || s.db.shared_comment(&token.person_id, id, &input.text, s.now())).await?).into_response())
}

pub async fn parts(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(parts): Json<Vec<AgentPart>>) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    blocking(move || s.db.shared_parts(&token, parts, s.now())).await?;
    Ok(axum::http::StatusCode::NO_CONTENT.into_response())
}

pub async fn events(State(s): State<Arc<HubState>>, headers: HeaderMap, Query(query): Query<After>) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    if query.after < 0 {
        return Err(Error::usage("the event cursor must be nonnegative").into());
    }
    let (frames, next_seq) = blocking(move || s.db.desktop_frames(&token, query.after, s.now())).await?;
    Ok(Json(FeedPage { frames, next_seq }).into_response())
}

pub async fn presence(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Json(sessions): Json<Vec<PresenceRow>>,
) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    if sessions.len() > 100 {
        return Err(Error::usage("too many sessions in a presence update").into());
    }
    for session in &sessions {
        check_session_name(&session.session)?;
        if !matches!(session.status.as_str(), "busy" | "idle" | "quiet" | "live") {
            return Err(Error::usage("unknown session presence state").into());
        }
    }
    blocking(move || s.db.desktop_presence(&token, &sessions, s.now())).await?;
    Ok(axum::http::StatusCode::NO_CONTENT.into_response())
}

pub async fn socket(State(s): State<Arc<HubState>>, headers: HeaderMap, ws: WebSocketUpgrade) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    Ok(ws.max_message_size(1024).on_upgrade(move |socket| async move {
        let _ = serve(socket, s, token).await;
    }))
}

async fn serve(mut ws: WebSocket, s: Arc<HubState>, token: super::model::LaptopToken) -> Result<()> {
    let request = tokio::time::timeout(Duration::from_secs(5), ws.recv()).await.ok().flatten();
    let Some(Ok(Message::Text(request))) = request else { return Ok(()) };
    let Frame::Subscribe { after_seq } = serde_json::from_str(&request)? else {
        return Err(Error::usage("subscribe first"));
    };
    if after_seq < 0 {
        return Err(Error::usage("the event cursor must be nonnegative"));
    }
    let mut cursor = after_seq;
    loop {
        let (frames, next) = {
            let (s, token) = (s.clone(), token.clone());
            blocking(move || s.db.desktop_frames(&token, cursor, s.now())).await?
        };
        for frame in frames {
            let body = serde_json::to_string(&frame)?;
            let sent = tokio::time::timeout(Duration::from_secs(5), ws.send(Message::Text(body.into()))).await;
            if !matches!(sent, Ok(Ok(()))) {
                return Ok(());
            }
        }
        if next > cursor {
            cursor = next;
            continue;
        }
        match tokio::time::timeout(INTERVAL, ws.recv()).await {
            Ok(None | Some(Err(_) | Ok(Message::Close(_)))) => return Ok(()),
            _ => (),
        }
    }
}
