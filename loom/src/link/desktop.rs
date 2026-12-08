use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use super::{HttpTransport, linked, read_token};
use crate::cli::app::{App, Caller};
use crate::clock::SystemClock;
use crate::config::Config;
use crate::contract::{Frame, SharedDraft, SharedItem, SharedOrder, Teammate};
use crate::domain::model::Source;
use crate::domain::ops::{self, today_board};
use crate::domain::team::rules::PresenceRow;
use crate::error::{Error, Result};
use crate::hub::{desktop::FeedPage, http};
use crate::store::{Reader, Tx};

const PAUSE: Duration = Duration::from_millis(500);
const EXCHANGE: Duration = Duration::from_secs(2);

pub fn transport(app: &mut App) -> Result<Option<HttpTransport>> {
    let Some(link) = app.read(|r, _| linked(r))? else { return Ok(None) };
    Ok(Some(HttpTransport::new(&link.url, &read_token(app)?)))
}

impl HttpTransport {
    fn namespace(&self) -> String {
        format!("desktop.{}.", http::sha256_hex(&self.url))
    }

    fn cursor_key(&self) -> String {
        format!("{}seq", self.namespace())
    }

    fn item_prefix(&self) -> String {
        format!("{}item.", self.namespace())
    }

    pub fn create_shared(&self, draft: SharedDraft) -> Result<SharedItem> {
        Ok(serde_json::from_value(self.call("POST", "/hub/v1/items", Some(&serde_json::to_value(draft)?))?)?)
    }

    /// The people on the hub, for a shared item's assignee.
    pub fn teammates(&self) -> Result<Vec<Teammate>> {
        Ok(serde_json::from_value(self.call("GET", "/hub/v1/people", None)?)?)
    }

    pub fn order_shared(&self, order: SharedOrder) -> Result<SharedItem> {
        Ok(serde_json::from_value(self.call("POST", "/hub/v1/items/order", Some(&serde_json::to_value(order)?))?)?)
    }

    pub async fn websocket(&self, after: i64) -> Result<DesktopSocket> {
        http::check_url(&self.url)?;
        let (scheme, rest) = self.url.split_once("://").ok_or_else(|| Error::usage("a hub URL needs a scheme"))?;
        let protocol = if scheme.eq_ignore_ascii_case("https") { "wss" } else { "ws" };
        let url = format!("{protocol}://{rest}/hub/v1/socket");
        let mut request = url.into_client_request().map_err(|_| Error::usage("invalid websocket URL"))?;
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {}", self.token).parse().map_err(|_| Error::usage("invalid hub token"))?,
        );
        let (mut socket, _) = tokio::time::timeout(
            Duration::from_secs(5), tokio_tungstenite::connect_async(request),
        ).await.map_err(|_| Error::internal("hub websocket timed out"))?
            .map_err(|_| Error::internal("hub websocket unavailable"))?;
        let subscribe = serde_json::to_string(&Frame::Subscribe { after_seq: after })?;
        socket.send(Message::Text(subscribe.into())).await.map_err(|_| Error::internal("hub websocket closed"))?;
        Ok(DesktopSocket(socket))
    }
}

type SocketStream = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub struct DesktopSocket(SocketStream);

impl DesktopSocket {
    pub async fn next(&mut self) -> Result<Frame> {
        loop {
            match self.0.next().await {
                Some(Ok(Message::Text(body))) => return Ok(serde_json::from_str(&body)?),
                Some(Ok(Message::Ping(bytes))) => {
                    self.0.send(Message::Pong(bytes)).await.map_err(|_| Error::internal("hub websocket closed"))?;
                }
                Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(Error::internal("hub websocket closed")),
                _ => (),
            }
        }
    }
}

pub fn cached(r: &dyn Reader) -> Result<Vec<SharedItem>> {
    let Some(link) = linked(r)? else { return Ok(vec![]) };
    let prefix = HttpTransport::new(&link.url, "").item_prefix();
    r.meta_prefix(&prefix)?.into_iter()
        .map(|(_, body)| Ok(serde_json::from_str(&body)?))
        .collect()
}

pub fn remember(tx: &mut dyn Tx, hub: &HttpTransport, item: &SharedItem) -> Result<()> {
    let key = format!("{}{}", hub.item_prefix(), item.id);
    if item.cancelled() {
        return tx.delete_meta(&key);
    }
    let body = serde_json::to_string(item)?;
    if tx.meta(&key)?.as_deref() != Some(body.as_str()) {
        tx.set_meta(&key, &body)?;
    }
    Ok(())
}

fn cursor(app: &mut App, hub: &HttpTransport) -> Result<i64> {
    app.read(|r, _| Ok(r.meta(&hub.cursor_key())?.and_then(|value| value.parse().ok()).unwrap_or(0)))
}

/// Applies the board's frames and moves the cursor to `next`. True when a room message, a receipt or a sealed send
/// arrived: those come through the link's room pass, never from the frame itself.
pub fn apply(app: &mut App, hub: &HttpTransport, frames: Vec<Frame>, next: Option<i64>) -> Result<bool> {
    app.write(Source::Sync, |tx, _| {
        let previous = tx.meta(&hub.cursor_key())?.and_then(|value| value.parse::<i64>().ok()).unwrap_or(0);
        let mut wake = false;
        for frame in frames {
            if let Frame::Presence { person, sessions, at } = &frame {
                let key = format!("{}presence.{person}", hub.namespace());
                let body = (!sessions.is_empty()).then(|| json!({"at": at, "sessions": sessions}).to_string());
                if tx.meta(&key)? != body {
                    match &body {
                        Some(body) => tx.set_meta(&key, body)?,
                        None => tx.delete_meta(&key)?,
                    }
                }
                continue;
            }
            if frame.seq().is_none_or(|seq| seq <= previous) {
                continue;
            }
            match frame {
                Frame::Change { item, .. } => remember(tx, hub, &item)?,
                Frame::Snapshot { items, .. } => {
                    for (key, _) in tx.meta_prefix(&hub.item_prefix())? {
                        tx.delete_meta(&key)?;
                    }
                    for item in &items {
                        remember(tx, hub, item)?;
                    }
                }
                Frame::Chat { .. } | Frame::Receipt { .. } | Frame::Sealed { .. } => wake = true,
                Frame::Presence { .. } | Frame::Subscribe { .. } => (),
            }
        }
        if let Some(next) = next.filter(|next| *next > previous) {
            tx.set_meta(&hub.cursor_key(), &next.to_string())?;
        }
        Ok(wake)
    })
}

/// Reads the feed until it is drained. True when the room has something new for the link's room pass.
pub fn pull(app: &mut App, hub: &HttpTransport) -> Result<bool> {
    let mut wake = false;
    loop {
        let after = cursor(app, hub)?;
        let page: FeedPage = serde_json::from_value(hub.call("GET", &format!("/hub/v1/events?after={after}"), None)?)?;
        wake |= apply(app, hub, page.frames, Some(page.next_seq))?;
        if page.next_seq <= after {
            return Ok(wake);
        }
    }
}

/// Sends this laptop's linked parts and its presence, each on its own: one failing never holds the other. Room
/// messages and receipts go through the link pass only.
pub fn publish(app: &mut App, hub: &HttpTransport) -> Result<()> {
    let (parts, sessions, token) = app.read(|r, ctx| {
        let share = crate::domain::team::rules::Share::from_config(&ctx.cfg.team.share)?;
        let parts = if share.items { today_board::linked_parts(r, ctx, "")? } else { vec![] };
        let sessions = if !share.presence {
            vec![]
        } else {
            let threshold = ctx.now.minus(Duration::from_secs(180));
            r.live_sessions()?.into_iter()
                .filter(|session| !session.is_guest() && session.last_seen_at >= threshold)
                .take(100)
                .map(|session| {
                    let status = ops::room::presence(r, &session.id)?.map_or_else(|| "live".into(), |(status, _)| status);
                    Ok(PresenceRow { session: ops::msg::session_label(&session), status })
                }).collect::<Result<Vec<_>>>()?
        };
        Ok((parts, sessions, r.meta(super::TOKEN_ID)?))
    })?;
    let parts = serde_json::to_value(parts)?;
    let parts = publish_if_changed(app, hub, &sent_key(hub, token.as_deref(), "parts"), "parts", &parts);
    let presence = hub.call("POST", "/hub/v1/presence", Some(&serde_json::to_value(sessions)?)).map(|_| ());
    parts.and(presence)
}

/// Where this laptop remembers what it last sent under its current token: a new token (a re-join) sends again.
fn sent_key(hub: &HttpTransport, token: Option<&str>, key: &str) -> String {
    format!("{}sent.{}.{key}", hub.namespace(), token.unwrap_or("-"))
}

fn publish_if_changed(app: &mut App, hub: &HttpTransport, meta: &str, key: &str, data: &Value) -> Result<()> {
    let hash = http::sha256_hex(&data.to_string());
    if app.read(|r, _| r.meta(meta))?.as_deref() != Some(hash.as_str()) {
        hub.call("POST", &format!("/hub/v1/{key}"), Some(data))?;
        app.write(Source::Sync, |tx, _| tx.set_meta(meta, &hash))?;
    }
    Ok(())
}

pub struct LiveLink(Arc<AtomicBool>);

impl Drop for LiveLink {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub fn spawn(database: PathBuf, cfg: Config) -> Result<LiveLink> {
    let stopped = Arc::new(AtomicBool::new(false));
    let stop = stopped.clone();
    std::thread::Builder::new().name("loom-shared-link".into()).spawn(move || {
        let Ok(mut app) = App::open_embedded(cfg, &database, Caller::default(), Box::new(SystemClock)) else { return };
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        let mut live = Live::default();
        while !stop.load(Ordering::Relaxed) {
            if let Ok(Some(hub)) = transport(&mut app) {
                let _ = connected(&mut app, &hub, &runtime, &stop, &mut live);
                if pull(&mut app, &hub).unwrap_or(false) {
                    live.wake = true;
                }
                live.tick(&mut app, &hub);
            }
            std::thread::sleep(PAUSE);
        }
    })?;
    Ok(LiveLink(stopped))
}

/// The background link's timers: parts and presence every couple of seconds, a full pass every minute, and a room
/// pass once the hub pushed something for the room (kept until one ran).
#[derive(Default)]
struct Live {
    exchange: Option<Instant>,
    fact_pass: Option<Instant>,
    wake: bool,
}

impl Live {
    fn tick(&mut self, app: &mut App, hub: &HttpTransport) {
        if self.exchange.is_none_or(|at| at.elapsed() >= EXCHANGE) {
            let _ = publish(app, hub);
            self.exchange = Some(Instant::now());
        }
        if self.fact_pass.is_none_or(|at| at.elapsed() >= super::EVERY) {
            if super::pass(app, hub, &super::rules::AllowList).is_ok_and(|p| !p.joined_existing) {
                self.wake = false;
            }
            self.fact_pass = Some(Instant::now());
        }
        if self.wake && super::room_pass(app, hub).unwrap_or(false) {
            self.wake = false;
        }
    }
}

fn connected(app: &mut App, hub: &HttpTransport, rt: &tokio::runtime::Runtime, stop: &AtomicBool, live: &mut Live) -> Result<()> {
    let after = cursor(app, hub)?;
    let mut ws = rt.block_on(hub.websocket(after))?;
    while !stop.load(Ordering::Relaxed) {
        live.tick(app, hub);
        let received = rt.block_on(async { tokio::time::timeout(PAUSE, ws.next()).await });
        if let Ok(frame) = received {
            let frame = frame?;
            let next = frame.seq();
            if apply(app, hub, vec![frame], next)? {
                live.wake = true;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_sent_is_remembered_per_token() {
        let hub = HttpTransport::new("https://hub.example", "");
        assert_ne!(sent_key(&hub, Some("LT-1"), "parts"), sent_key(&hub, Some("LT-2"), "parts"));
        assert_ne!(sent_key(&hub, None, "parts"), sent_key(&hub, Some("LT-1"), "parts"));
    }
}
