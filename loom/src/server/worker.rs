use std::panic::AssertUnwindSafe;
use std::sync::mpsc;

use tokio::sync::oneshot;

use crate::cli::app::App;
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::model::Source;
use crate::domain::ops::{self, Ctx};
use crate::error::{Error, Result};
use crate::store::{Db, Reader, Store, Tx};

pub type Job = Box<dyn FnOnce(&mut App) + Send>;
type ReadJob = Box<dyn FnOnce(&mut Db, &Config, Ts) + Send>;

/// The read connections `loom serve` opens beside its write connection. One per connection a browser
/// opens to the board (six over HTTP/1.1), so a page's first reads all run at once instead of three waiting.
pub const READERS: usize = 6;

/// The server's write connection stays on the thread that runs `loom serve`; handlers send it closures. Reads go to
/// a few read-only connections of their own: WAL lets them run beside the writer and each other, so a slow
/// read no longer queues a page's other reads, or a write, behind it.
#[derive(Clone)]
pub struct DbHandle {
    jobs: mpsc::Sender<Job>,
    reads: Option<mpsc::Sender<ReadJob>>,
}

/// The handle and the write queue `run_jobs` drains, with `readers` read connections on threads of their own (none
/// when the app's clock can't be handed to another thread: every read then runs on the write thread, as before).
pub fn channel(app: &App, readers: usize) -> Result<(DbHandle, mpsc::Receiver<Job>)> {
    let (tx, rx) = mpsc::channel();
    let reads = match app.clock.detached().filter(|_| readers > 0) {
        // A read connection that can't open (another binary moved the schema on since the writer opened it) leaves
        // every read on the write thread, as before LOOM-566, instead of stopping the server.
        Some(_) => match start_readers(app, readers) {
            Ok(tx) => Some(tx),
            Err(e) => {
                crate::errln!("loom serve: reads stay on the write connection: {}", e.message);
                None
            }
        },
        None => None,
    };
    Ok((DbHandle { jobs: tx, reads }, rx))
}

fn start_readers(app: &App, n: usize) -> Result<mpsc::Sender<ReadJob>> {
    let (tx, rx) = mpsc::channel::<ReadJob>();
    let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
    // Every connection opens before any thread starts: one that fails leaves no reader behind.
    let dbs = (0..n).map(|_| Db::open_reader(app.db.path())).collect::<Result<Vec<_>>>()?;
    for (i, mut db) in dbs.into_iter().enumerate() {
        let clock = app.clock.detached().ok_or_else(|| Error::internal("the clock can't be shared"))?;
        let cfg = app.cfg.clone();
        let rx = rx.clone();
        std::thread::Builder::new().name(format!("loom-read-{i}")).spawn(move || {
            let _local = crate::gh::heads::local_only();
            loop {
                // One reader takes the next job; the lock is held only while waiting for it.
                let job = match rx.lock() {
                    Ok(q) => q.recv(),
                    Err(_) => return,
                };
                let Ok(job) = job else { return };
                let now = clock.now();
                if std::panic::catch_unwind(AssertUnwindSafe(|| job(&mut db, &cfg, now))).is_err() {
                    db.end_open_read();
                    crate::errln!("loom serve: a read panicked");
                }
            }
        })?;
    }
    Ok(tx)
}

impl DbHandle {
    pub async fn call<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut App) -> Result<T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let stopped = || Error::internal("the database thread stopped");
        self.jobs
            .send(Box::new(move |app| {
                let _ = tx.send(f(app));
            }))
            .map_err(|_| stopped())?;
        rx.await.map_err(|_| stopped())?
    }
}

impl DbHandle {
    /// One write transaction acting as the owner.
    pub async fn write<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut dyn Tx, &Ctx) -> Result<T> + Send + 'static,
    {
        self.call(move |app| {
            let now = app.clock.now();
            let App { db, cfg, .. } = app;
            db.write(|tx| f(tx, &owner(cfg, now)))
        })
        .await
    }

    /// One write transaction for the server's own background work, as a service actor.
    pub async fn write_as<T, F>(&self, actor_id: &'static str, source: Source, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut dyn Tx, &Ctx) -> Result<T> + Send + 'static,
    {
        self.call(move |app| {
            let now = app.clock.now();
            let App { db, cfg, .. } = app;
            db.write(|tx| {
                let actor = ops::actor_for(&*tx, actor_id)?;
                f(tx, &Ctx { cfg, now, actor, session_id: None, run_id: None, source, grant: None, on_behalf_of: None })
            })
        })
        .await
    }

    /// Several write transactions for the server's background work, as a service actor, on a connection of its own
    /// on a blocking thread: other writers, the server's own included, get the lock between `f`'s steps. Without a
    /// clock another thread can own (a test's), the steps run on the write thread.
    pub async fn steps_as<T, F>(&self, actor_id: &'static str, source: Source, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Steps) -> Result<T> + Send + 'static,
    {
        let own = self.call(|app| Ok(app.clock.detached().map(|c| (app.db.path().to_path_buf(), app.cfg.clone(), c))));
        match own.await? {
            Some((path, cfg, clock)) => tokio::task::spawn_blocking(move || {
                // The server's own open migrated the schema: this one only checks it.
                let mut db = Db::open_peer(&path)?;
                f(&mut Steps { db: &mut db, cfg: &cfg, clock: &*clock, actor_id, source })
            })
            .await
            .map_err(|e| Error::internal(e.to_string()))?,
            None => {
                self.call(move |app| {
                    let App { db, cfg, clock, .. } = app;
                    f(&mut Steps { db, cfg, clock: &**clock, actor_id, source })
                })
                .await
            }
        }
    }

    pub async fn read<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&dyn Reader, &Ctx) -> Result<T> + Send + 'static,
    {
        if let Some(reads) = &self.reads {
            let (tx, rx) = oneshot::channel();
            reads
                .send(Box::new(move |db, cfg, now| {
                    let _ = tx.send(db.read(|r| f(r, &owner(cfg, now))));
                }))
                .map_err(|_| Error::internal("the read connections stopped"))?;
            return rx.await.map_err(|_| Error::internal("a read failed on its connection"))?;
        }
        self.call(move |app| {
            let now = app.clock.now();
            let App { db, cfg, .. } = app;
            db.read(|r| f(r, &owner(cfg, now)))
        })
        .await
    }
}

impl DbHandle {
    /// One write transaction as the guest holding `token`, or `None` when no active guest does. Its reads
    /// are filtered as its session's, like an agent's CLI, and the call counts as its sign of life.
    pub async fn as_guest<T, F>(&self, token: String, busy: bool, f: F) -> Result<Option<T>>
    where
        T: Send + 'static,
        F: FnOnce(&mut dyn Tx, &Ctx) -> Result<T> + Send + 'static,
    {
        self.call(move |app| {
            let now = app.clock.now();
            let Some(g) = app.db.read(|r| ops::guest::by_token(r, now, &token))? else { return Ok(None) };
            let viewer = crate::store::Viewer { owner: app.cfg.me.id.clone(), session: Some(g.session_id.clone()) };
            app.db.set_viewer(Some(viewer));
            let App { db, cfg, .. } = app;
            let out = std::panic::catch_unwind(AssertUnwindSafe(|| {
                db.write(|tx| {
                    let ctx = ops::guest::ctx(cfg, now, &g);
                    ops::guest::seen(tx, &ctx, busy)?;
                    f(tx, &ctx)
                })
            }));
            app.db.set_viewer(None);
            match out {
                Ok(r) => r.map(Some),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        })
        .await
    }
}

/// The board is the owner's channel: its requests act as the `[self]` human, never as whatever
/// `LOOM_*` or Claude Code session the environment of `loom serve` names.
pub(super) fn owner(cfg: &Config, now: Ts) -> Ctx<'_> {
    Ctx {
        cfg,
        now,
        actor: ops::self_actor(cfg),
        session_id: None,
        run_id: None,
        source: Source::Ui,
        grant: None,
        on_behalf_of: None,
    }
}

/// Runs jobs until every handle is dropped. A panicking job fails its request, not the server.
pub fn run_jobs(app: &mut App, jobs: mpsc::Receiver<Job>) {
    // The database thread never reaches the network (`heads::answer_pending` runs off it).
    let _local = crate::gh::heads::local_only();
    for job in jobs {
        run_one(app, job);
    }
}

pub fn run_one(app: &mut App, job: Job) {
    if std::panic::catch_unwind(AssertUnwindSafe(|| job(app))).is_err() {
        crate::errln!("loom serve: a request panicked; its transaction was rolled back");
    }
}

#[cfg(all(test, feature = "test-fault"))]
pub(super) mod tests {
    use super::*;
    use crate::cli::app::Caller;

    // A read connection that finds another schema version leaves the reads on the write thread; the
    // server still answers instead of failing to start.
    #[test]
    fn reads_fall_back_to_the_write_thread_when_a_reader_cannot_open() {
        let dir = std::env::temp_dir().join(format!("loom-worker-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        let cfg = Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        let mut app = App {
            db: Db::open(&path).unwrap(),
            cfg,
            clock: Box::new(crate::clock::FixedClock::new("2026-11-03T12:00:00Z".parse().unwrap())),
            caller: Caller::default(),
            json: false,
        };
        crate::store::fault::set_schema_version(&path, 999).unwrap();
        let (handle, jobs) = channel(&app, READERS).expect("the server starts without its readers");
        assert!(handle.reads.is_none(), "no reader opened on a schema it does not know");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let read = std::thread::spawn(move || rt.block_on(handle.read(|r, _| r.last_seq())));
        let job = jobs.recv_timeout(std::time::Duration::from_secs(5)).expect("the read went to the write thread");
        run_one(&mut app, job);
        assert_eq!(read.join().unwrap().unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    pub(in crate::server) fn app_at(name: &str) -> (std::path::PathBuf, App) {
        let dir = std::env::temp_dir().join(format!("loom-worker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        let app = App {
            db: Db::open(&path).unwrap(),
            cfg: Config::parse(crate::config::BUILT_IN, "built-in").unwrap(),
            clock: Box::new(crate::clock::FixedClock::new("2026-11-03T12:00:00Z".parse().unwrap())),
            caller: Caller::default(),
            json: false,
        };
        (dir, app)
    }

    /// Runs `f` on a runtime of its own on another thread.
    pub(in crate::server) fn on_runtime<T: Send + 'static>(
        f: impl FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>> + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(f())
        })
    }

    /// Between a background job's steps the database is free: an app write queued while a step waits is done
    /// before that step goes on.
    #[test]
    fn an_app_write_runs_between_a_background_jobs_steps() {
        let (dir, mut app) = app_at("steps");
        let (handle, jobs) = channel(&app, 0).unwrap();
        let wait = std::time::Duration::from_secs(10);
        let (entered, between) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let steps = {
            let handle = handle.clone();
            on_runtime(move || {
                Box::pin(async move {
                    handle
                        .steps_as(crate::gh::sync::ACTOR, Source::Sync, move |steps| {
                            steps.write(&mut |tx, _| tx.set_meta("test.step", "1"))?;
                            entered.send(()).unwrap();
                            held.recv_timeout(wait).expect("the test released the job");
                            steps.write(&mut |tx, _| tx.set_meta("test.step", "2"))?;
                            steps.read(|r, _, _| r.meta("test.app"))
                        })
                        .await
                })
            })
        };
        // The job asks the write thread only for where the database is, then runs on a connection of its own.
        run_one(&mut app, jobs.recv_timeout(wait).expect("steps_as asks the write thread once"));
        between.recv_timeout(wait).expect("the first step was written");

        let write = {
            let handle = handle.clone();
            on_runtime(move || Box::pin(async move { handle.write(|tx, _| tx.set_meta("test.app", "written")).await }))
        };
        run_one(&mut app, jobs.recv_timeout(wait).expect("the app's write reached the write thread"));
        write.join().unwrap().expect("the app's write finished while the job waited between its steps");
        assert_eq!(app.db.read(|r| r.meta("test.step")).unwrap().as_deref(), Some("1"), "the job still waits");

        release.send(()).unwrap();
        let seen = steps.join().unwrap().unwrap();
        assert_eq!(seen.as_deref(), Some("written"), "the job's next step sees the app's write");
        assert_eq!(app.db.read(|r| r.meta("test.step")).unwrap().as_deref(), Some("2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A background job's connection checks the schema and never migrates: one another loom moved is refused and
    /// left as it was.
    #[test]
    fn a_background_jobs_connection_refuses_another_schema_and_leaves_it() {
        let (dir, app) = app_at("peer");
        let path = app.db.path().to_path_buf();
        assert!(Db::open_peer(&path).is_ok());
        crate::store::fault::set_schema_version(&path, 999).unwrap();
        let err = Db::open_peer(&path).err().expect("another schema is refused");
        assert!(err.message.contains("v999"), "{}", err.message);
        assert_eq!(crate::store::fault::schema_version(&path).unwrap(), 999, "nothing was migrated");
        drop(app);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A stepped background job's connection: reads, and writes each in a transaction of its own as a service actor.
pub struct Steps<'a> {
    db: &'a mut Db,
    cfg: &'a Config,
    clock: &'a dyn crate::clock::Clock,
    actor_id: &'static str,
    source: Source,
}

impl Steps<'_> {
    pub fn read<T>(&mut self, f: impl FnOnce(&dyn Reader, &Config, Ts) -> Result<T>) -> Result<T> {
        let (cfg, now) = (self.cfg, self.clock.now());
        self.db.read(|r| f(r, cfg, now))
    }

    pub fn write(&mut self, step: crate::gh::pipeline::Step) -> Result<()> {
        let (cfg, now, actor_id, source) = (self.cfg, self.clock.now(), self.actor_id, self.source);
        self.db.write(|tx| {
            let actor = ops::actor_for(&*tx, actor_id)?;
            let (session_id, run_id, grant, on_behalf_of) = (None, None, None, None);
            step(tx, &Ctx { cfg, now, actor, session_id, run_id, source, grant, on_behalf_of })
        })
    }
}
