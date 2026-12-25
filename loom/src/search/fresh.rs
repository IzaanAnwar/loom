//! A fresh index with no server: readers catch loom's rows up to the event log, one keeper per database embeds and
//! reads the files, and every index writer takes turns on `search.lock`.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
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
/// The keeper's pause after its turn, long enough for a reader polling every `POLL` to take the lock.
pub const KEEPER_YIELD: Duration = Duration::from_millis(20);
/// How often a process that is not the keeper asks again, so it takes over when the keeper quits.
const KEEPER_RETRY: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(5);
/// How often a stopping keeper looks at its stop flag.
const NAP: Duration = Duration::from_millis(200);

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

/// Brings loom's rows up to the event log for about `budget`; an index never built is left to the keeper or reindex.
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

/// As `catch_up` for a reader that searches anyway: a failure leaves the index as it is, and the lag shows.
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

/// This process's keeper for one database: whether it holds the keeper lock, and the flag that stops it.
#[derive(Default)]
pub struct KeeperState {
    keeping: AtomicBool,
    stop: AtomicBool,
    scrub_noted: AtomicBool,
}

impl KeeperState {
    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Whether to say a scrub is still pending: once per pending scrub, not every pass.
    pub fn note_scrub(&self, pending: bool) -> bool {
        let noted = self.scrub_noted.swap(pending, Ordering::Relaxed);
        pending && !noted
    }
}

/// Keeps the index while held; the last handle dropped stops the keeper and frees its lock.
pub struct Keeper {
    state: Arc<KeeperState>,
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::Relaxed);
    }
}

/// One name per database file, however its path was spelled.
fn key(db: &Path) -> PathBuf {
    std::fs::canonicalize(db).unwrap_or_else(|_| db.to_path_buf())
}

fn keepers() -> &'static Mutex<HashMap<PathBuf, (Weak<Keeper>, Arc<KeeperState>)>> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, (Weak<Keeper>, Arc<KeeperState>)>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

/// Whether this process keeps `db`'s index: its own model then answers, never a second one.
pub fn keeps(db: &Path) -> bool {
    let all = keepers().lock().unwrap_or_else(|p| p.into_inner());
    all.get(&key(db)).is_some_and(|(_, st)| st.keeping.load(Ordering::Relaxed))
}

/// Sleeps `d` in short naps; true once `state` asks to stop.
pub fn nap(d: Duration, state: &KeeperState) -> bool {
    let until = Instant::now() + d;
    while !state.stopping() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(NAP));
    }
    true
}

/// Starts this process's bid to keep `path`'s index, once per process: a second call shares the first's keeper.
/// The first process to bid keeps it until its handles drop; the others ask again every 30 s. `files` false keeps
/// loom's rows only.
pub fn start_keeper(path: PathBuf, cfg: Config, files: bool, embedder: Arc<Embedder>) -> Result<Arc<Keeper>> {
    let mut all = keepers().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(live) = all.get(&key(&path)).and_then(|(k, _)| k.upgrade()) {
        return Ok(live);
    }
    let state = Arc::new(KeeperState::default());
    let keeper = Arc::new(Keeper { state: state.clone() });
    let (thread_path, thread_state) = (path.clone(), state.clone());
    std::thread::Builder::new().name("loom-search-keeper".into()).spawn(move || {
        let (path, state) = (thread_path, thread_state);
        let lock = loop {
            match lock_file(&path, KEEPER).map(|f| f.try_lock().map(|()| f)) {
                Ok(Ok(f)) => break f,
                Ok(Err(std::fs::TryLockError::WouldBlock)) => {
                    if nap(KEEPER_RETRY, &state) {
                        return;
                    }
                }
                Ok(Err(std::fs::TryLockError::Error(e))) | Err(e) => {
                    crate::errln!("loom: search keeper: {e}; the index catches up when searched");
                    return;
                }
            }
        };
        state.keeping.store(true, Ordering::Relaxed);
        let sock = super::sock::path(&path);
        let listening = match crate::server::embed::listen(&sock, embedder.clone(), state.clone()) {
            Ok(()) => true,
            Err(e) => {
                crate::errln!("loom: search.sock: {e}; searches elsewhere are words only");
                false
            }
        };
        match crate::clock::from_env() {
            Ok(clock) => super::index::run(path, cfg, files, clock, Some(embedder), &state),
            Err(e) => crate::errln!("loom: search index: {}", e.message),
        }
        state.keeping.store(false, Ordering::Relaxed);
        if listening {
            crate::server::embed::close(&sock);
        }
        drop(lock);
    })?;
    all.insert(key(&path), (Arc::downgrade(&keeper), state.clone()));
    Ok(keeper)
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
