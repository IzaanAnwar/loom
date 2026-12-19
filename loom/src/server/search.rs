//! Search in `loom serve`: queries run on a thread with a read-only connection of its own, the indexer on another
//! with its own write connection, so neither queues behind the board's database thread.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use tokio::sync::oneshot;

use crate::clock::{self, Ts};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::search::embed::{Embedder, models_dir};
use crate::store::search::SearchDb;

type Job = Box<dyn FnOnce(&SearchDb, &Config, Ts) + Send>;

#[derive(Clone)]
pub struct SearchHandle {
    tx: mpsc::Sender<Job>,
    path: PathBuf,
    pub embedder: Arc<Embedder>,
}

/// Starts the query thread, the indexer thread (with the embedding backfill) and `search.sock` on the database at
/// `path`; `files` false indexes loom's rows only (`--no-sync`: tests and the demo never read the owner's transcripts
/// and docs). Nothing here waits on the board's token, so search runs even while a Keychain prompt is open.
pub fn start(path: PathBuf, cfg: Config, files: bool) -> Result<SearchHandle> {
    let (tx, rx) = mpsc::channel::<Job>();
    let db_path_for_writes = path.clone();
    let embedder = Arc::new(Embedder::new(models_dir(&path)));
    if let Err(e) = super::embed::listen(&crate::search::sock::path(&path), embedder.clone()) {
        crate::errln!("loom serve: search.sock: {e}; `loom search` stays lexical");
    }
    let backfill = embedder.clone();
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
    std::thread::Builder::new().name("loom-search-index".into()).spawn(move || match clock::from_env() {
        Ok(c) => crate::search::index::run(path, cfg, files, c, Some(backfill)),
        Err(e) => crate::errln!("loom serve: search index: {}", e.message),
    })?;
    Ok(SearchHandle { tx, path: db_path_for_writes, embedder })
}

/// The query thread alone, lexical: no indexer, no embedding model, no `search.sock` (`loom bench`).
pub fn queries_only(path: PathBuf, cfg: Config) -> Result<SearchHandle> {
    let (tx, rx) = mpsc::channel::<Job>();
    let embedder = Arc::new(Embedder::new(models_dir(&path)));
    let db_path = path.clone();
    std::thread::Builder::new().name("loom-search".into()).spawn(move || {
        let Ok(db) = SearchDb::open(&db_path, true) else { return };
        let Ok(clock) = clock::from_env() else { return };
        for job in rx {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&db, &cfg, clock.now())));
        }
    })?;
    Ok(SearchHandle { tx, path, embedder })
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

    /// The meaning leg for the board's searches, in process.
    pub fn embed(&self) -> crate::search::engine::Embed {
        let e = self.embedder.clone();
        crate::search::engine::Embed(Arc::new(move |q: &str| {
            use crate::search::embed::Semantic;
            match e.status() {
                Semantic::On | Semantic::Loading => e.query(q).map_err(|_| e.status()),
                other => Err(other),
            }
        }))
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
