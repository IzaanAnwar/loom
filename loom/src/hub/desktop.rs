use std::collections::BTreeMap;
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
use crate::contract::{AgentPart, Frame, SharedArchive, SharedDraft, SharedEdit, SharedId, SharedJira, SharedOrder};
use crate::domain::ops::claim::check_session_name;
use crate::domain::team::rules::PresenceRow;
use crate::clock::Ts;
use crate::error::{Error, Result};

const INTERVAL: Duration = Duration::from_millis(350);
/// Feed rows the hub keeps; a laptop further behind gets a snapshot of the board.
pub const FEED_KEEP: i64 = 20_000;

#[derive(Serialize, Deserialize)]
pub struct FeedPage {
    pub frames: Vec<Frame>,
    pub next_seq: i64,
}

#[derive(Deserialize)]
pub struct After {
    after: i64,
    /// The reader takes the wake-only sealed frame (an older loom doesn't, and gets none).
    #[serde(default)]
    sealed_wakes: bool,
}

macro_rules! laptop {
    ($state:expr, $headers:expr) => {
        match laptop_token(&$state, &$headers).await? {
            Some(token) => token,
            None => return Ok(unauthorized("a laptop token is required (Authorization: Bearer)")),
        }
    };
}

/// A Jira story's link to its shared item: the browser goes on to the desktop app. It names nothing the link does
/// not already carry, so it needs no token.
pub async fn open(Path(id): Path<SharedId>) -> Response {
    axum::response::Redirect::temporary(&format!("loom://item/{id}")).into_response()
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

/// Asks for, takes back or links a shared item's Jira story through the card's own edit: the hub's Jira sync then
/// makes or follows the story. A cancelled item takes no new story, but its story can be unlinked so another item
/// can take it; the answer is that item as the edit left it.
pub async fn jira(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(input): Json<SharedJira>) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    let item = blocking(move || {
        let links = input.story == Some(true) || matches!(input.key, Some(Some(_)));
        if links && s.db.shared_item(input.id)?.cancelled() {
            return Err(Error::refused("a cancelled shared item takes no Jira story; it can only let its story go"));
        }
        let outcome = s.db.shared_outcome(input.id)?.ok_or_else(|| Error::not_found("shared item", &input.id.to_string()))?;
        let edit = super::cards::CardEdit {
            jira_story: input.story,
            jira_key: input.key,
            expect_jira_key: input.expect_key,
            ..Default::default()
        };
        super::cards::edit(&*s.db, &token.person_id, &outcome, edit, s.now())?;
        s.db.shared_item(input.id)
    }).await?;
    super::jira::wake();
    Ok(Json(item).into_response())
}

/// Renames, describes, labels, assigns, regroups or moves a shared item to a repo; never its stage.
pub async fn edit(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(input): Json<SharedEdit>) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    let item = blocking(move || s.db.shared_edit(&token.person_id, input, s.now())).await?;
    super::jira::wake();
    Ok(Json(item).into_response())
}

pub async fn archive(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(input): Json<SharedArchive>) -> ApiResult<Response> {
    let token = laptop!(s, headers);
    Ok(Json(blocking(move || s.db.shared_archive(&token.person_id, input.id, input.archived, s.now())).await?).into_response())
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
    let (frames, next_seq) = blocking(move || {
        let now = s.now();
        let (frames, next) = s.db.desktop_frames(&token, query.after, now, query.sealed_wakes)?;
        Ok((s.db.desktop_presence_now(now)?.into_iter().chain(frames).collect::<Vec<_>>(), next))
    }).await?;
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
    let Frame::Subscribe { after_seq, sealed_wakes } = serde_json::from_str(&request)? else {
        return Err(Error::usage("subscribe first"));
    };
    if after_seq < 0 {
        return Err(Error::usage("the event cursor must be nonnegative"));
    }
    let mut cursor = after_seq;
    let mut seen: BTreeMap<String, (Vec<PresenceRow>, Ts)> = BTreeMap::new();
    loop {
        let (frames, next, presence) = {
            let (s, token) = (s.clone(), token.clone());
            blocking(move || {
                let now = s.now();
                let (frames, next) = s.db.desktop_frames(&token, cursor, now, sealed_wakes)?;
                Ok((frames, next, s.db.desktop_presence_now(now)?))
            }).await?
        };
        let presence = presence_changes(&mut seen, presence, s.now());
        for frame in presence.into_iter().chain(frames) {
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

/// The presence frames a subscriber hasn't seen: everyone on the first call, then each person whose sessions
/// changed or whose heartbeat advanced (a client counts presence for three minutes after its `at`), and an empty list for a person whose laptops went quiet.
fn presence_changes(seen: &mut BTreeMap<String, (Vec<PresenceRow>, Ts)>, now: Vec<Frame>, at: Ts) -> Vec<Frame> {
    let mut out = Vec::new();
    let mut current = BTreeMap::new();
    for frame in now {
        if let Frame::Presence { person, sessions, at } = &frame {
            let state = (sessions.clone(), *at);
            if seen.get(person) != Some(&state) {
                out.push(frame.clone());
            }
            current.insert(person.clone(), state);
        }
    }
    for person in seen.keys().filter(|person| !current.contains_key(*person)) {
        out.push(Frame::Presence { person: person.clone(), at, sessions: vec![] });
    }
    *seen = current;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(session: &str) -> PresenceRow {
        PresenceRow { session: session.into(), status: "live".into() }
    }

    fn frame(person: &str, sessions: Vec<PresenceRow>) -> Frame {
        Frame::Presence { person: person.into(), at: "2026-01-01T12:00:00Z".parse().unwrap(), sessions }
    }

    #[test]
    fn a_subscriber_gets_presence_once_then_only_changes() {
        let at = "2026-01-01T12:00:00Z".parse().unwrap();
        let mut seen = BTreeMap::new();
        assert_eq!(presence_changes(&mut seen, vec![frame("alex", vec![row("one")])], at).len(), 1);
        assert!(presence_changes(&mut seen, vec![frame("alex", vec![row("one")])], at).is_empty());
        let moved = presence_changes(&mut seen, vec![frame("alex", vec![row("two")])], at);
        assert_eq!(moved, vec![frame("alex", vec![row("two")])]);
        assert_eq!(presence_changes(&mut seen, vec![], at), vec![frame("alex", vec![])]);
    }

    /// The same sessions with a newer heartbeat reach the subscriber, so a client that expires
    /// presence three minutes after its `at` keeps an active teammate.
    #[test]
    fn a_newer_heartbeat_reaches_the_subscriber() {
        let at: Ts = "2026-01-01T12:00:00Z".parse().unwrap();
        let later = at.plus(Duration::from_secs(60));
        let beat = |at| Frame::Presence { person: "alex".into(), at, sessions: vec![row("one")] };
        let mut seen = BTreeMap::new();
        assert_eq!(presence_changes(&mut seen, vec![beat(at)], at).len(), 1);
        assert_eq!(presence_changes(&mut seen, vec![beat(later)], later), vec![beat(later)]);
        assert!(presence_changes(&mut seen, vec![beat(later)], later).is_empty());
    }
}
