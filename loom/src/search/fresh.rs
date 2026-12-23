//! A fresh index with no server. The index follows the event log, so whoever reads it first brings loom's rows up
//! to date (`catch_up`, a few milliseconds when little changed), and writes never wait on search. One keeper per
//! database (the app or `loom serve`, whichever starts first) reads the transcripts and docs, embeds, and answers
//! `search.sock`. Index writers in every process take turns on `search.lock`.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::embed::{Embedder, Semantic, models_dir};
use super::engine::Embed;
use super::index::{CURSOR, Indexer};
use crate::config::Config;
use crate::error::Result;
use crate::store::search::SearchDb;

/// Held while a pass writes loom's rows into the index.
pub const WRITER: &str = "search.lock";
/// Held by the one process that keeps the index for as long as it runs.
pub const KEEPER: &str = "search.keeper";
/// How long a reader waits for another writer's pass before it searches what is there.
pub const WAIT: Duration = Duration::from_millis(400);
/// How long a reader spends catching up before it searches; the rest waits for the next reader or the keeper.
pub const BUDGET: Duration = Duration::from_millis(250);
/// The keeper's turn on the writer lock, so a reader never waits long behind it.
pub const KEEPER_SLICE: Duration = Duration::from_millis(250);
/// How often a process that is not the keeper asks again, so it takes over when the keeper quits.
const KEEPER_RETRY: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(5);

pub fn beside(db: &Path, name: &str) -> PathBuf {
    db.parent().map(|d| d.join(name)).unwrap_or_else(|| PathBuf::from(name))
}

fn lock_file(db: &Path, name: &str) -> std::io::Result<File> {
    crate::sys::private_file(OpenOptions::new().create(true).truncate(false).read(true).write(true))
        .open(beside(db, name))
}

/// The index's writer turn; released when dropped, or by the system if the process dies.
pub struct Writer(#[allow(dead_code)] File);

impl Writer {
    /// Waits up to `wait` for the turn; None when another writer still has it.
    pub fn take(db: &Path, wait: Duration) -> Result<Option<Writer>> {
        let f = lock_file(db, WRITER)?;
        let start = Instant::now();
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(Some(Writer(f))),
                Err(std::fs::TryLockError::WouldBlock) if start.elapsed() < wait => std::thread::sleep(POLL),
                Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
                Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
            }
        }
    }
}

/// What a catch-up did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CatchUp {
    pub docs: usize,
    /// Another writer held the turn past `WAIT`.
    pub busy: bool,
}

/// Brings loom's rows in the index up to the event log, for at most `budget`. An index never built is left to the
/// keeper or `loom search reindex`.
pub fn catch_up(path: &Path, cfg: &Config, budget: Duration) -> Result<CatchUp> {
    let db = SearchDb::open(path, false)?;
    let Some(cursor) = db.meta(CURSOR)?.and_then(|c| c.parse::<i64>().ok()) else { return Ok(CatchUp::default()) };
    if db.behind(cursor, 1)?.0 == 0 {
        return Ok(CatchUp::default());
    }
    let Some(_turn) = Writer::take(path, WAIT)? else { return Ok(CatchUp { busy: true, ..Default::default() }) };
    let mut ix = Indexer::new(db, cfg)?;
    let pass = ix.loom_pass_until(Some(Instant::now() + budget))?;
    Ok(CatchUp { docs: pass.docs, busy: false })
}

/// As `catch_up`, for a reader that searches anyway: a failure (a read-only disk, a locked file) leaves the index as
/// it is, and the results say how far behind it is.
pub fn catch_up_quietly(path: &Path, cfg: &Config) {
    let _ = catch_up(path, cfg, BUDGET);
}

/// This process's model for `db`'s models directory, shared by every search and the keeper's backfill.
pub fn embedder(db: &Path) -> Arc<Embedder> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, Arc<Embedder>>>> = OnceLock::new();
    let dir = models_dir(db);
    let mut all = ALL.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    all.entry(dir.clone()).or_insert_with(|| Arc::new(Embedder::new(dir))).clone()
}

/// The meaning leg in this process: the query's vector from this process's model, or why there is none.
pub fn local_embed(e: Arc<Embedder>) -> Embed {
    Embed(Arc::new(move |q: &str| match e.status() {
        Semantic::On | Semantic::Loading => e.query(q).map_err(|_| e.status()),
        other => Err(other),
    }))
}

/// Starts this process's bid to keep `path`'s index: the first process to ask keeps it until it exits; the others
/// ask again every 30 s. `files` false keeps loom's rows only (a scratch database never reads the owner's files).
pub fn start_keeper(path: PathBuf, cfg: Config, files: bool, embedder: Arc<Embedder>) -> Result<()> {
    std::thread::Builder::new().name("loom-search-keeper".into()).spawn(move || {
        let keeper = loop {
            match lock_file(&path, KEEPER).map(|f| f.try_lock().map(|()| f)) {
                Ok(Ok(f)) => break f,
                Ok(Err(std::fs::TryLockError::WouldBlock)) => std::thread::sleep(KEEPER_RETRY),
                Ok(Err(std::fs::TryLockError::Error(e))) | Err(e) => {
                    crate::errln!("loom: search keeper: {e}; the index catches up when searched");
                    return;
                }
            }
        };
        if let Err(e) = crate::server::embed::listen(&super::sock::path(&path), embedder.clone()) {
            crate::errln!("loom: search.sock: {e}; `loom search` embeds its queries itself");
        }
        match crate::clock::from_env() {
            Ok(clock) => super::index::run(path, cfg, files, clock, Some(embedder)),
            Err(e) => crate::errln!("loom: search index: {}", e.message),
        }
        drop(keeper);
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_writer_at_a_time_and_the_turn_frees_on_drop() {
        let dir = std::env::temp_dir().join(format!("loom-fresh-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("loom.db");
        let first = Writer::take(&db, Duration::ZERO).unwrap();
        assert!(first.is_some());
        assert!(Writer::take(&db, Duration::ZERO).unwrap().is_none(), "a second writer waits its turn");
        drop(first);
        assert!(Writer::take(&db, Duration::ZERO).unwrap().is_some(), "the turn frees when dropped");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
