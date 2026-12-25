//! `loom serve` and the web board.

mod api;
mod assets;
mod auth;
mod background;
mod desk;
pub(crate) mod embed;
mod guest;
mod labels;
mod login;
pub mod machine;
pub(crate) mod markdown;
mod owner;
pub mod perf;
mod reader;
mod recent;
mod reexec;
mod search;
mod stream;
pub(crate) mod token;
mod worker;

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderValue, header};
use axum::middleware;
use axum::response::Response;
use axum::routing::{any, get, post};
use clap::Args;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops;
use crate::error::{Error, Result};
use crate::store::Store;

pub const DEFAULT_PORT: u16 = 7878;
const SWEEP_EVERY: Duration = Duration::from_secs(60);
const SWEEPER: &str = "service:loom";

#[derive(Debug, Args)]
pub struct ServeArgs {
    #[arg(long, default_value_t = DEFAULT_PORT)]
    pub port: u16,
    /// Listen on a non-loopback address (the token is still required).
    #[arg(long)]
    pub bind: Option<String>,
    /// Don't sync GitHub in the background (tests; `loom sync gh` still works).
    #[arg(long)]
    pub no_sync: bool,
    /// The board says it shows demo data (`pnpm demo` starts it so), and links out to GitHub nowhere.
    #[arg(long)]
    pub demo: bool,
}

#[derive(Debug, Args)]
pub struct UiArgs {
    #[arg(long, default_value_t = DEFAULT_PORT)]
    pub port: u16,
    /// Print the one-time sign-in link instead of opening a browser.
    #[arg(long)]
    pub print_url: bool,
}

/// Set on every response, so `loom ui` sends the token only to a loom server.
const MARKER: (&str, &str) = ("x-loom", "1");

#[derive(Clone)]
pub struct Shared {
    db: worker::DbHandle,
    hub: stream::Hub,
    auth: Arc<auth::Auth>,
    demo: bool,
    search: search::SearchHandle,
    /// v3: slow reads (the train, an item's proof matrix) kept until a fact they read changes.
    facts: Arc<api::FactCache>,
    /// The folders the doc reader serves.
    docs: Arc<crate::doc::Roots>,
    /// The guest routes' rate limit.
    guests: Arc<guest::Limiter>,
    /// Each route's recent times, measured by the server itself.
    perf: Arc<perf::Perf>,
    /// The session cards, shared by the reads a page opens at once (`api::shared_cards`).
    cards: Arc<recent::Every<(i64, Vec<ops::cards::Card>)>>,
    /// The machine's processes and ports, probed at most every few seconds.
    host: Arc<recent::Every<api::HostProbe>>,
}

/// 127.0.0.1 unless `--bind` names another address.
pub fn listen_addr(args: &ServeArgs) -> Result<SocketAddr> {
    let ip = match &args.bind {
        None => IpAddr::V4(Ipv4Addr::LOCALHOST),
        Some(b) => b.parse().map_err(|_| Error::usage(format!("--bind takes an IP address, not {b:?}")))?,
    };
    Ok(SocketAddr::new(ip, args.port))
}

fn log_path(app: &App) -> PathBuf {
    app.db.path().parent().map(|d| d.join("serve.log")).unwrap_or_else(|| PathBuf::from("serve.log"))
}

fn is_agent(app: &App) -> bool {
    app.caller.has_env_signal()
        || (app.caller.check_ancestors && crate::cli::ancestry::agent_ancestor(&app.cfg.agent.ancestors))
}

/// The same signals that make a CLI caller an agent: an agent starts the board only under full access, never
/// in the way `agent_refusal` names, and that use is recorded.
fn owner_or_granted(app: &mut App, what: &str, agent_refusal: Option<&str>) -> Result<()> {
    if !is_agent(app) {
        return Ok(());
    }
    app.write(Source::Cli, |tx, ctx| {
        let owner = ctx.as_owner(&format!(
            "`loom {what}` is the owner's; run it in your own terminal, not from an agent session"
        ))?;
        if let Some(refusal) = agent_refusal {
            return Err(Error::refused(refusal));
        }
        ops::grant::used(tx, &owner, what)
    })
}

pub fn serve(app: &mut App, args: ServeArgs) -> Result<Out> {
    let addr = listen_addr(&args)?;
    let wide = (!addr.ip().is_loopback())
        .then_some("an agent's `loom serve` listens on 127.0.0.1 only, even under full access");
    owner_or_granted(app, "serve", wide)?;
    // The board is the owner's, whoever started the server (an agent only under full access).
    app.db.set_viewer(None);
    let listener =
        std::net::TcpListener::bind(addr).map_err(|e| Error::refused(format!("cannot listen on {addr}: {e}")))?;
    listener.set_nonblocking(true)?;
    let local = listener.local_addr()?;
    // A re-exec hands the token over (read before any thread starts: it clears its variable). Otherwise search
    // starts first: the Keychain read can wait on a prompt (a new binary is a new signature), and the index must not.
    let handed = token::inherited();
    let search = search::start(app.db.path().to_path_buf(), app.cfg.clone(), !args.no_sync)?;
    let token = match handed {
        Some(t) => t,
        None => token::load_or_create(app.db.path())?,
    };

    app.db.map_for_reads()?;
    let (db, jobs) = worker::channel(app, worker::READERS)?;
    let state = Shared {
        db,
        hub: stream::start_poller()?,
        auth: Arc::new(auth::Auth::new(token.clone(), local.port(), Some(addr.ip()))),
        demo: args.demo,
        search,
        facts: Arc::default(),
        docs: Arc::new(crate::doc::Roots::from_config(&app.cfg, app.db.path())),
        guests: Arc::default(),
        perf: Arc::default(),
        cards: Arc::default(),
        host: Arc::default(),
    };
    let sweeper = state.db.clone();
    let perf_writer = (state.db.clone(), state.perf.clone());
    if !args.no_sync {
        crate::link::spawn_background(app.db.path().to_path_buf(), app.cfg.clone());
    }
    let syncer = (!args.no_sync).then(|| state.db.clone());
    let interval = app.cfg.sync_interval()?;
    let jira_interval = Some(app.cfg.jira.interval()?).filter(|t| app.cfg.jira.enabled() && !t.is_zero());
    let router = router(state);
    std::thread::Builder::new().name("loom-http".into()).spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
        let result = rt.map_err(|e| e.to_string()).and_then(|rt| {
            rt.block_on(async move {
                tokio::spawn(sweep_runs_and_waits(sweeper));
                tokio::spawn(write_perf(perf_writer.0, perf_writer.1));
                if let Some(db) = syncer.clone().filter(|_| !interval.is_zero()) {
                    tokio::spawn(background::sync_github(db, interval));
                }
                if let (Some(db), Some(every)) = (syncer, jira_interval) {
                    tokio::spawn(background::sync_jira(db, every));
                }
                let l = tokio::net::TcpListener::from_std(listener)?;
                axum::serve(l, router).await
            })
            .map_err(|e| e.to_string())
        });
        if let Err(e) = result {
            crate::errln!("loom serve: {e}");
            std::process::exit(1);
        }
    })?;

    if !addr.ip().is_loopback() {
        crate::errln!("loom serve: listening on {local}, reachable beyond this machine; the token is still required");
    }
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "loom serve: http://{local} (open the board with `loom ui`)");
    let _ = out.flush();
    drop(out);

    reexec::watch(token)?;
    worker::run_jobs(app, jobs);
    Out::new(&json!({ "stopped": true }), "loom serve: stopped")
}

/// Marks silent runs lost while the board is open, so a crashed builder shows without a CLI call, and ends waits that
/// fired or passed their deadline while nobody looked.
async fn sweep_runs_and_waits(db: worker::DbHandle) {
    let mut tick = tokio::time::interval(SWEEP_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if let Err(e) = sweep_runs(&db).await {
            crate::errln!("loom serve: lost-run sweep: {}", e.message);
        }
        if let Err(e) = background::settle_waits(&db).await {
            crate::errln!("loom serve: wait sweep: {e}");
        }
    }
}

/// The run sweep with the transcripts its verdicts need, read between a read and a short write.
async fn sweep_runs(db: &worker::DbHandle) -> crate::error::Result<()> {
    let candidates = db.read(|r, ctx| ops::supervise::transcript_candidates(r, ctx.cfg, ctx.now)).await?;
    let read = tokio::task::spawn_blocking(move || {
        ops::supervise::read_transcripts(&candidates, &ops::supervise::transcript_roots())
    });
    let seen = read.await.map_err(|e| crate::error::Error::internal(format!("transcript read: {e}")))?;
    db.write_as(SWEEPER, Source::Sync, move |tx, ctx| ops::run::sweep_seen(tx, ctx, &seen)).await?;
    Ok(())
}

fn router(state: Shared) -> Router {
    let routed = timed(routes(), state.clone())
        .layer(middleware::from_fn_with_state(state.clone(), auth::guard))
        .layer(middleware::map_response(security_headers))
        .with_state(state.clone());
    // Labels are read before the routes match (a layer on `routed` would run after), so `Path` reads created ids.
    Router::new().fallback_service(routed).layer(middleware::from_fn_with_state(state, labels::labeled))
}

/// Every matched route timed by the server (`perf`), inside the sign-in guard.
fn timed(r: Router<Shared>, state: Shared) -> Router<Shared> {
    r.route_layer(middleware::from_fn_with_state(state, perf::time))
}

/// Writes the route timings to the database once a minute, for `loom perf` in another process, and runs the
/// database's housekeeping once an hour.
async fn write_perf(db: worker::DbHandle, perf: Arc<perf::Perf>) {
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut minutes: u64 = 0;
    loop {
        tick.tick().await;
        minutes += 1;
        // Hourly housekeeping on the write connection (`SqliteStore::maintain`).
        if minutes % 60 == 0
            && let Err(e) = db.call(|app| app.db.maintain()).await
        {
            crate::errln!("loom serve: housekeeping: {}", e.message);
        }
        // Rollups an older binary left behind without an event are rebuilt.
        if minutes % 60 == 0 {
            match db.call(|app| app.db.write(|tx| tx.reconcile_rollups())).await {
                Ok(true) => crate::errln!("loom serve: the rollups had drifted from the log; rebuilt them"),
                Ok(false) => {}
                Err(e) => crate::errln!("loom serve: rollup check: {}", e.message),
            }
        }
        let mut snap = perf.snapshot();
        if snap.routes.is_empty() {
            continue;
        }
        let r = db
            .write(move |tx, ctx| {
                snap.at = Some(ctx.now);
                let text = serde_json::to_string(&snap).map_err(|e| Error::internal(e.to_string()))?;
                tx.set_meta(perf::META_KEY, &text)
            })
            .await;
        if let Err(e) = r {
            crate::errln!("loom serve: route timings: {}", e.message);
        }
    }
}

/// Every route, without the sign-in guard (`router` adds it; `bench` times the handlers on their own).
fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/board", get(api::board))
        .route("/api/coord", get(api::coord))
        .route("/api/work", post(api::create))
        .route("/api/work/{id}", get(api::show).patch(api::edit))
        .route("/api/work/{id}/move", post(api::move_work))
        .route("/api/work/{id}/plan", post(api::plan_work))
        .route("/api/work/{id}/handoff", get(api::get_handoff).put(api::put_handoff))
        .route("/api/planned", get(api::planned))
        .route("/api/roadmap", get(api::roadmap))
        .route("/api/roadmap/seen", post(api::roadmap_seen))
        .route("/api/work/{id}/decompose", post(api::decompose))
        .route("/api/overview", get(api::overview))
        .route("/api/today", get(api::today))
        .route("/api/planned/issues", post(api::plan_issue))
        .route("/api/planned/issues/park", post(api::park_issues))
        .route("/api/sessions/{id}", get(api::session))
        .route("/api/sessions/{id}/messages", post(api::message_session))
        .route("/api/areas/release", post(api::release_area))
        .route("/api/work/{id}/comments", post(api::comment))
        .route("/api/comments/{id}", axum::routing::patch(api::edit_comment).delete(api::delete_comment))
        .route("/api/directory", get(api::directory))
        .route("/api/room", get(api::room))
        .route("/api/room/messages", post(api::room_post))
        .route("/api/room/messages/{id}", get(api::room_message))
        .route("/api/room/channels", get(api::room_channels))
        .route("/api/room/stream", get(api::room_stream))
        .route("/api/room/read", post(api::room_read))
        .route("/api/room/search", get(api::room_search))
        .route("/api/room/threads", get(api::room_threads))
        .route("/api/room/threads/{id}", get(api::room_thread))
        .route("/api/room/digest", get(api::room_digest))
        .route("/api/room/pins", get(api::pins).post(api::add_pin))
        .route("/api/room/owner", get(desk::overview))
        .route("/api/room/owner/seen", post(desk::seen))
        .route("/api/room/items", get(desk::items))
        .route("/api/room/status/{id}", get(desk::status))
        .route("/api/room/desk", get(desk::threads))
        .route("/api/room/desk/{id}", get(desk::thread))
        .route(
            "/api/room/uploads",
            post(desk::upload).layer(axum::extract::DefaultBodyLimit::max(ops::artefact::MAX_BYTES + 1)),
        )
        .route("/api/room/pins/{id}/remove", post(api::remove_pin))
        .route("/api/artefacts", get(api::artefacts))
        .route("/api/artefacts/{id}/file", get(api::artefact_file))
        .route("/api/mistakes", get(api::mistakes))
        .route("/api/learning", get(api::learning))
        .route("/api/mistakes/{id}/notes", post(api::note_mistake))
        .route("/api/views", get(api::views).put(api::put_views))
        .route("/api/insights", get(api::insights))
        .route("/api/events", get(api::events))
        .route("/api/feed", get(api::feed))
        .route("/api/progress", get(api::progress))
        .route("/api/team", get(api::team))
        .route("/api/team/sealed", get(owner::team_sealed))
        .route("/api/team/sealed/{id}/open", post(owner::open_sealed))
        .route("/api/stream", get(stream::sse))
        .route("/api/decisions", get(api::decisions))
        .route("/api/decisions/conflicts", get(api::conflicts))
        .route("/api/decisions/{id}/answer", post(api::answer))
        .route("/api/decisions/{id}/supersede", post(api::supersede))
        .route("/api/decisions/{id}/card", get(owner::decision_card))
        .route("/api/decisions/{id}/explain", post(owner::explain))
        .route("/api/train", get(api::train))
        .route("/api/review", get(api::review))
        .route("/api/settings", get(api::settings))
        .route("/api/now", get(owner::now))
        .route("/api/cards", get(owner::cards))
        .route("/api/now/presence", post(owner::presence))
        .route("/api/views", post(owner::page_view))
        .route("/api/plans/{id}", get(api::live_plan))
        .route("/api/epics", get(api::epic_rows))
        .route("/api/epics/{id}", get(api::epic_row))
        .route("/api/plans/{id}/report", get(api::plan_report).post(api::record_plan_report))
        .route("/api/rules", get(owner::rules).post(owner::add_rule))
        .route("/api/rules/{id}/confirm", post(owner::confirm_rule))
        .route("/api/rules/{id}/retire", post(owner::retire_rule))
        .route("/api/settings/runtime", get(owner::runtime_settings))
        .route("/api/settings/runtime/{key}", post(owner::set_setting))
        .route("/api/settings/runtime/{key}/confirmation", post(owner::setting_confirmation))
        .route("/api/capacity", post(api::set_capacity))
        .route("/api/review/{repo}", axum::routing::put(api::put_review))
        .route("/api/decisions/{id}/done", post(api::done))
        .route("/api/decisions/{id}/drop", post(api::drop))
        .route("/api/agents", get(api::agents))
        .route("/api/home", get(api::home))
        .route("/api/sync", get(api::sync_health).post(api::sync_now))
        .route("/api/work/{id}/prs/link", post(api::link_pr))
        .route("/api/work/{id}/prs/dismiss", post(api::dismiss_pr))
        .route("/api/work/{id}/issues", post(api::link_issue))
        .route("/api/work/{id}/issues/unlink", post(api::unlink_issue))
        .route("/api/claims/release", post(api::release_claim))
        .route("/api/sessions/{id}/name", post(api::name_session))
        .route("/api/runs/{id}", get(api::run))
        .route("/api/decisions/{id}", get(api::decision))
        .route("/api/decisions/{id}/task", get(api::task))
        .route("/api/releases", get(api::releases))
        .route("/api/capacity", get(api::capacity))
        .route("/api/kpi", get(api::kpi))
        .route("/api/status", get(api::status))
        .route("/api/perf", get(api::perf))
        .route("/api/flow", get(api::flow))
        .route("/api/digest", get(api::digest))
        .route("/api/plans/{id}/burnup", get(api::burn_up))
        .route("/api/work/{id}/why", get(api::why))
        .route("/api/preview", post(api::preview))
        .route("/api/render", post(api::render))
        .route("/api/search", get(api::search))
        .route("/api/search/preview", get(api::search_preview))
        .route("/api/search/chat", get(api::search_chat))
        .route("/api/search/recent", get(api::search_recent))
        .route("/api/search/related", get(api::search_related))
        .route("/api/search/log", post(api::search_log).delete(api::search_log_clear))
        .route("/api/search/stats", get(api::search_stats))
        .route("/api/search/mark", post(api::search_mark))
        .route("/api/docs/view", get(reader::get_view))
        .route("/api/docs/file/{*path}", get(reader::get_file))
        .route("/api/docs/recent", get(reader::get_recent))
        .route("/api/guest/room", get(guest::room))
        .route("/api/guest/messages", post(guest::send))
        .route("/api/guest/read", post(guest::read))
        .route("/api/{*rest}", any(api::not_found))
        .route("/guest", get(guest::page))
        .route("/guest.js", get(guest::script))
        .route("/login", get(auth::login))
        .route("/login/probe", get(auth::probe))
        .fallback(assets::serve)
}

/// The board's web app for any path no route takes (the hub serves the same app in its team view).
pub async fn assets_fallback(uri: axum::http::Uri) -> Response {
    assets::serve(uri).await
}

/// Random hex from the system's generator.
pub fn random_hex(bytes: usize) -> Result<String> {
    token::random_hex(bytes)
}

/// `loom bench`: serves the routes over `app`'s database on a loopback port of its own (no sign-in, no sync, no
/// search indexing, no event poller) and runs `client` against it, returning what it returns. The database thread
/// and read connections are the server's own (`worker`), so a route waits on them as it does in use.
pub fn bench<T: Send + 'static>(mut app: App, client: impl FnOnce(SocketAddr) -> T + Send + 'static) -> Result<T> {
    app.db.map_for_reads()?;
    let (db, jobs) = worker::channel(&app, worker::READERS)?;
    let path = app.db.path().to_path_buf();
    let state = Shared {
        db,
        hub: tokio::sync::broadcast::channel(16).0,
        auth: Arc::new(auth::Auth::new(token::random_hex(32)?, 0, None)),
        demo: false,
        search: search::queries_only(path, app.cfg.clone())?,
        facts: Arc::default(),
        docs: Arc::new(crate::doc::Roots::from_config(&app.cfg, app.db.path())),
        guests: Arc::default(),
        perf: Arc::default(),
        cards: Arc::default(),
        host: Arc::default(),
    };
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    listener.set_nonblocking(true)?;
    let addr = listener.local_addr()?;
    let app_router = timed(routes(), state.clone()).with_state(state);
    std::thread::Builder::new().name("loom-bench-http".into()).spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build();
        if let Ok(rt) = rt {
            let _ = rt.block_on(async move {
                let l = tokio::net::TcpListener::from_std(listener)?;
                axum::serve(l, app_router).await
            });
        }
    })?;
    let client = std::thread::Builder::new().name("loom-bench-client".into()).spawn(move || client(addr))?;
    // The jobs run here until the client is done; the server's handle to the queue stays open, so stop on the
    // client's end instead of on the channel closing.
    loop {
        match jobs.recv_timeout(Duration::from_millis(20)) {
            Ok(job) => worker::run_one(&mut app, job),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if client.is_finished() => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    client.join().map_err(|_| Error::internal("the bench client panicked"))
}

/// One plain HTTP/1.1 request on loopback (`body` makes it a JSON POST): the response's status, the body read to
/// its end.
pub fn bench_request(addr: SocketAddr, path: &str, body: Option<&str>) -> std::io::Result<u16> {
    let mut s = TcpStream::connect(addr)?;
    s.set_read_timeout(Some(Duration::from_secs(60)))?;
    match body {
        None => write!(s, "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?,
        Some(b) => write!(
            s,
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{b}",
            b.len()
        )?,
    }
    let mut buf = Vec::new();
    s.read_to_end(&mut buf)?;
    let head = String::from_utf8_lossy(&buf[..buf.len().min(64)]).into_owned();
    Ok(head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0))
}

/// A response that set its own policy keeps it (the doc reader's raw files, framed by the board).
async fn security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; \
             connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'",
            ),
        );
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if !h.contains_key(header::X_FRAME_OPTIONS) {
        h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(MARKER.0, HeaderValue::from_static(MARKER.1));
    res
}

/// Starts the server if needed and opens the board in the browser.
pub fn ui(app: &mut App, args: UiArgs) -> Result<Out> {
    let link = args.print_url.then_some(
        "an agent can't take the sign-in link, even under full access: whoever signs in with it acts as the owner \
         on the board, unattributed. Open the board with `loom ui`; agents act through `loom` commands",
    );
    owner_or_granted(app, "ui", link)?;
    let (addr, started) = ensure_serving(app, args.port)?;
    let link = sign_in_link(app, addr, None)?;
    if args.print_url {
        return Out::new(&json!({ "url": link, "started": started }), link);
    }
    open_browser(&link, "run `loom ui --print-url` and open the link yourself")?;
    let url = format!("http://{addr}/");
    let text =
        if started { format!("loom: started the server; board at {url}") } else { format!("loom: board at {url}") };
    Out::new(&json!({ "url": url, "started": started }), text)
}

/// The board on `port`, started when nothing listens there; `true` when this call started it.
fn ensure_serving(app: &App, port: u16) -> Result<(SocketAddr, bool)> {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let token = token::load_or_create(app.db.path())?;
    let started = !listening(addr);
    if !started && !proves_token(addr, &token) {
        return Err(Error::refused(format!(
            "port {port} is in use by something that can't prove it is this loom serve; stop it or pass --port"
        )));
    }
    if started {
        let log_path = log_path(app);
        let log = std::fs::OpenOptions::new().create(true).append(true).open(&log_path)?;
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.args(["serve", "--port", &port.to_string()]).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
        crate::sys::own_group(&mut cmd);
        cmd.spawn()?;
        if !(0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            listening(addr) && proves_token(addr, &token)
        }) {
            return Err(Error::internal(format!("loom serve did not start; see {}", log_path.display())));
        }
    }
    Ok((addr, started))
}

/// A one-time sign-in link that lands on `next` (a board path) or the home page.
fn sign_in_link(app: &mut App, addr: SocketAddr, next: Option<&str>) -> Result<String> {
    let now = app.clock.now();
    let code = app.db.write(|tx| login::issue(tx, addr.port(), now))?;
    let next = next.map(|n| format!("&next={}", markdown::encode_path(n))).unwrap_or_default();
    Ok(format!("http://{addr}/login?c={code}{next}"))
}

/// `fallback` says what to do instead; it never repeats a sign-in link.
fn open_browser(url: &str, fallback: &str) -> Result<()> {
    // Windows hands a URL to the default browser through the shell's URL handler (no `start`, whose quoting
    // would split a link at `&`).
    let (opener, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    let status = Command::new(opener).args(args).arg(url).status()?;
    if !status.success() {
        return Err(Error::internal(format!("{opener} failed; {fallback}")));
    }
    Ok(())
}

#[derive(Debug, Args)]
pub struct DocOpenArgs {
    /// The document: markdown, text, code, CSV/TSV, an image, PDF or HTML (relative to the current folder).
    pub path: PathBuf,
    /// The item the document belongs to.
    #[arg(long)]
    pub work: Option<String>,
    #[arg(long, default_value_t = DEFAULT_PORT)]
    pub port: u16,
    /// Print the reader link without opening a browser.
    #[arg(long)]
    pub no_open: bool,
}

/// `loom doc open <path>` shows a document rendered in the board, in the owner's browser. The owner's own
/// call starts the board and signs in like `loom ui`; an agent's opens the reader on a board that is already running
/// (the owner's browser is signed in), and never starts one or takes a sign-in link.
pub fn doc_open(app: &mut App, args: DocOpenArgs) -> Result<Out> {
    let path = if args.path.is_absolute() { args.path.clone() } else { std::env::current_dir()?.join(&args.path) };
    let roots = crate::doc::Roots::from_config(&app.cfg, app.db.path());
    let d = roots.resolve(&path)?;
    let real = d.path.to_string_lossy().into_owned();
    let work = args.work.clone();
    app.write(Source::Cli, |tx, ctx| ops::doc::opened(tx, ctx, &real, d.kind, work.as_deref()))?;
    let page = format!("{}{}", markdown::READER, markdown::encode_path(&real));
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), args.port);
    let url = format!("http://{addr}{page}");
    let agent = is_agent(app);
    let running = listening(addr) && answers_as_loom(addr);
    let (state, opened) = if args.no_open {
        (if running { "running" } else { "not_running" }, false)
    } else if agent {
        if running {
            open_browser(&url, &format!("open {url} yourself"))?;
        }
        (if running { "running" } else { "not_running" }, running)
    } else {
        let (addr, started) = ensure_serving(app, args.port)?;
        let fallback = format!("run `loom ui`, then open {url}");
        open_browser(&sign_in_link(app, addr, Some(&page))?, &fallback)?;
        (if started { "started" } else { "running" }, true)
    };
    let text = match (opened, state) {
        (true, _) => format!("loom: opened {} in the board: {url}", d.path.display()),
        (false, "running") => format!("loom: {url}"),
        _ => format!(
            "loom: the board is not running, so nothing opened; the owner finds it under Docs after `loom ui`: {url}"
        ),
    };
    Out::new(&json!({ "url": url, "path": real, "kind": d.kind, "server": state, "opened": opened }), text)
}

/// Any loom serve answers with the `x-loom` marker; enough to send a reader link to (no token is involved).
fn answers_as_loom(addr: SocketAddr) -> bool {
    let probe = || -> std::io::Result<String> {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(500))?;
        s.set_read_timeout(Some(Duration::from_secs(2)))?;
        write!(s, "GET /login/probe HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
        let mut head = Vec::new();
        s.take(16 * 1024).read_to_end(&mut head)?;
        Ok(String::from_utf8_lossy(&head).into_owned())
    };
    probe().is_ok_and(|reply| {
        let head = reply.split("\r\n\r\n").next().unwrap_or_default();
        head.lines().skip(1).any(|l| {
            l.split_once(':').is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case(MARKER.0) && v.trim() == MARKER.1)
        })
    })
}

fn listening(addr: SocketAddr) -> bool {
    TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
}

/// Sends a fresh nonce to `/login/probe`; only a server holding the token answers with the right HMAC
/// for this port. The `x-loom` marker alone is just a liveness hint (the Work panel uses it).
fn proves_token(addr: SocketAddr, token: &str) -> bool {
    let Ok(nonce) = token::random_hex(16) else { return false };
    let probe = || -> std::io::Result<String> {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(500))?;
        s.set_read_timeout(Some(Duration::from_secs(2)))?;
        write!(s, "GET /login/probe?n={nonce} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
        let mut head = Vec::new();
        s.take(16 * 1024).read_to_end(&mut head)?;
        Ok(String::from_utf8_lossy(&head).into_owned())
    };
    let want = login::proof(token, &nonce, &addr.to_string());
    probe().is_ok_and(|reply| {
        let head = reply.split("\r\n\r\n").next().unwrap_or_default();
        head.lines().skip(1).any(|l| {
            l.split_once(':')
                .is_some_and(|(k, v)| k.trim().eq_ignore_ascii_case("x-loom-proof") && auth::same(v.trim(), &want))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_and_ui_default_to_port_7878() {
        use clap::Parser;
        let port = |args: &[&str]| match crate::cli::Cli::try_parse_from(args).unwrap().cmd {
            crate::cli::Command::Serve(a) => a.port,
            crate::cli::Command::Ui(a) => a.port,
            _ => unreachable!(),
        };
        assert_eq!((port(&["loom", "serve"]), port(&["loom", "ui"])), (7878, 7878));
    }

    #[test]
    fn loopback_unless_bind_is_given() {
        let a = listen_addr(&ServeArgs { port: 7878, bind: None, no_sync: false, demo: false }).unwrap();
        assert!(a.ip().is_loopback());
        let b =
            listen_addr(&ServeArgs { port: 7878, bind: Some("0.0.0.0".into()), no_sync: false, demo: false }).unwrap();
        assert!(b.ip().is_unspecified());
        assert!(
            listen_addr(&ServeArgs { port: 7878, bind: Some("example.com".into()), no_sync: false, demo: false })
                .is_err()
        );
    }
}
