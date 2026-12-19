//! `loom bench`: board speed on a database the size of a busy one, measured the same way every time.
//! `seed` fills a new database with synthetic history (made-up items, sessions, PRs, messages and tool calls in the
//! proportions of three weeks of real use, never a copy of anyone's database); `board` times every read the board
//! makes (`GET /api/...`) on a database in-process, with the server's own handlers and its one database thread, and
//! prints p50, p95 and max per route. Neither touches the database the config names.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::Subcommand;
use serde::Serialize;
use serde_json::json;

use crate::cli::app::{App, Caller, Out};
use crate::clock::{self, Ts};
use crate::config::Config;
use crate::domain::event::{NewEvent, ty};
use crate::domain::input::{DecisionAsk, RunStart, WorkCreate};
use crate::domain::model::*;
use crate::domain::ops;
use crate::error::{Error, Result};
use crate::store::{Db, Store};

#[derive(Debug, Subcommand)]
pub enum BenchCmd {
    /// Fill a new database with synthetic history at the scale of three busy weeks.
    Seed {
        /// The database to create; refused when the file exists.
        #[arg(long)]
        db: PathBuf,
        /// Events to write: about 870,000, a busy laptop's whole log (170,000 was three weeks of what an
        /// agent may read of it).
        #[arg(long, default_value_t = 870_000)]
        events: u64,
        /// The random seed: the same seed and size give the same history.
        #[arg(long, default_value_t = 1)]
        seed: u64,
    },
    /// Time every board read on a database: p50, p95 and max per route.
    Board {
        #[arg(long)]
        db: PathBuf,
        /// Requests per route.
        #[arg(long, default_value_t = 20)]
        runs: u32,
        /// The p95 every route must stay under; a route over it fails the run (exit 3).
        #[arg(long, default_value_t = 150)]
        budget_ms: u64,
        /// Only routes whose path contains this.
        #[arg(long)]
        only: Option<String>,
    },
    /// Load the Now and Room pages as a browser does (every request a page makes on load, six at a time) while a
    /// writer appends events like busy sessions do: p50, p95 and max per page.
    Pages {
        #[arg(long)]
        db: PathBuf,
        /// Loads per page.
        #[arg(long, default_value_t = 20)]
        runs: u32,
        /// Events the writer appends per second, mostly tool calls (0: no writer).
        #[arg(long, default_value_t = 5)]
        writes_per_sec: u32,
        /// The p95 every page must stay under; a page over it fails the run (exit 3).
        #[arg(long, default_value_t = 150)]
        budget_ms: u64,
    },
}

/// The database the config names: the bench never seeds or times it.
fn refuse_real(cfg: &Config, db: &Path) -> Result<()> {
    let real = cfg.store.db_path()?;
    let same = |a: &Path, b: &Path| match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    };
    if same(&real, db) {
        return Err(Error::refused("loom bench never runs on the database your config names; give it a scratch file"));
    }
    Ok(())
}

/// The meta row `seed` leaves, which `board` and `pages` look for.
pub const SEEDED_KEY: &str = "bench.seeded";

/// A database `loom bench seed` made, opened for timing. Any other database is refused, read before it is opened, so
/// the bench never opens (and so never migrates or writes to) a copy of someone's real history.
fn seeded_app(cfg: Config, db: &Path, json: bool) -> Result<App> {
    if !db.is_file() {
        return Err(Error::usage(format!("{} is no database: `loom bench seed --db {0}` first", db.display())));
    }
    if !crate::store::readonly::has_meta(db, SEEDED_KEY)? {
        return Err(Error::refused(format!(
            "{} was not made by `loom bench seed`: the bench times synthetic history only",
            db.display()
        )));
    }
    bench_app(cfg, db, json)
}

fn bench_app(cfg: Config, db: &Path, json: bool) -> Result<App> {
    Ok(App {
        db: Db::open(db)?,
        cfg,
        clock: clock::from_env()?,
        caller: Caller { check_ancestors: false, ..Default::default() },
        json,
    })
}

pub fn run(cmd: BenchCmd, json: bool) -> Result<Out> {
    // The built-in config, so the timings are the same on any laptop (no clones, repos or people of the user's);
    // the user's config only names the database the bench refuses.
    let user = Config::load()?;
    let cfg = Config::parse(crate::config::BUILT_IN, "built-in")?;
    match cmd {
        BenchCmd::Seed { db, events, seed } => {
            refuse_real(&user, &db)?;
            if db.exists() {
                return Err(Error::refused(format!(
                    "{} exists: `loom bench seed` only creates a new database",
                    db.display()
                )));
            }
            let mut app = bench_app(cfg, &db, json)?;
            let started = Instant::now();
            let made = seed_history(&mut app, events, seed)?;
            let mark = json!({ "events": made.events, "seed": seed }).to_string();
            app.db.write(|tx| tx.set_meta(SEEDED_KEY, &mark))?;
            let secs = started.elapsed().as_secs_f64();
            let text = format!(
                "Seeded {}: {} events, {} items, {} sessions, {} runs, {} PRs, {} decisions, {} messages in {secs:.0}s",
                db.display(),
                made.events,
                made.items,
                made.sessions,
                made.runs,
                made.prs,
                made.decisions,
                made.messages
            );
            Out::new(&made, text)
        }
        BenchCmd::Board { db, runs, budget_ms, only } => {
            refuse_real(&user, &db)?;
            let mut app = seeded_app(cfg, &db, json)?;
            let paths = routes(&mut app)?;
            let paths: Vec<String> =
                paths.into_iter().filter(|p| only.as_deref().is_none_or(|o| p.contains(o))).collect();
            let timed = crate::server::bench(app, move |addr| time_routes(addr, &paths, runs.max(1)))?;
            let budget = Duration::from_millis(budget_ms);
            let rows: Vec<Timing> =
                timed.into_iter().map(|(path, status, times)| Timing::of(path, status, times)).collect();
            let over: Vec<&Timing> =
                rows.iter().filter(|t| t.p95_ms > budget.as_millis() as f64 || t.status >= 400).collect();
            let mut lines =
                vec![format!("{:<44} {:>6} {:>8} {:>8} {:>8}", "route", "status", "p50 ms", "p95 ms", "max ms")];
            for t in &rows {
                lines.push(format!(
                    "{:<44} {:>6} {:>8.1} {:>8.1} {:>8.1}",
                    t.path, t.status, t.p50_ms, t.p95_ms, t.max_ms
                ));
            }
            let report = json!({"routes": rows, "runs": runs, "budget_ms": budget_ms});
            if !over.is_empty() {
                let names: Vec<String> =
                    over.iter().map(|t| format!("{} ({:.0} ms, {})", t.path, t.p95_ms, t.status)).collect();
                println!("{}", lines.join("\n"));
                return Err(Error::refused(format!(
                    "over the {budget_ms} ms p95 budget or failing: {}",
                    names.join(", ")
                ))
                .with_details(report));
            }
            lines.push(format!("every route under {budget_ms} ms at p95 ({runs} runs each)"));
            Out::new(&report, lines.join("\n"))
        }
        BenchCmd::Pages { db, runs, writes_per_sec, budget_ms } => {
            refuse_real(&user, &db)?;
            let mut app = seeded_app(cfg.clone(), &db, json)?;
            let pages = pages(&mut app)?;
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let writer = (writes_per_sec > 0).then(|| start_writer(cfg, db.clone(), writes_per_sec, stop.clone()));
            let loads = crate::server::bench(app, move |addr| load_pages(addr, &pages, runs.max(1)));
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let written = match writer {
                Some(w) => w.join().map_err(|_| Error::internal("the bench writer panicked"))??,
                None => 0,
            };
            let loads = loads?;
            let budget = Duration::from_millis(budget_ms);
            let mut lines = vec![format!(
                "{:<8} {:>8} {:>8} {:>8}   {}",
                "page", "p50 ms", "p95 ms", "max ms", "slowest request at p95"
            )];
            let mut rows = Vec::new();
            let mut over = Vec::new();
            for (page, times, requests) in loads {
                let t = Timing::of(page.to_string(), 200, times);
                let mut slow: Vec<Timing> =
                    requests.into_iter().map(|(path, status, times)| Timing::of(path, status, times)).collect();
                slow.sort_by(|a, b| b.p95_ms.total_cmp(&a.p95_ms));
                let failing: Vec<&Timing> = slow.iter().filter(|r| r.status >= 400 || r.status == 0).collect();
                if t.p95_ms > budget.as_millis() as f64 || !failing.is_empty() {
                    over.push(format!(
                        "{page} ({:.0} ms{})",
                        t.p95_ms,
                        if failing.is_empty() { "" } else { ", a request failed" }
                    ));
                }
                let worst = slow.first().map(|r| format!("{} {:.0} ms", r.path, r.p95_ms)).unwrap_or_default();
                lines.push(format!("{:<8} {:>8.1} {:>8.1} {:>8.1}   {worst}", t.path, t.p50_ms, t.p95_ms, t.max_ms));
                rows.push(json!({"page": t.path, "p50_ms": t.p50_ms, "p95_ms": t.p95_ms, "max_ms": t.max_ms, "requests": slow}));
            }
            lines.push(format!("writer: {written} events while the pages loaded ({writes_per_sec}/s asked)"));
            let report = json!({"pages": rows, "runs": runs, "budget_ms": budget_ms, "events_written": written});
            if !over.is_empty() {
                println!("{}", lines.join("\n"));
                return Err(Error::refused(format!(
                    "over the {budget_ms} ms p95 budget or failing: {}",
                    over.join(", ")
                ))
                .with_details(report));
            }
            lines.push(format!("every page under {budget_ms} ms at p95 ({runs} loads each)"));
            Out::new(&report, lines.join("\n"))
        }
    }
}

/// Each path `runs` times in turn: its last status and its times. One warm-up request per path first, untimed: the
/// board's server runs for days, and its first read of a page after starting fills the OS's cache of the file.
fn time_routes(addr: std::net::SocketAddr, paths: &[String], runs: u32) -> Vec<(String, u16, Vec<Duration>)> {
    let mut out = Vec::new();
    for p in paths {
        let _ = crate::server::bench_request(addr, p, None);
        let mut times = Vec::new();
        let mut status = 0;
        for _ in 0..runs {
            let started = Instant::now();
            status = crate::server::bench_request(addr, p, None).unwrap_or(0);
            times.push(started.elapsed());
        }
        out.push((p.clone(), status, times));
    }
    out
}

/// What a page asks for when it opens: `live.svelte.ts`'s board, agents, home and directory, the page view, and the
/// page's own reads (`NowPage.svelte`, `RoomPage.svelte`).
const LIVE: [&str; 4] = ["/api/board", "/api/agents", "/api/home", "/api/directory"];
/// Every page the board has a read of its own for, with an item, a run and a decision from the history.
fn pages(app: &mut App) -> Result<Vec<(String, Vec<String>)>> {
    let ids = ids(app)?;
    let mut out: Vec<(String, Vec<String>)> = vec![
        ("/now".into(), vec!["/api/now".into()]),
        (
            "/room".into(),
            ["/api/room/channels", "/api/cards", "/api/room/pins", "/api/room/owner", "/api/room/items"]
                .map(String::from)
                .to_vec(),
        ),
        ("/".into(), vec!["/api/now".into()]),
        ("/progress".into(), vec!["/api/progress".into()]),
        ("/insights".into(), vec!["/api/insights".into()]),
        ("/train".into(), vec!["/api/train".into(), "/api/releases".into()]),
        ("/coord".into(), vec!["/api/coord".into(), "/api/capacity".into()]),
        ("/roadmap".into(), vec!["/api/roadmap".into(), "/api/epics".into()]),
        (
            format!("/work/{}", ids.work),
            vec![
                format!("/api/work/{}", ids.work),
                format!("/api/work/{}/handoff", ids.work),
                format!("/api/work/{}/why", ids.work),
                format!("/api/room/status/{}", ids.work),
            ],
        ),
    ];
    if !ids.run.is_empty() {
        out.push((format!("/runs/{}", ids.run), vec![format!("/api/runs/{}", ids.run)]));
    }
    Ok(out)
}

/// A browser's connections to one host over HTTP/1.1.
const BROWSER_CONNECTIONS: usize = 6;
const BETWEEN_LOADS: Duration = Duration::from_millis(250);

type PageLoads = Vec<(String, Vec<Duration>, Vec<(String, u16, Vec<Duration>)>)>;

/// Opens each page `runs` times, its requests six at a time, after one untimed load each (see `time_routes`): how
/// long each load took until its last response, and each request's status and times.
fn load_pages(addr: std::net::SocketAddr, pages: &[(String, Vec<String>)], runs: u32) -> PageLoads {
    let mut out: PageLoads = Vec::new();
    for (page, own) in pages {
        let mut requests: Vec<(String, Option<String>)> = LIVE.iter().map(|p| (p.to_string(), None)).collect();
        requests.extend(own.iter().map(|p| (p.to_string(), None)));
        requests.push(("/api/views".into(), Some(json!({ "page": page }).to_string())));
        let mut loads = Vec::new();
        let mut each: Vec<(u16, Vec<Duration>)> = vec![(0, Vec::new()); requests.len()];
        for i in 0..=runs {
            let started = Instant::now();
            let next = std::sync::atomic::AtomicUsize::new(0);
            let done = std::sync::Mutex::new(Vec::new());
            std::thread::scope(|s| {
                for _ in 0..BROWSER_CONNECTIONS.min(requests.len()) {
                    s.spawn(|| {
                        loop {
                            let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some((path, body)) = requests.get(n) else { return };
                            let at = Instant::now();
                            let status = crate::server::bench_request(addr, path, body.as_deref()).unwrap_or(0);
                            if let Ok(mut d) = done.lock() {
                                d.push((n, status, at.elapsed()));
                            }
                        }
                    });
                }
            });
            if i > 0 {
                loads.push(started.elapsed());
                for (n, status, t) in done.into_inner().unwrap_or_default() {
                    each[n].0 = status;
                    each[n].1.push(t);
                }
            }
            std::thread::sleep(BETWEEN_LOADS);
        }
        let requests =
            requests.into_iter().zip(each).map(|((path, _), (status, times))| (path, status, times)).collect();
        out.push((page.clone(), loads, requests));
    }
    out
}

/// Appends events at `per_sec` on a connection of its own, as busy sessions' hooks do: mostly tool calls, then usage
/// samples, test runs and messages, by the database's live builders. Returns how many it wrote.
fn start_writer(
    cfg: Config,
    db: PathBuf,
    per_sec: u32,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<Result<u64>> {
    std::thread::spawn(move || {
        let mut app = bench_app(cfg.clone(), &db, false)?;
        let mut st = SeedState::default();
        app.read(|r, _| {
            let runs = r.runs(&crate::store::RunQuery {
                kind: Some(RunKind::Builder),
                states: crate::domain::ops::live_states(),
                ..Default::default()
            })?;
            for run in runs {
                if let (Some(sid), Some(work)) = (run.session_id, run.work_id) {
                    st.sessions.push(sid.clone());
                    st.live_runs.push((run.id, sid, work));
                }
            }
            Ok(())
        })?;
        let mut rng = Rng(7);
        let mut done = Seeded::default();
        let every = Duration::from_secs_f64(1.0 / per_sec as f64);
        let mut written = 0;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            let step = match rng.below(100) {
                0..80 => Step::Tool,
                80..90 => Step::Usage,
                90..95 => Step::Test,
                _ => Step::Message,
            };
            let now = app.clock.now();
            let before = app.read(|r, _| r.last_seq())?;
            app.db.write(|tx| st.apply(tx, &cfg, now, &step, &mut rng, &mut done))?;
            written += (app.read(|r, _| r.last_seq())? - before).max(0) as u64;
            std::thread::sleep(every);
        }
        Ok(written)
    })
}

#[derive(Clone, Debug, Serialize)]
struct Timing {
    path: String,
    status: u16,
    p50_ms: f64,
    p95_ms: f64,
    max_ms: f64,
}

impl Timing {
    fn of(path: String, status: u16, mut times: Vec<Duration>) -> Timing {
        times.sort();
        let at = |q: f64| {
            let i = ((times.len() as f64 * q).ceil() as usize).saturating_sub(1).min(times.len().saturating_sub(1));
            times.get(i).map(|d| d.as_secs_f64() * 1000.0).unwrap_or_default()
        };
        Timing { path, status, p50_ms: at(0.5), p95_ms: at(0.95), max_ms: at(1.0) }
    }
}

/// Every board read (the router's GET routes, the search and doc reader aside: they read the search index and the
/// file system, not the event history), with ids taken from the database for the routes that need one.
/// The rows the routes about one thing are timed on.
struct Ids {
    work: String,
    run: String,
    session: String,
    decision: String,
    msg: Option<String>,
}

/// An item with a merged PR (the item page then reads PRs, checks and releases), a builder run, an open decision and
/// the newest message.
fn ids(app: &mut App) -> Result<Ids> {
    app.read(|r, _| {
        let merged = r.prs(&crate::store::PrQuery { states: vec![PrState::Merged], ..Default::default() })?;
        let work = match merged.iter().find_map(|p| p.work_id.clone()) {
            Some(w) => w,
            None => r
                .works(&crate::store::WorkQuery { limit: Some(1), ..Default::default() })?
                .first()
                .map(|w| w.id.clone())
                .unwrap_or_else(|| "ENG-1".into()),
        };
        let runs = r.runs(&crate::store::RunQuery {
            kind: Some(RunKind::Builder),
            states: ExecState::ALL.to_vec(),
            limit: Some(1),
            ..Default::default()
        })?;
        let run = runs.first().map(|x| x.id.clone()).unwrap_or_default();
        let session = runs.first().and_then(|x| x.session_id.clone()).unwrap_or_default();
        let decisions =
            r.decisions(&crate::store::DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
        let decision = decisions.first().map(|d| d.id.clone()).unwrap_or_else(|| "D-1".into());
        let msg = r
            .events(&crate::store::EventQuery {
                kinds: vec![ty::MSG_SENT.into()],
                limit: Some(1),
                newest_first: true,
                ..Default::default()
            })?
            .first()
            .map(|e| format!("M-{}", e.seq));
        Ok(Ids { work, run, session, decision, msg })
    })
}

fn routes(app: &mut App) -> Result<Vec<String>> {
    let Ids { work, run, session, decision, msg } = ids(app)?;
    let mut out: Vec<String> = [
        "/api/board",
        "/api/coord",
        "/api/planned",
        "/api/roadmap",
        "/api/overview",
        "/api/today",
        "/api/directory",
        "/api/room",
        "/api/room/channels",
        "/api/room/threads",
        "/api/room/digest",
        "/api/room/pins",
        "/api/room/owner",
        "/api/room/items",
        "/api/room/desk",
        "/api/artefacts",
        "/api/mistakes",
        "/api/learning",
        "/api/views",
        "/api/insights",
        "/api/events",
        "/api/feed",
        "/api/progress",
        "/api/team",
        "/api/decisions",
        "/api/decisions/conflicts",
        "/api/train",
        "/api/review",
        "/api/settings",
        "/api/now",
        "/api/cards",
        "/api/epics",
        "/api/rules",
        "/api/settings/runtime",
        "/api/agents",
        "/api/home",
        "/api/sync",
        "/api/releases",
        "/api/capacity",
        "/api/kpi",
        "/api/status",
        "/api/perf",
        "/api/flow",
        "/api/digest",
        "/api/room/search?q=export",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    out.extend([
        format!("/api/work/{work}"),
        format!("/api/work/{work}/handoff"),
        format!("/api/work/{work}/why"),
        format!("/api/room/status/{work}"),
    ]);
    // The routes about one row, when the history has one.
    if !run.is_empty() {
        out.extend([format!("/api/sessions/{session}"), format!("/api/runs/{run}")]);
    }
    if decision != "D-1" {
        out.push(format!("/api/decisions/{decision}"));
    }
    out.extend(msg.map(|m| format!("/api/room/messages/{m}")));
    Ok(out)
}

/// What `seed` made.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Seeded {
    pub events: u64,
    pub items: u64,
    pub sessions: u64,
    pub runs: u64,
    pub prs: u64,
    pub decisions: u64,
    pub messages: u64,
}

/// splitmix64: a small deterministic generator, so a seed gives the same history on every machine.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }

    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

const WORDS: [&str; 24] = [
    "billing",
    "alerts",
    "invoices",
    "login",
    "search",
    "export",
    "webhooks",
    "reports",
    "renewals",
    "dashboard",
    "audit",
    "quota",
    "retries",
    "onboarding",
    "email",
    "tokens",
    "cache",
    "pagination",
    "import",
    "settings",
    "metrics",
    "domains",
    "certificates",
    "schedules",
];
const VERBS: [&str; 8] = ["fix", "add", "speed up", "clean up", "split", "harden", "measure", "document"];
const REPOS: [&str; 4] = ["acme-app", "acme-api", "acme-infra", "acme-web"];
const COMMANDS: [&str; 10] = [
    "git status --short",
    "cargo test --locked -p acme-core billing",
    "pnpm -C web test src/lib/format.test.ts",
    "rg -n \"fn settle\" src",
    "git log --oneline -5",
    "go test ./internal/billing/...",
    "ls -la internal",
    "git diff --stat origin/main...HEAD",
    "loom work show ENG-12",
    "make lint",
];

fn phrase(rng: &mut Rng) -> String {
    format!("{} {} {}", rng.pick(&VERBS), rng.pick(&WORDS), rng.pick(&WORDS))
}

/// One step of the synthetic timeline.
enum Step {
    Item,
    Session,
    Builder,
    EndRun,
    Pr,
    Merge,
    Decision,
    Answer,
    Message,
    Tool,
    Usage,
    Lock,
    Test,
    Commit,
}

/// Writes about `events` events of three weeks ending now, in the proportions of a busy laptop: mostly tool calls,
/// then usage, locks and messages, with items, sessions, builder runs, PRs and decisions under them. The timeline is
/// written in time order, so event order and timestamps agree as they do in real use.
fn seed_history(app: &mut App, events: u64, seed: u64) -> Result<Seeded> {
    let mut rng = Rng(seed);
    let scale = (events as f64 / 170_000.0).max(0.001);
    let n = |base: f64| ((base * scale).round() as u64).max(1);
    let mut plan: Vec<(u64, Step)> = Vec::new();
    let span_ms: u64 = 21 * 24 * 3600 * 1000;
    fn add(plan: &mut Vec<(u64, Step)>, rng: &mut Rng, span_ms: u64, count: u64, step: fn() -> Step) {
        for _ in 0..count {
            plan.push((rng.below(span_ms), step()));
        }
    }
    add(&mut plan, &mut rng, span_ms, n(500.0), || Step::Item);
    add(&mut plan, &mut rng, span_ms, n(60.0), || Step::Session);
    add(&mut plan, &mut rng, span_ms, n(1_000.0), || Step::Builder);
    add(&mut plan, &mut rng, span_ms, n(950.0), || Step::EndRun);
    add(&mut plan, &mut rng, span_ms, n(830.0), || Step::Pr);
    add(&mut plan, &mut rng, span_ms, n(780.0), || Step::Merge);
    add(&mut plan, &mut rng, span_ms, n(840.0), || Step::Decision);
    add(&mut plan, &mut rng, span_ms, n(780.0), || Step::Answer);
    add(&mut plan, &mut rng, span_ms, n(4_400.0), || Step::Message);
    add(&mut plan, &mut rng, span_ms, n(9_400.0), || Step::Usage);
    add(&mut plan, &mut rng, span_ms, n(7_100.0), || Step::Lock);
    add(&mut plan, &mut rng, span_ms, n(4_800.0), || Step::Test);
    add(&mut plan, &mut rng, span_ms, n(2_800.0), || Step::Commit);
    // Tool calls fill the rest: the steps above write about one and a half events each.
    let others = plan.len() as u64 * 3 / 2;
    add(&mut plan, &mut rng, span_ms, events.saturating_sub(others), || Step::Tool);
    plan.sort_by_key(|(t, _)| *t);
    // The first items and sessions come first: every other step needs one.
    let (head, rest): (Vec<_>, Vec<_>) = plan.into_iter().partition(|(_, s)| matches!(s, Step::Item | Step::Session));
    let first: Vec<(u64, Step)> = head;
    let start = app.clock.now().minus(Duration::from_millis(span_ms));
    let at = |t: u64| start.plus(Duration::from_millis(t));

    let mut st = SeedState::default();
    let cfg = app.cfg.clone();
    // Items and sessions spread over the span too, but written ahead so later steps have something to hang on.
    let mut done = Seeded::default();
    for chunk in first.chunks(200) {
        app.db.write(|tx| {
            for (t, step) in chunk {
                st.apply(tx, &cfg, at(*t), step, &mut rng, &mut done)?;
            }
            Ok(())
        })?;
    }
    for chunk in rest.chunks(2_000) {
        app.db.write(|tx| {
            for (t, step) in chunk {
                st.apply(tx, &cfg, at(*t), step, &mut rng, &mut done)?;
            }
            Ok(())
        })?;
    }
    done.events = app.read(|r, _| r.last_seq())? as u64;
    Ok(done)
}

#[derive(Default)]
struct SeedState {
    items: Vec<String>,
    sessions: Vec<String>,
    live_runs: Vec<(String, String, String)>,
    ended_runs: Vec<(String, String, String)>,
    open_prs: Vec<(String, String)>,
    open_decisions: Vec<String>,
    pr_n: i64,
}

fn sid_caller(sid: &str) -> Caller {
    Caller { session_id: Some(sid.to_string()), check_ancestors: false, ..Default::default() }
}

impl SeedState {
    fn apply(
        &mut self,
        tx: &mut dyn crate::store::Tx,
        cfg: &Config,
        now: Ts,
        step: &Step,
        rng: &mut Rng,
        done: &mut Seeded,
    ) -> Result<()> {
        let owner = Caller { check_ancestors: false, ..Default::default() };
        let ctx_of = |tx: &mut dyn crate::store::Tx, who: &Caller| who.resolve(&*tx, cfg, now, Source::Cli);
        match step {
            Step::Item => {
                let input = WorkCreate {
                    title: format!("{} ({})", phrase(rng), self.items.len() + 1),
                    body_md: format!("## Why\n{}\n\n## Proof\n- a test shows it", phrase(rng)),
                    kind: Some(*rng.pick(&[WorkType::Feature, WorkType::Bug, WorkType::Chore])),
                    repo: Some(rng.pick(&REPOS).to_string()),
                    areas: vec![rng.pick(&WORDS).to_string()],
                    horizon: Some(*rng.pick(&[Horizon::Now, Horizon::Next, Horizon::Later])),
                    proofs: vec!["a test shows it".into()],
                    ..Default::default()
                };
                let ctx = ctx_of(tx, &owner)?;
                self.items.push(ops::work::create(tx, &ctx, &input)?.work.id);
                done.items += 1;
            }
            Step::Session => {
                let sid = format!("{:08x}-0000-4000-8000-{:012x}", rng.next() as u32, self.sessions.len());
                let ctx = ctx_of(tx, &sid_caller(&sid))?;
                ops::session::start(tx, &ctx, &sid, Some("/w/acme-app"), "startup", None)?;
                let name = format!("acme-{}", self.sessions.len() + 1);
                ops::claim::name_session(tx, &ctx, Some(&sid), &name)?;
                self.sessions.push(sid);
                done.sessions += 1;
            }
            Step::Builder => {
                let (Some(sid), Some(work)) = (self.pick_session(rng), self.pick_item(rng)) else { return Ok(()) };
                let agent = format!("a{:016x}", rng.next());
                let input = RunStart {
                    kind: RunKind::Builder,
                    work_id: Some(work.clone()),
                    domains: vec![],
                    queue: false,
                    enforce: false,
                    session_id: None,
                    agent_id: Some(agent.clone()),
                    parent_run_id: None,
                    model: Some("model-a".into()),
                    cc_version: None,
                    cwd: Some(format!("/w/{}", work.to_lowercase())),
                    branch: Some(format!("{}-{}", work.to_lowercase(), rng.pick(&WORDS))),
                    transcript_path: None,
                    promote: None,
                };
                let who = Caller { actor_id: Some("agent:builder".into()), ..sid_caller(&sid) };
                let ctx = ctx_of(tx, &who)?;
                if let Ok(run) = ops::run::start(tx, &ctx, &input)? {
                    self.live_runs.push((run.id, sid, work));
                    done.runs += 1;
                }
            }
            Step::EndRun => {
                if self.live_runs.is_empty() {
                    return Ok(());
                }
                let i = rng.below(self.live_runs.len() as u64) as usize;
                let (run, sid, work) = self.live_runs.swap_remove(i);
                let ctx = ctx_of(tx, &sid_caller(&sid))?;
                let outcome = if rng.chance(90) { RunOutcome::Completed } else { RunOutcome::Failed };
                ops::run::stop(tx, &ctx, &run, outcome, Some("done: the change and its tests"))?;
                if self.ended_runs.len() < 200 {
                    self.ended_runs.push((run, sid, work));
                }
            }
            Step::Pr => {
                let Some(work) = self.pick_item(rng) else { return Ok(()) };
                self.pr_n += 1;
                let repo = rng.pick(&REPOS);
                let url = format!("https://github.com/acme/{repo}/pull/{}", self.pr_n);
                let files: Vec<String> = (0..1 + rng.below(6))
                    .map(|_| format!("src/{}/{}.rs", rng.pick(&WORDS), rng.pick(&WORDS)))
                    .collect();
                let pr = Pr {
                    url: url.clone(),
                    repo: format!("acme/{repo}"),
                    number: self.pr_n,
                    author_id: Some(cfg.me.id.clone()),
                    branch: Some(format!("{}-{}", work.to_lowercase(), self.pr_n)),
                    base: Some("main".into()),
                    work_id: Some(work.clone()),
                    also_work: vec![],
                    title: Some(phrase(rng)),
                    state: PrState::Open,
                    review: PrReview::None,
                    awaiting: PrAwaiting::Owner,
                    review_rounds: rng.below(3) as u32,
                    ci: CiState::Success,
                    checks: json!([]),
                    head_sha: Some(format!("{:040x}", rng.next() as u128 * 7919)),
                    merge_sha: None,
                    opened_at: Some(now),
                    merged_at: None,
                    synced_at: now,
                    detail: PrDetail { changed_files: Some(files.len() as u32), files, ..Default::default() },
                };
                tx.upsert_pr(&pr)?;
                let ctx = ctx_of(tx, &owner)?;
                let ev =
                    NewEvent::new(ty::PR_OPENED, "service:gh", Source::Sync).work(Some(&work)).subject(url.as_str());
                ops::emit(tx, &ctx, ev.dedupe(format!("bench-open:{url}")))?;
                self.open_prs.push((url, work));
                done.prs += 1;
            }
            Step::Merge => {
                if self.open_prs.is_empty() {
                    return Ok(());
                }
                let i = rng.below(self.open_prs.len() as u64) as usize;
                let (url, work) = self.open_prs.swap_remove(i);
                if let Some(mut pr) = tx.pr(&url)? {
                    let merge = format!("{:040x}", rng.next() as u128 * 104_729);
                    pr.state = PrState::Merged;
                    pr.merge_sha = Some(merge.clone());
                    pr.merged_at = Some(now);
                    pr.awaiting = PrAwaiting::None;
                    tx.upsert_pr(&pr)?;
                    let ctx = ctx_of(tx, &owner)?;
                    let ev = NewEvent::new(ty::PR_MERGED, "service:gh", Source::Sync)
                        .work(Some(&work))
                        .subject(url.as_str())
                        .data(json!({"merge_sha": merge}));
                    ops::emit(tx, &ctx, ev.dedupe(format!("bench-merge:{url}")))?;
                }
            }
            Step::Decision => {
                let Some(sid) = self.pick_session(rng) else { return Ok(()) };
                let work = self.pick_item(rng);
                let n = done.decisions + 1;
                let input = DecisionAsk {
                    kind: DecisionKind::Decision,
                    what: format!("Question {n} on {}: {} or {}", phrase(rng), phrase(rng), phrase(rng)),
                    ask: format!("Which way for case {n}?"),
                    unblocks: format!("step {n} of {}", work.clone().unwrap_or_default()),
                    options: vec!["Approve".into(), "Hold".into()],
                    gate_for: None,
                    work_id: work,
                };
                let ctx = ctx_of(tx, &sid_caller(&sid))?;
                if let Ok(d) = ops::decide::ask(tx, &ctx, &input) {
                    self.open_decisions.push(d.id);
                    done.decisions += 1;
                }
            }
            Step::Answer => {
                if self.open_decisions.is_empty() {
                    return Ok(());
                }
                let i = rng.below(self.open_decisions.len() as u64) as usize;
                let id = self.open_decisions.swap_remove(i);
                let ctx = ctx_of(tx, &owner)?;
                if ops::decide::answer(tx, &ctx, &id, "Approve").is_ok() {
                    let _ = ops::decide::done(tx, &ctx, &id);
                }
            }
            Step::Message => {
                let (Some(from), Some(to)) = (self.pick_session(rng), self.pick_session(rng)) else { return Ok(()) };
                if from == to {
                    return Ok(());
                }
                let ctx = ctx_of(tx, &sid_caller(&from))?;
                let text = format!("{}: can you take over {}?", phrase(rng), phrase(rng));
                let ask = ops::msg::Post { kind: ops::msg::Kind::Request, to: Some(to.clone()), text, ..Default::default() };
                if ops::msg::post(tx, &ctx, &ask).is_ok() {
                    done.messages += 1;
                    // The recipient's next hook takes its mail, as in real use; a few stay waiting.
                    if rng.chance(95) {
                        let q = crate::store::EventQuery { inbox_for: Some(to.clone()), ..Default::default() };
                        let seqs: Vec<i64> = tx.events(&q)?.iter().map(|e| e.seq).collect();
                        tx.set_delivered(&seqs, &to, now)?;
                    }
                }
            }
            Step::Tool | Step::Usage | Step::Lock | Step::Test | Step::Commit => {
                let Some((run, sid, work)) = self.pick_run(rng) else { return Ok(()) };
                let who = Caller { run_id: Some(run.clone()), ..sid_caller(&sid) };
                let ctx = ctx_of(tx, &who)?;
                let ev = match step {
                    Step::Tool => NewEvent::new(ty::TOOL_BASH, &ctx.actor.id, Source::Hook)
                        .subject(rng.pick(&COMMANDS).to_string())
                        .data(json!({"ok": rng.chance(95)})),
                    Step::Usage => NewEvent::new(ty::RUN_USAGE, &ctx.actor.id, Source::Hook).subject(run.clone()).data(
                        json!({"tokens_in": rng.below(4_000), "tokens_out": rng.below(2_000), "cache_read": rng.below(90_000)}),
                    ),
                    Step::Lock => NewEvent::new(ty::LOCK_ACQUIRED, &ctx.actor.id, Source::Cli)
                        .subject("heavy")
                        .data(json!({"command": rng.pick(&COMMANDS), "pid": rng.below(90_000), "host": "acme-laptop"})),
                    Step::Test => NewEvent::new(ty::TEST_RAN, &ctx.actor.id, Source::Hook).outcome(if rng.chance(90) {
                        "ok"
                    } else {
                        "fail"
                    }),
                    _ => NewEvent::new(ty::COMMIT_SEEN, &ctx.actor.id, Source::Hook)
                        .subject(format!("{:040x}", rng.next() as u128 * 31))
                        .data(json!({"sha": format!("{:040x}", rng.next() as u128 * 37), "message": phrase(rng)})),
                };
                let ev = ev.work(Some(&work));
                let ev = NewEvent { session_id: Some(sid.clone()), run_id: Some(run.clone()), ..ev };
                ops::emit(tx, &ctx, ev)?;
                // A hook's call is the run's and its session's sign of life, as in real use; without it a
                // session's last sign of life sat weeks before its newest events.
                ops::run::heartbeat(tx, &ctx, &run)?;
                if matches!(step, Step::Lock) {
                    let rel =
                        NewEvent::new(ty::LOCK_RELEASED, &ctx.actor.id, Source::Cli).subject("heavy").work(Some(&work));
                    ops::emit(tx, &ctx, NewEvent { session_id: Some(sid), run_id: Some(run), ..rel })?;
                }
            }
        }
        Ok(())
    }

    fn pick_item(&self, rng: &mut Rng) -> Option<String> {
        (!self.items.is_empty()).then(|| rng.pick(&self.items).clone())
    }

    fn pick_session(&self, rng: &mut Rng) -> Option<String> {
        (!self.sessions.is_empty()).then(|| rng.pick(&self.sessions).clone())
    }

    /// A live builder run, else one that ended (its session went on working around it).
    fn pick_run(&self, rng: &mut Rng) -> Option<(String, String, String)> {
        match (self.live_runs.is_empty(), self.ended_runs.is_empty()) {
            (false, _) => Some(rng.pick(&self.live_runs).clone()),
            (true, false) => Some(rng.pick(&self.ended_runs).clone()),
            (true, true) => None,
        }
    }
}
