use std::path::PathBuf;
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

use super::{HttpTransport, linked, linked_hub, read_token};
use crate::cli::app::{App, Caller};
use crate::clock::SystemClock;
use crate::config::Config;
use crate::contract::{AgentPart, Frame, SharedArchive, SharedDraft, SharedEdit, SharedId, SharedItem, SharedJira, SharedOrder, Teammate};
use crate::domain::model::Source;
use crate::domain::ops::{self, today_board};
use crate::domain::team::rules::PresenceRow;
use crate::error::{Error, Result};
use crate::hub::{desktop::FeedPage, http};
use crate::store::{Reader, Tx};
use crate::system_store;

const PAUSE: Duration = Duration::from_millis(500);
const EXCHANGE: Duration = Duration::from_secs(2);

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

    /// Asks for, takes back or links a shared item's Jira story.
    pub fn jira_shared(&self, request: SharedJira) -> Result<SharedItem> {
        Ok(serde_json::from_value(self.call("POST", "/hub/v1/items/jira", Some(&serde_json::to_value(request)?))?)?)
    }

    /// CER-773: the hub's team insights over the last `days`, and its weekly charts over `weeks`, as the hub sends them.
    pub fn team_insights(&self, days: u32, weeks: u32) -> Result<Value> {
        let insights = self.call("GET", &format!("/hub/v1/insights?days={days}"), None)?;
        let charts = self.call("GET", &format!("/hub/v1/charts?weeks={weeks}"), None)?;
        Ok(serde_json::json!({"days": days, "weeks": weeks, "insights": insights, "charts": charts}))
    }

    pub fn order_shared(&self, order: SharedOrder) -> Result<SharedItem> {
        Ok(serde_json::from_value(self.call("POST", "/hub/v1/items/order", Some(&serde_json::to_value(order)?))?)?)
    }

    pub fn edit_shared(&self, edit: SharedEdit) -> Result<SharedItem> {
        Ok(serde_json::from_value(self.call("POST", "/hub/v1/items/edit", Some(&serde_json::to_value(edit)?))?)?)
    }

    pub fn comment_shared(&self, id: SharedId, text: &str) -> Result<SharedItem> {
        let path = format!("/hub/v1/items/{id}/comments");
        Ok(serde_json::from_value(self.call("POST", &path, Some(&json!({ "text": text })))?)?)
    }

    pub fn archive_shared(&self, archive: SharedArchive) -> Result<SharedItem> {
        Ok(serde_json::from_value(self.call("POST", "/hub/v1/items/archive", Some(&serde_json::to_value(archive)?))?)?)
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
        let subscribe = serde_json::to_string(&Frame::Subscribe { after_seq: after, sealed_wakes: true })?;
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
        let page: FeedPage = serde_json::from_value(hub.call("GET", &format!("/hub/v1/events?after={after}&sealed_wakes=true"), None)?)?;
        wake |= apply(app, hub, page.frames, Some(page.next_seq))?;
        if page.next_seq <= after {
            return Ok(wake);
        }
    }
}

/// Sends this laptop's linked parts and its presence, each on its own: one failing never holds the other. Room
/// messages and receipts go through the link pass only.
pub fn publish(app: &mut App, hub: &HttpTransport) -> Result<()> {
    let (parts, sessions) = app.read(|r, ctx| {
        let share = crate::domain::team::rules::Share::from_config(&ctx.cfg.team.share)?;
        let parts = if share.items { outgoing_parts(r, ctx)? } else { vec![] };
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
        Ok((parts, sessions))
    })?;
    let parts = serde_json::to_value(parts)?;
    let parts = publish_if_changed(app, hub, &sent_key(hub, "parts"), "parts", &parts);
    let presence = hub.call("POST", "/hub/v1/presence", Some(&serde_json::to_value(sessions)?)).map(|_| ());
    parts.and(presence)
}

/// The linked parts this laptop may publish: an item under a private repo, area or ancestor (`[link.private]`) never
/// leaves, and the next replacement drops one that became private.
pub fn outgoing_parts(r: &dyn Reader, ctx: &ops::Ctx) -> Result<Vec<AgentPart>> {
    let private = super::rules::Private(&ctx.cfg.link.private);
    let mut parts = Vec::new();
    for part in today_board::linked_parts(r, ctx, "")? {
        if !private.work(r, &part.link.local_id)? {
            parts.push(part);
        }
    }
    Ok(parts)
}

/// Where this laptop remembers what it last sent with the credential that sent it: a new token (a re-join) sends
/// again, and a request still made with the old token never counts for the new one.
fn sent_key(hub: &HttpTransport, key: &str) -> String {
    format!("{}sent.{}.{key}", hub.namespace(), &http::sha256_hex(&hub.token)[..16])
}

/// The token on disk is no longer the one this connection uses, or belongs to another hub (`link join` stored a new
/// one): reconnect with it.
fn credential_changed(app: &mut App, hub: &HttpTransport) -> bool {
    read_token(app, &hub.url).map_or(true, |token| token != hub.token)
}

fn publish_if_changed(app: &mut App, hub: &HttpTransport, meta: &str, key: &str, data: &Value) -> Result<()> {
    let hash = http::sha256_hex(&data.to_string());
    if app.read(|r, _| r.meta(meta))?.as_deref() != Some(hash.as_str()) {
        hub.call("POST", &format!("/hub/v1/{key}"), Some(data))?;
        app.write(Source::Sync, |tx, _| tx.set_meta(meta, &hash))?;
    }
    Ok(())
}

/// The background link; dropping it stops it.
pub struct LiveLink {
    stopped: Arc<AtomicBool>,
    /// The hub token's refusal, from reading the link.
    denied: Denied,
    /// The team key's refusal, from the full and room passes that use it.
    key_denied: Denied,
}

impl LiveLink {
    /// Why the link can't reach the hub when the person refused loom a secret it needs (Deny on macOS's Keychain
    /// prompt): the loop has no one to tell, so the desktop shows it.
    pub fn denied(&self) -> Option<Error> {
        self.denied.get().or_else(|| self.key_denied.get())
    }
}

impl Drop for LiveLink {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

/// The link's last refusal of a secret, until a pass gets past it.
#[derive(Clone, Default)]
struct Denied(Arc<Mutex<Option<Error>>>);

impl Denied {
    fn note<T>(&self, result: &Result<T>) {
        let Ok(mut denied) = self.0.lock() else { return };
        match result {
            Ok(_) => *denied = None,
            Err(e) if system_store::is_denied(e) => *denied = Some(e.clone()),
            Err(_) => {}
        }
    }

    fn get(&self) -> Option<Error> {
        self.0.lock().ok().and_then(|d| d.clone())
    }
}

/// The background link, on `cfg` as read from `config_file` (None: loom's built-in defaults). It reads the file again
/// before each send, so a repo or area made private, or a sharing switch turned off, holds from the next send on.
pub fn spawn(database: PathBuf, cfg: Config, config_file: Option<PathBuf>) -> Result<LiveLink> {
    let stopped = Arc::new(AtomicBool::new(false));
    let stop = stopped.clone();
    let (denied, key_denied) = (Denied::default(), Denied::default());
    let noted = denied.clone();
    let watch = ConfigWatch::new(config_file);
    let key_noted = key_denied.clone();
    std::thread::Builder::new().name("loom-shared-link".into()).spawn(move || {
        let Ok(mut app) = App::open_embedded(cfg, &database, Caller::default(), Box::new(SystemClock)) else { return };
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        let mut live = Live { config: watch, key_denied: key_noted, ..Default::default() };
        while !stop.load(Ordering::Relaxed) {
            // An error while `link join` is between storing a new hub's token and committing its URL: wait, never connect.
            let linked = linked_hub(&mut app);
            noted.note(&linked);
            live.linked(&linked);
            if let Ok(Some(hub)) = linked {
                let pass = connected(&mut app, &hub, &runtime, &stop, &mut live);
                noted.note(&pass);
                if pull(&mut app, &hub).unwrap_or(false) {
                    live.wake = true;
                }
                live.tick(&mut app, &hub);
            }
            std::thread::sleep(PAUSE);
        }
    })?;
    Ok(LiveLink { stopped, denied, key_denied })
}

/// The background link's timers: parts and presence every couple of seconds, a full pass every minute, and a room
/// pass once the hub pushed something for the room (kept until one ran).
#[derive(Default)]
struct Live {
    exchange: Option<Instant>,
    fact_pass: Option<Instant>,
    wake: bool,
    /// A room pass that could not finish runs again no sooner than this.
    room_after: Option<Instant>,
    config: ConfigWatch,
    /// The team key's refusal: set where a full or room pass that ran returns it, cleared when one gets past it.
    key_denied: Denied,
}

/// The config file the link runs on, read again before each send: what it holds now is what may leave. It is
/// watched even before it exists (a launch on loom's defaults whose user file the repo picker writes later).
#[derive(Default)]
struct ConfigWatch {
    file: Option<PathBuf>,
    /// The text the active config was parsed from: only what was applied, so an edit is never taken as seen.
    applied: Option<String>,
}

impl ConfigWatch {
    fn new(file: Option<PathBuf>) -> ConfigWatch {
        ConfigWatch { file, applied: None }
    }

    /// Takes the file's settings when they differ from the ones applied. A file that isn't there yet leaves the
    /// running settings; one that can't be read or parsed stops the sends until it can, so a half-written privacy
    /// setting never leaves the old one in force.
    fn refresh(&mut self, app: &mut App) -> Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && self.applied.is_none() => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        if self.applied.as_deref() != Some(text.as_str()) {
            app.cfg = Config::layered(&text, &file.display().to_string())?;
            self.applied = Some(text);
        }
        Ok(())
    }
}

impl Live {
    fn tick(&mut self, app: &mut App, hub: &HttpTransport) {
        if self.config.refresh(app).is_err() {
            return;
        }
        if self.exchange.is_none_or(|at| at.elapsed() >= EXCHANGE) {
            let _ = publish(app, hub);
            self.exchange = Some(Instant::now());
        }
        if self.fact_pass.is_none_or(|at| at.elapsed() >= super::EVERY) {
            self.full(super::pass(app, hub, &super::rules::AllowList));
            self.fact_pass = Some(Instant::now());
        }
        if self.wake && self.room_after.is_none_or(|at| Instant::now() >= at) {
            self.room(super::room_pass(app, hub), app.clock.now());
        }
    }

    /// Without a hub (left, or never joined) no pass uses the team key, so its refusal goes with the link.
    fn linked(&mut self, linked: &Result<Option<HttpTransport>>) {
        if matches!(linked, Ok(None)) {
            self.key_denied.note(&Ok(()));
        }
    }

    /// A full pass that ran through clears the wake. One that ran notes its refusal of the team key, or clears it.
    fn full(&mut self, pass: Result<super::Pass>) {
        if pass.as_ref().is_ok_and(|p| p.joined_existing) {
            return;
        }
        self.key_denied.note(&pass);
        if pass.is_ok_and(|p| !p.room_owed) {
            self.wake = false;
        }
    }

    /// The wake stays until a room pass runs through: a backoff or an outage retries at the hub's deadline, or after
    /// a short pause. One that ran notes its refusal of the team key, or clears it.
    fn room(&mut self, left: Result<super::RoomLeft>, now: crate::clock::Ts) {
        if !matches!(left, Ok(super::RoomLeft::Held)) {
            self.key_denied.note(&left);
        }
        let wait = match left {
            Ok(super::RoomLeft::Done) => {
                self.wake = false;
                self.room_after = None;
                return;
            }
            Ok(super::RoomLeft::Held) => PAUSE,
            Ok(super::RoomLeft::Retry(Some(at))) => Duration::from_secs(at.secs_since(now) as u64),
            Ok(super::RoomLeft::Retry(None)) | Err(_) => EXCHANGE,
        };
        self.room_after = Some(Instant::now() + wait);
    }
}

fn connected(app: &mut App, hub: &HttpTransport, rt: &tokio::runtime::Runtime, stop: &AtomicBool, live: &mut Live) -> Result<()> {
    let after = cursor(app, hub)?;
    let mut ws = rt.block_on(hub.websocket(after))?;
    while !stop.load(Ordering::Relaxed) && !credential_changed(app, hub) {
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

    /// The person's Deny stays shown until a pass gets past it; any other failure leaves it as it was.
    #[test]
    fn a_denied_secret_is_shown_until_a_pass_gets_past_it() {
        let denied = Denied::default();
        let refusal: Result<()> = Err(system_store::denied());
        denied.note(&refusal);
        assert!(denied.get().is_some_and(|e| system_store::is_denied(&e)));
        denied.note::<()>(&Err(Error::internal("the hub is down")));
        assert!(denied.get().is_some(), "an outage doesn't hide the refusal");
        denied.note(&Ok(()));
        assert!(denied.get().is_none(), "a pass that got through clears it");
    }

    /// A team-key Deny in a full or room pass reaches the desktop even while reading the link (the hub token) goes
    /// through; a pass another process ran says nothing about it, and the next pass that gets past it clears it.
    #[test]
    fn a_team_key_refusal_in_a_pass_reaches_the_desktop() {
        let mut live = Live::default();
        let link = LiveLink { stopped: Arc::default(), denied: Denied::default(), key_denied: live.key_denied.clone() };
        let now: crate::clock::Ts = "2026-01-01T12:00:00Z".parse().unwrap();
        live.full(Err(system_store::denied()));
        link.denied.note(&Ok(()));
        assert!(link.denied().is_some_and(|e| system_store::is_denied(&e)), "the full pass's refusal is shown");
        live.full(Ok(super::super::Pass { joined_existing: true, ..Default::default() }));
        live.room(Ok(super::super::RoomLeft::Held), now);
        assert!(link.denied().is_some(), "a pass that didn't run leaves it");
        live.room(Ok(super::super::RoomLeft::Done), now);
        assert!(link.denied().is_none(), "a room pass that got past the key clears it");
        live.room(Err(system_store::denied()), now);
        assert!(link.denied().is_some(), "the room pass's refusal is shown");
    }

    /// Review of #7 round 9, S5: `loom link leave` after a team-key Deny clears the warning, so `shared.list` is
    /// empty again without a restart.
    #[test]
    fn leaving_the_hub_clears_a_team_key_refusal() {
        let mut live = Live::default();
        let link = LiveLink { stopped: Arc::default(), denied: Denied::default(), key_denied: live.key_denied.clone() };
        live.full(Err(system_store::denied()));
        live.linked(&Err(Error::internal("the store is busy")));
        assert!(link.denied().is_some(), "an unread link leaves it");
        live.linked(&Ok(None));
        assert!(link.denied().is_none(), "no hub, no team-key refusal");
    }

    /// A room backoff keeps the wake and retries at the hub's deadline; only a pass that ran
    /// through clears it.
    #[test]
    fn a_room_backoff_keeps_the_wake_until_the_deadline() {
        let now: crate::clock::Ts = "2026-01-01T12:00:00Z".parse().unwrap();
        let mut live = Live { wake: true, ..Default::default() };
        let before = Instant::now();
        live.room(Ok(super::super::RoomLeft::Retry(Some(now.plus(Duration::from_secs(120))))), now);
        assert!(live.wake);
        assert!(live.room_after.is_some_and(|at| at >= before + Duration::from_secs(119)), "{:?}", live.room_after);
        live.room(Err(Error::internal("offline")), now);
        assert!(live.wake && live.room_after.is_some());
        live.room(Ok(super::super::RoomLeft::Done), now);
        assert!(!live.wake && live.room_after.is_none());
    }

    /// What was sent is keyed by the credential that sent it, and a new token on disk ends the
    /// connection still using the old one.
    #[test]
    fn what_was_sent_is_remembered_per_credential() {
        let (old, new) = (HttpTransport::new("https://hub.example", "lhub_old"), HttpTransport::new("https://hub.example", "lhub_new"));
        assert_ne!(sent_key(&old, "parts"), sent_key(&new, "parts"));
        assert_eq!(sent_key(&old, "parts"), sent_key(&HttpTransport::new("https://hub.example", "lhub_old"), "parts"));
        assert!(!sent_key(&old, "parts").contains("lhub_old"), "the token itself is never stored");

        let dir = std::env::temp_dir().join(format!("loom-link-credential-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App {
            db: crate::store::Db::open(&dir.join("loom.db")).unwrap(),
            cfg: Config::layered("", "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-01-01T12:00:00Z".parse().unwrap())),
            caller: Caller::default(),
            json: false,
        };
        let token_file = dir.join(super::super::TOKEN_FILE);
        super::super::write_token(&token_file, "https://hub.example", "lhub_old").unwrap();
        assert!(!credential_changed(&mut app, &old));
        super::super::write_token(&token_file, "https://hub.example", "lhub_new").unwrap();
        assert!(credential_changed(&mut app, &old));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// `link join` stores the new hub's token before it commits the new URL: in between, nothing connects, so the
    /// new token never goes to the old hub.
    #[test]
    fn a_new_hubs_token_never_reaches_the_old_hub() {
        let dir = std::env::temp_dir().join(format!("loom-link-rejoin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App {
            db: crate::store::Db::open(&dir.join("loom.db")).unwrap(),
            cfg: Config::layered("", "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-01-01T12:00:00Z".parse().unwrap())),
            caller: Caller::default(),
            json: false,
        };
        let link = |url: &str| super::super::Linked { url: url.into(), person: "teammate-a".into(), prefix: "TEAM".into() };
        let token_file = dir.join(super::super::TOKEN_FILE);
        app.write(Source::Sync, |tx, _| super::super::set_linked(tx, &link("https://old.example"))).unwrap();
        super::super::write_token(&token_file, "https://old.example", "lhub_old").unwrap();
        let old = linked_hub(&mut app).unwrap().unwrap();
        assert_eq!((old.url.as_str(), old.token.as_str()), ("https://old.example", "lhub_old"));

        super::super::write_token(&token_file, "https://new.example", "lhub_new").unwrap();
        assert!(linked_hub(&mut app).is_err(), "the new token waits for its URL");
        assert!(credential_changed(&mut app, &old), "the open connection ends");

        app.write(Source::Sync, |tx, _| super::super::set_linked(tx, &link("https://new.example"))).unwrap();
        let new = linked_hub(&mut app).unwrap().unwrap();
        assert_eq!((new.url.as_str(), new.token.as_str()), ("https://new.example", "lhub_new"));

        std::fs::write(&token_file, "lhub_kept").unwrap();
        assert_eq!(linked_hub(&mut app).unwrap().unwrap().token, "lhub_kept", "a token stored before it named its hub");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A repo made private while the app is open stops its parts at the next send: the link reads its config file
    /// again, and a file it can't read stops the sends instead of leaving the old settings in force.
    #[test]
    fn a_repo_made_private_stops_its_parts_at_the_next_send() {
        let dir = std::env::temp_dir().join(format!("loom-link-config-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("loom.toml");
        let open = "[gh.repos]\nacme-app = \"acme/acme-app\"\n";
        std::fs::write(&file, open).unwrap();
        let mut app = App {
            db: crate::store::Db::open(&dir.join("loom.db")).unwrap(),
            cfg: Config::layered(open, "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-01-01T12:00:00Z".parse().unwrap())),
            caller: Caller::default(),
            json: false,
        };
        let shared: SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
        app.write(Source::Ui, |tx, ctx| {
            let hub = super::super::Linked { url: "https://hub.example".into(), person: "teammate-a".into(), prefix: "TEAM".into() };
            super::super::set_linked(tx, &hub)?;
            let input = crate::domain::input::WorkCreate {
                title: "Release notes".into(),
                kind: Some(crate::domain::model::WorkType::Docs),
                repo: Some("acme-app".into()),
                ..Default::default()
            };
            let local = ops::work::create(tx, ctx, &input)?.work.id;
            today_board::link(tx, ctx, &local, shared)
        })
        .unwrap();
        let parts = |app: &mut App| app.read(|r, ctx| outgoing_parts(r, ctx)).unwrap().len();
        let private = format!("{open}[link.private]\nrepos = [\"acme-app\"]\n");
        // The repo goes private between the app reading its config and the link starting to watch it.
        std::fs::write(&file, &private).unwrap();
        let mut watch = ConfigWatch::new(Some(file.clone()));
        watch.refresh(&mut app).unwrap();
        assert_eq!(parts(&mut app), 0, "the first send already holds the private repo back");
        std::fs::write(&file, open).unwrap();
        watch.refresh(&mut app).unwrap();
        assert_eq!(parts(&mut app), 1);
        std::fs::write(&file, &private).unwrap();
        watch.refresh(&mut app).unwrap();
        assert_eq!(parts(&mut app), 0, "the private repo's part no longer leaves");
        std::fs::remove_file(&file).unwrap();
        assert!(watch.refresh(&mut app).is_err(), "a config that went away stops the sends");

        // A launch on loom's defaults watches the user file before it exists, and takes it once it does.
        let later = dir.join("later.toml");
        let mut watch = ConfigWatch::new(Some(later.clone()));
        app.cfg = Config::layered(open, "test").unwrap();
        watch.refresh(&mut app).unwrap();
        assert_eq!(parts(&mut app), 1, "no file yet: the running settings stand");
        std::fs::write(&later, &private).unwrap();
        watch.refresh(&mut app).unwrap();
        assert_eq!(parts(&mut app), 0, "the file written later is taken");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A link belongs to the hub it was made on: after the laptop links to another hub, its parts and messages
    /// never name the old hub's shared ids there.
    #[test]
    fn links_stay_with_the_hub_they_were_made_on() {
        let dir = std::env::temp_dir().join(format!("loom-link-hub-bound-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut app = App {
            db: crate::store::Db::open(&dir.join("loom.db")).unwrap(),
            cfg: Config::layered("", "test").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-01-01T12:00:00Z".parse().unwrap())),
            caller: Caller::default(),
            json: false,
        };
        let hub = |url: &str| super::super::Linked { url: url.into(), person: "teammate-a".into(), prefix: "TEAM".into() };
        let shared: SharedId = "shared:01ARZ3NDEKTSV4RRFFQ69G5FAV".parse().unwrap();
        let local = app
            .write(Source::Ui, |tx, ctx| {
                super::super::set_linked(tx, &hub("https://old.example"))?;
                let input = crate::domain::input::WorkCreate {
                    title: "Release notes".into(),
                    kind: Some(crate::domain::model::WorkType::Docs),
                    ..Default::default()
                };
                let local = ops::work::create(tx, ctx, &input)?.work.id;
                today_board::link(tx, ctx, &local, shared)?;
                Ok(local)
            })
            .unwrap();
        let parts = |app: &mut App| app.read(|r, ctx| outgoing_parts(r, ctx)).unwrap().len();
        assert_eq!(parts(&mut app), 1);
        app.write(Source::Sync, |tx, _| super::super::set_linked(tx, &hub("https://new.example"))).unwrap();
        assert_eq!(parts(&mut app), 0, "the old hub's link stays off the new hub");
        assert_eq!(app.read(|r, _| today_board::linked_id(r, &local)).unwrap(), None);

        // A link from before hubs were kept: withheld while its hub can't be told, and given the hub the laptop
        // was linked to when it relinks, so it never reaches the next one.
        app.write(Source::Sync, |tx, _| {
            super::super::set_linked(tx, &hub("https://old.example"))?;
            tx.delete_meta(&format!("board.link_hub.{local}"))
        })
        .unwrap();
        assert_eq!(parts(&mut app), 0, "a link whose hub can't be told goes nowhere");
        app.write(Source::Sync, |tx, _| super::super::set_linked(tx, &hub("https://new.example"))).unwrap();
        assert_eq!(parts(&mut app), 0);
        app.write(Source::Sync, |tx, _| super::super::set_linked(tx, &hub("https://old.example"))).unwrap();
        assert_eq!(parts(&mut app), 1, "the relink kept it with the hub it was on");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Each token write goes through a temp file of its own: another write's file in flight (or one an older loom
    /// left under the fixed name) is never touched, and the write leaves none of its own. `link leave` removes them.
    #[test]
    fn token_writes_leave_no_bearer_token_behind() {
        let dir = std::env::temp_dir().join(format!("loom-link-token-temp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let token_file = dir.join(super::super::TOKEN_FILE);
        let in_flight = dir.join(format!("{}.new.1.ab", super::super::TOKEN_FILE));
        let fixed = dir.join(format!("{}.new", super::super::TOKEN_FILE));
        std::fs::write(&in_flight, "https://other.example\nlhub_other").unwrap();
        std::fs::write(&fixed, "https://old.example\nlhub_old").unwrap();
        super::super::write_token(&token_file, "https://hub.example", "lhub_one").unwrap();
        super::super::write_token(&token_file, "https://hub.example", "lhub_two").unwrap();
        assert_eq!(std::fs::read_to_string(&token_file).unwrap(), "https://hub.example\nlhub_two");
        assert_eq!(std::fs::read_to_string(&in_flight).unwrap(), "https://other.example\nlhub_other", "another write's file");
        assert_eq!(std::fs::read_to_string(&fixed).unwrap(), "https://old.example\nlhub_old", "nor the old fixed name");
        let temps = || {
            std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".new")).count()
        };
        assert_eq!(temps(), 2, "the writes left none of their own");
        super::super::remove_unfinished_tokens(&token_file);
        assert_eq!(temps(), 0, "what crashed writes left is gone");
        assert!(token_file.exists(), "the token itself is `link leave`'s to remove");
        let _ = std::fs::remove_dir_all(dir);
    }
}
