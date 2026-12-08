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
use crate::contract::{Frame, ReceiptKind, SharedDraft, SharedItem, SharedOrder};
use crate::domain::model::Source;
use crate::domain::ops::{self, team_receipts, today_board};
use crate::domain::team::{TeamTransport, rules::PresenceRow, shared::{Receipt, ReceiptState, TeamSync}};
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
    let body = serde_json::to_string(item)?;
    if tx.meta(&key)?.as_deref() != Some(body.as_str()) {
        tx.set_meta(&key, &body)?;
    }
    Ok(())
}

fn cursor(app: &mut App, hub: &HttpTransport) -> Result<i64> {
    app.read(|r, _| Ok(r.meta(&hub.cursor_key())?.and_then(|value| value.parse().ok()).unwrap_or(0)))
}

fn frame_seq(frame: &Frame) -> Option<i64> {
    match frame {
        Frame::Subscribe { .. } => None,
        Frame::Change { seq, .. } | Frame::Chat { seq, .. } | Frame::Presence { seq, .. }
        | Frame::Receipt { seq, .. } | Frame::Sealed { seq, .. } => Some(*seq),
    }
}

fn apply(app: &mut App, hub: &HttpTransport, frames: Vec<Frame>, next: i64) -> Result<()> {
    let current = cursor(app, hub)?;
    if current >= next { return Ok(()) }
    let waiting = if frames.iter().any(|f| matches!(f, Frame::Sealed { .. })) { hub.waiting()? } else { vec![] };
    app.write(Source::Sync, |tx, ctx| {
        let previous = tx.meta(&hub.cursor_key())?.and_then(|value| value.parse::<i64>().ok()).unwrap_or(0);
        if next <= previous { return Ok(()) }
        for frame in frames.into_iter().filter(|f| frame_seq(f).is_some_and(|seq| seq > previous)) {
            match frame {
                Frame::Change { item, .. } => remember(tx, hub, &item)?,
                Frame::Chat { envelope, .. } => { ops::team::receive(tx, ctx, &envelope)?; }
                Frame::Receipt { message_id, status, at, .. } => {
                    let state = match status {
                        ReceiptKind::Delivered => ReceiptState::Delivered,
                        ReceiptKind::Read => ReceiptState::Read,
                    };
                    team_receipts::record(tx, ctx, &[Receipt { id: message_id, state, at, session: None }])?;
                }
                Frame::Presence { person, sessions, at, .. } => {
                    tx.set_meta(&format!("{}presence.{person}", hub.namespace()), &json!({
                        "at": at, "sessions": sessions,
                    }).to_string())?;
                }
                Frame::Sealed { .. } | Frame::Subscribe { .. } => (),
            }
        }
        super::sealed::arrived(tx, ctx, &waiting)?;
        tx.set_meta(&hub.cursor_key(), &next.to_string())
    })
}

pub fn pull(app: &mut App, hub: &HttpTransport) -> Result<()> {
    loop {
        let after = cursor(app, hub)?;
        let page: FeedPage = serde_json::from_value(hub.call("GET", &format!("/hub/v1/events?after={after}"), None)?)?;
        if page.next_seq <= after {
            return Ok(());
        }
        apply(app, hub, page.frames, page.next_seq)?;
    }
}

pub fn publish(app: &mut App, hub: &HttpTransport) -> Result<()> {
    flush_room(app, hub)?;
    let (parts, sessions, receipts) = app.read(|r, ctx| {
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
        Ok((parts, sessions, team_receipts::owed(r, ctx)?))
    })?;
    let parts = serde_json::to_value(parts)?;
    let presence = serde_json::to_value(sessions)?;
    publish_if_changed(app, hub, "parts", &parts)?;
    hub.call("POST", "/hub/v1/presence", Some(&presence))?;
    if !receipts.is_empty() {
        hub.team(&TeamSync { receipts: receipts.clone(), claims: None, sent: vec![], deps: vec![] })?;
        app.write(Source::Sync, |tx, ctx| team_receipts::mark_reported(tx, ctx.now, &receipts))?;
    }
    Ok(())
}

pub fn flush_room(app: &mut App, hub: &HttpTransport) -> Result<()> {
    let queued = app.read(|r, ctx| {
        if ctx.cfg.team.share.messages { ops::team::pending(r) } else { Ok(vec![]) }
    })?;
    for chunk in queued.chunks(crate::hub::api::BATCH_MAX) {
        let mut transport = hub.clone();
        transport.send(chunk)?;
        let ids = chunk.iter().map(|env| env.id.clone()).collect::<Vec<_>>();
        app.write(Source::Sync, |tx, ctx| ops::team::mark_pushed(tx, ctx, &ids))?;
    }
    Ok(())
}

fn publish_if_changed(app: &mut App, hub: &HttpTransport, key: &str, data: &Value) -> Result<()> {
    let meta = format!("{}sent.{key}", hub.namespace());
    let hash = http::sha256_hex(&data.to_string());
    if app.read(|r, _| r.meta(&meta))?.as_deref() != Some(hash.as_str()) {
        hub.call("POST", &format!("/hub/v1/{key}"), Some(data))?;
        app.write(Source::Sync, |tx, _| tx.set_meta(&meta, &hash))?;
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
        while !stop.load(Ordering::Relaxed) {
            if let Ok(Some(hub)) = transport(&mut app) {
                let _ = connected(&mut app, &hub, &runtime, &stop);
                let _ = publish(&mut app, &hub);
                let _ = pull(&mut app, &hub);
            }
            std::thread::sleep(PAUSE);
        }
    })?;
    Ok(LiveLink(stopped))
}

fn connected(app: &mut App, hub: &HttpTransport, rt: &tokio::runtime::Runtime, stop: &AtomicBool) -> Result<()> {
    let after = cursor(app, hub)?;
    let mut ws = rt.block_on(hub.websocket(after))?;
    let mut last_exchange = None;
    let mut last_fact_pass = None;
    while !stop.load(Ordering::Relaxed) {
        if last_exchange.is_none_or(|at: Instant| at.elapsed() >= EXCHANGE) {
            let _ = publish(app, hub);
            last_exchange = Some(Instant::now());
        }
        if last_fact_pass.is_none_or(|at: Instant| at.elapsed() >= super::EVERY) {
            let _ = super::pass(app, hub, &super::rules::AllowList);
            last_fact_pass = Some(Instant::now());
        }
        let received = rt.block_on(async { tokio::time::timeout(PAUSE, ws.next()).await });
        if let Ok(frame) = received {
            let frame = frame?;
            if let Some(next) = frame_seq(&frame) {
                apply(app, hub, vec![frame], next)?;
            }
        }
    }
    Ok(())
}
