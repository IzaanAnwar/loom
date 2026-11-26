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

/// CER-566: the read connections `loom serve` opens beside its write connection.
pub const READERS: usize = 3;

/// The server's write connection stays on the thread that runs `loom serve`; handlers send it closures. Reads go to
/// a few read-only connections of their own (CER-566): WAL lets them run beside the writer and each other, so a slow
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
        Some(_) => Some(start_readers(app, readers)?),
        None => None,
    };
    Ok((DbHandle { jobs: tx, reads }, rx))
}

fn start_readers(app: &App, n: usize) -> Result<mpsc::Sender<ReadJob>> {
    let (tx, rx) = mpsc::channel::<ReadJob>();
    let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
    for i in 0..n {
        let mut db = Db::open_reader(app.db.path())?;
        let clock = app.clock.detached().ok_or_else(|| Error::internal("the clock can't be shared"))?;
        let cfg = app.cfg.clone();
        let rx = rx.clone();
        std::thread::Builder::new().name(format!("loom-read-{i}")).spawn(move || {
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
                    eprintln!("loom serve: a read panicked");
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
    /// One write transaction as the guest holding `token` (CER-477), or `None` when no active guest does. Its reads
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
    for job in jobs {
        run_one(app, job);
    }
}

pub fn run_one(app: &mut App, job: Job) {
    if std::panic::catch_unwind(AssertUnwindSafe(|| job(app))).is_err() {
        eprintln!("loom serve: a request panicked; its transaction was rolled back");
    }
}
