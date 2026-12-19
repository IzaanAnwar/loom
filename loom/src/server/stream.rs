use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use futures_util::stream::{self, Stream, StreamExt};
use serde::Deserialize;
use tokio::sync::broadcast::{self, error::RecvError};

use super::Shared;
use super::api::ApiError;
use super::worker::DbHandle;
use crate::cli::app::App;
use crate::domain::event::ty;
use crate::domain::item_key::Labels;
use crate::domain::model::Event;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Store};

pub type Hub = broadcast::Sender<Arc<Event>>;

const POLL: Duration = Duration::from_millis(250);
const PAGE: usize = 500;

/// Watches `PRAGMA data_version` on a connection of its own, which moves on every commit by another
/// connection: the CLI, hooks, sync and this server's own writes. New events go to every open stream.
pub fn start_poller() -> Result<Hub> {
    let (hub, _) = broadcast::channel(1024);
    let tx = hub.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("loom-poll".into()).spawn(move || {
        let opened = App::open(false).and_then(|mut app| {
            let cursor = app.db.read(|r| r.last_seq())?;
            Ok((app, cursor))
        });
        match opened {
            Ok((mut app, cursor)) => {
                let _ = ready_tx.send(Ok(()));
                poll(&mut app, &tx, cursor);
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        }
    })?;
    ready_rx.recv().map_err(|_| Error::internal("the event poller did not start"))??;
    Ok(hub)
}

fn poll(app: &mut App, hub: &Hub, mut cursor: i64) {
    let mut version = None;
    loop {
        std::thread::sleep(POLL);
        let v = match app.db.data_version() {
            Ok(v) => v,
            Err(e) => {
                crate::errln!("loom serve: data_version: {}", e.message);
                continue;
            }
        };
        if version == Some(v) {
            continue;
        }
        version = Some(v);
        loop {
            let q = EventQuery { after_seq: Some(cursor), limit: Some(PAGE), ..Default::default() };
            let page = match app.db.read(|r| r.events(&q)) {
                Ok(p) => p,
                Err(e) => {
                    crate::errln!("loom serve: reading events: {}", e.message);
                    version = None;
                    break;
                }
            };
            let full = page.len() == PAGE;
            for e in page {
                cursor = e.seq;
                let _ = hub.send(Arc::new(e));
            }
            if !full {
                break;
            }
        }
    }
}

#[derive(Deserialize)]
pub struct StreamQuery {
    after: Option<i64>,
}

struct Tail {
    db: DbHandle,
    rx: broadcast::Receiver<Arc<Event>>,
    last: i64,
    pending: VecDeque<Event>,
    catch_up: bool,
    /// What the events' item ids are shown as, read again after each `work.rekeyed`.
    labels: Arc<Labels>,
}

/// `GET /api/stream?after=<seq>`: every event after the cursor from the log, then live ones.
/// A reconnect resumes from `Last-Event-ID`; a stream that falls behind the hub re-reads the log.
pub async fn sse(
    State(s): State<Shared>,
    Query(q): Query<StreamQuery>,
    headers: HeaderMap,
) -> std::result::Result<Sse<impl Stream<Item = std::result::Result<SseEvent, Infallible>>>, ApiError> {
    let rx = s.hub.subscribe();
    let resume = headers.get("last-event-id").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
    let last = match resume.or(q.after) {
        Some(seq) => seq,
        None => s.db.read(|r, _| r.last_seq()).await?,
    };
    let labels = Arc::new(s.db.read(|r, _| Labels::load(r)).await?);
    let tail = Tail { db: s.db.clone(), rx, last, pending: VecDeque::new(), catch_up: true, labels };
    let events = stream::unfold(tail, next_event).map(|(e, labels)| Ok(to_sse(&e, &labels)));
    let first = stream::once(async { Ok(SseEvent::default().retry(Duration::from_secs(2))) });
    Ok(Sse::new(first.chain(events)).keep_alive(KeepAlive::default()))
}

async fn next_event(mut t: Tail) -> Option<((Event, Arc<Labels>), Tail)> {
    loop {
        if let Some(e) = t.pending.pop_front() {
            if e.seq > t.last {
                t.last = e.seq;
                if e.kind == ty::WORK_REKEYED {
                    t.labels = Arc::new(t.db.read(|r, _| Labels::load(r)).await.ok()?);
                }
                return Some(((e, t.labels.clone()), t));
            }
            continue;
        }
        if t.catch_up {
            let q = EventQuery { after_seq: Some(t.last), limit: Some(PAGE), ..Default::default() };
            let page = t.db.read(move |r, _| r.events(&q)).await.ok()?;
            t.catch_up = page.len() == PAGE;
            t.pending.extend(page);
            continue;
        }
        match t.rx.recv().await {
            Ok(e) => t.pending.push_back((*e).clone()),
            Err(RecvError::Lagged(_)) => t.catch_up = true,
            Err(RecvError::Closed) => return None,
        }
    }
}

/// An event as the board reads it: each moved item named by its label now.
fn to_sse(e: &Event, labels: &Labels) -> SseEvent {
    let data = if labels.is_empty() {
        serde_json::to_string(e).unwrap_or_else(|_| "{}".into())
    } else {
        let mut v = serde_json::to_value(e).unwrap_or_else(|_| serde_json::json!({}));
        labels.json(&mut v);
        v.to_string()
    };
    SseEvent::default().id(e.seq.to_string()).event(&e.kind).data(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_message_matches_the_stream_fixture() {
        let fixture = include_str!("../../fixtures/api/stream.txt");
        let data = fixture.lines().find_map(|l| l.strip_prefix("data: ")).unwrap();
        let ev: Event = serde_json::from_str(data).unwrap();
        let line = serde_json::to_string(&ev).unwrap();
        assert_eq!(line, data);
        assert!(fixture.contains(&format!("id: {}\nevent: {}\ndata: {line}\n", ev.seq, ev.kind)));
    }
}
