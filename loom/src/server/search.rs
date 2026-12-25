//! Search in `loom serve`: queries run on a thread with a read-only connection of its own, the indexer on another
//! with its own write connection, so neither queues behind the board's database thread.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use tokio::sync::oneshot;

use crate::clock::{self, Ts};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::store::search::SearchDb;

type Job = Box<dyn FnOnce(&SearchDb, &Config, Ts) + Send>;

#[derive(Clone)]
pub struct SearchHandle {
    tx: mpsc::Sender<Job>,
    path: PathBuf,
    cfg: Config,
    /// Serve's bid to keep the index, stopped when serve drops it.
    #[allow(dead_code)]
    keeper: Option<Arc<crate::search::fresh::Keeper>>,
}

/// Starts the query thread and serve's bid to keep the index (`search::fresh`: the indexer with the embedding
/// backfill, and `search.sock`, unless the app already keeps it) on the database at `path`; `files` false indexes
/// loom's rows only (`--no-sync`: tests and the demo never read the owner's transcripts and docs). Nothing here
/// waits on the board's token, so search runs even while a Keychain prompt is open.
pub fn start(path: PathBuf, cfg: Config, files: bool) -> Result<SearchHandle> {
    let (tx, rx) = mpsc::channel::<Job>();
    let db_path_for_writes = path.clone();
    let embedder = crate::search::fresh::embedder(&path);
    let (db_path, qcfg) = (path.clone(), cfg.clone());
    std::thread::Builder::new().name("loom-search".into()).spawn(move || {
        let db = match SearchDb::open(&db_path, true) {
            Ok(db) => db,
            Err(e) => {
                crate::errln!("loom serve: search: {}", e.message);
                return;
            }
        };
        let clock = match clock::from_env() {
            Ok(c) => c,
            Err(e) => {
                crate::errln!("loom serve: search: {}", e.message);
                return;
            }
        };
        for job in rx {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&db, &qcfg, clock.now()))).is_err() {
                crate::errln!("loom serve: a search panicked");
            }
        }
    })?;
    let keeper = crate::search::fresh::start_keeper(path, cfg.clone(), files, embedder.clone())?;
    Ok(SearchHandle { tx, path: db_path_for_writes, cfg, keeper: Some(keeper) })
}

/// The query thread alone, lexical: no indexer, no embedding model, no `search.sock` (`loom bench`).
pub fn queries_only(path: PathBuf, cfg: Config) -> Result<SearchHandle> {
    let (tx, rx) = mpsc::channel::<Job>();
    let (db_path, qcfg) = (path.clone(), cfg.clone());
    std::thread::Builder::new().name("loom-search".into()).spawn(move || {
        let Ok(db) = SearchDb::open(&db_path, true) else { return };
        let Ok(clock) = clock::from_env() else { return };
        for job in rx {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&db, &qcfg, clock.now())));
        }
    })?;
    Ok(SearchHandle { tx, path, cfg, keeper: None })
}

impl SearchHandle {
    /// A short write to the search tables (`search_log`) on a connection of its own, off the search thread.
    pub async fn write<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut SearchDb, Ts) -> Result<T> + Send + 'static,
    {
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            let mut db = SearchDb::open(&path, false)?;
            f(&mut db, clock::from_env()?.now())
        })
        .await
        .map_err(|e| Error::internal(e.to_string()))?
    }

    /// The meaning leg for the board's searches: serve's own model when it keeps the index, else the keeper's.
    pub fn embed(&self) -> crate::search::engine::Embed {
        crate::search::sock::embed_for(&self.path)
    }

    /// Brings loom's rows in the index up to the event log before a search (`search::fresh::catch_up`).
    pub async fn catch_up(&self) {
        let (path, cfg) = (self.path.clone(), self.cfg.clone());
        let _ = tokio::task::spawn_blocking(move || crate::search::fresh::catch_up_quietly(&path, &cfg)).await;
    }

    pub async fn call<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&SearchDb, &Config, Ts) -> Result<T> + Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let stopped = || Error::internal("the search thread stopped");
        self.tx
            .send(Box::new(move |db, cfg, now| {
                let _ = tx.send(f(db, cfg, now));
            }))
            .map_err(|_| stopped())?;
        rx.await.map_err(|_| stopped())?
    }
}
