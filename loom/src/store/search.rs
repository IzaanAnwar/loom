//! The search index (schema v12 `search_*`) on a connection of its own: the indexer writes it in short
//! transactions, queries read it read-only, so neither waits on the board's database thread. It also reads the
//! loom rows the indexer turns into docs.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params, params_from_iter};
use sha2::{Digest, Sha256};

use crate::error::Result;
use crate::search::model::{ChunkRow, DocRow, NewDoc, SourceRow};

mod log;
mod vectors;
pub use log::{KEEP_DAYS, LogEntry, LogStats, REPHRASE_S};
pub use vectors::{Near, Pending, Spread};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the write lock stays free once index commits have held it `HOLD_BUDGET`. loom's writers try again 5 to
/// 10 ms after finding it taken (`store::busy`), so a hold ends before that retry and the gap outlasts it. The gap is
/// slept at the default QoS class, as a low-priority thread on a busy Mac wakes late.
pub const WRITE_GAP: Duration = Duration::from_millis(12);
/// How long index commits may hold the write lock between gaps: under a waiting writer's first pause.
pub const HOLD_BUDGET: Duration = Duration::from_millis(3);
/// The shortest first pause of a writer that found the lock taken, and the longest second one (`store::busy`).
const FIRST_PAUSE_MIN: Duration = Duration::from_millis(5);
const SECOND_PAUSE_MAX: Duration = Duration::from_millis(20);

/// The gap after commits that held the lock `held`: one longer than a writer's first pause may have made it miss its
/// first retry, so the gap then outlasts its second.
pub fn gap_after(held: Duration) -> Duration {
    if held > FIRST_PAUSE_MIN { SECOND_PAUSE_MAX + Duration::from_millis(2) } else { WRITE_GAP }
}
/// Event types that change nothing search shows.
const UNINDEXED: &str = "('tool.bash', 'run.usage', 'msg.received', 'test.ran', 'lock.acquired', 'lock.released', \
                         'file.changed', 'job.started', 'job.ended')";

pub struct SearchDb {
    conn: Connection,
    committed: Option<std::time::Instant>,
    /// How long this connection's commits have held the write lock since the last gap.
    held: Duration,
    commits: u64,
}

/// What a forget's scrub of the files did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scrub {
    /// The text is gone from loom.db and its WAL.
    Done,
    /// Open readers held the WAL; the keeper finishes the scrub once they close.
    Pending,
}

/// Set by a forget until its scrub of the files is done: `merge` while the FTS index still holds old segments,
/// `checkpoint` once only the WAL is left, which open readers can hold.
pub const SCRUB_PENDING: &str = "search.scrub_pending";
const SCRUB_CHECKPOINT: &str = "checkpoint";
/// FTS pages one slice of the scrub rewrites, so each of its transactions holds the write lock briefly.
const SCRUB_PAGES: i64 = 64;
/// How long a forget waits before each later try at a checkpoint that open readers block; no lock is held meanwhile.
const CHECKPOINT_TRIES: [Duration; 3] =
    [Duration::from_millis(50), Duration::from_millis(150), Duration::from_millis(450)];
/// How long emptying the WAL may hold the write lock waiting for readers, once every frame is copied back.
const TRUNCATE_WAIT: Duration = Duration::from_millis(5);
/// A test build can make the scrub's slices smaller, so a small index needs several.
#[cfg(feature = "test-fault")]
pub static TEST_SCRUB_PAGES: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

fn scrub_pages() -> i64 {
    #[cfg(feature = "test-fault")]
    if let n @ 1.. = TEST_SCRUB_PAGES.load(std::sync::atomic::Ordering::Relaxed) {
        return n;
    }
    SCRUB_PAGES
}

impl SearchDb {
    /// The database file this index lives in.
    pub fn file(&self) -> Option<std::path::PathBuf> {
        self.conn.path().filter(|p| !p.is_empty()).map(std::path::PathBuf::from)
    }
}

/// What a lexical query keeps; empty means any.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    pub kinds: Vec<String>,
    pub repo: Option<String>,
    pub work_id: Option<String>,
    /// Actor ids or session ids.
    pub by: Vec<String>,
    pub since: Option<String>,
    pub skip_session: Option<String>,
    pub skip_kinds_for_session: Vec<String>,
    /// Kinds this reader never gets, whatever matched (an agent: room messages, LOOM-316 review r3 S7).
    pub skip_kinds: Vec<String>,
}

impl Scope {
    /// No filter at all: every doc is in.
    pub fn is_open(&self) -> bool {
        self.kinds.is_empty()
            && self.skip_kinds.is_empty()
            && self.repo.is_none()
            && self.work_id.is_none()
            && self.by.is_empty()
            && self.since.is_none()
            && self.skip_session.is_none()
    }
}

pub struct ChunkHit {
    pub chunk_id: i64,
    pub doc_id: i64,
    /// bm25: lower is better.
    pub bm25: f64,
}

/// A loom event the indexer turns into the docs it dirties.
pub struct EventRef {
    pub seq: i64,
    pub ts: String,
    pub kind: String,
    pub actor_id: String,
    pub session_id: Option<String>,
    pub work_id: Option<String>,
    pub decision_id: Option<String>,
    pub subject: Option<String>,
    /// Only for the types whose payload is the text (`msg.sent`, `work.handoff`, `work.commented`).
    pub data: Option<String>,
}

pub struct WorkSrc {
    pub id: String,
    /// The id people see: its label now when `loom work rekey` moved it, else `id`.
    pub label: String,
    pub title: String,
    pub body: String,
    pub repo: Option<String>,
    pub actor: Option<String>,
    pub created_at: String,
}

pub struct CommentSrc {
    pub id: String,
    pub work_id: String,
    pub actor: String,
    pub body: String,
    pub at: String,
}

pub struct EvidenceSrc {
    pub id: String,
    pub work_id: String,
    pub kind: String,
    pub reference: Option<String>,
    pub body: String,
    pub actor: String,
    pub at: String,
}

pub struct DecisionSrc {
    pub id: String,
    pub what: String,
    pub ask: String,
    pub unblocks: String,
    pub options: String,
    pub answer: Option<String>,
    pub work_id: Option<String>,
    pub asked_by: String,
    pub at: String,
}

pub struct MistakeSrc {
    pub id: String,
    pub kind: String,
    pub provenance: String,
    pub tool: Option<String>,
    pub error: Option<String>,
    pub work_id: Option<String>,
    pub session_id: Option<String>,
    pub repo: Option<String>,
    pub at: String,
    /// (provenance, text)
    pub notes: Vec<(String, String)>,
}

pub struct PrSrc {
    pub url: String,
    pub repo: String,
    pub number: i64,
    pub title: Option<String>,
    pub branch: Option<String>,
    pub work_id: Option<String>,
    pub author: Option<String>,
    pub at: String,
    /// (kind, author, body) of its thread: body, comments, reviews.
    pub thread: Vec<(String, Option<String>, String)>,
}

pub struct CommitSrc {
    pub sha: String,
    pub parent: String,
    pub subject: String,
    pub work_id: Option<String>,
    pub at: String,
}

pub struct SessionSrc {
    pub id: String,
    pub name: Option<String>,
    pub cwd: Option<String>,
    pub started_at: String,
}

pub struct RunSrc {
    pub id: String,
    pub agent_id: String,
    pub kind: String,
    pub work_id: Option<String>,
    pub session_id: Option<String>,
    pub ended: bool,
}

/// What a row shows besides its doc: the item's state and stage, a decision's answer, a PR's state.
#[derive(Clone, Debug, Default)]
pub struct Live {
    pub state: Option<String>,
    pub stage: Option<String>,
    pub answer: Option<String>,
    pub answered_at: Option<String>,
}

/// A doc's row: an item with its handoff, comments and evidence is one; any other doc is its own.
const ROW_KEY: &str = "CASE WHEN d.kind IN ('item', 'handoff', 'comment', 'evidence') AND d.work_id IS NOT NULL \
                       THEN 'work:' || d.work_id ELSE d.key END";

fn hash(doc: &NewDoc) -> String {
    let mut h = Sha256::new();
    for part in [doc.kind.as_str(), &doc.target, &doc.title, doc.work_id.as_deref().unwrap_or("")] {
        h.update(part.as_bytes());
        h.update([0]);
    }
    for c in &doc.chunks {
        h.update(c.body.as_bytes());
        h.update([0]);
        h.update(format!("{:?}{:?}{:?}", c.src_line, c.src_from, c.src_len).as_bytes());
    }
    h.update(doc.refs.join(" ").as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(", ")
}

fn texts<'a>(v: impl IntoIterator<Item = &'a String>) -> Vec<SqlValue> {
    v.into_iter().map(|s| SqlValue::Text(s.clone())).collect()
}

const DOC_COLS: &str = "id, key, kind, target, title, work_id, session_id, repo, actor_id, at";

fn doc_row(r: &rusqlite::Row) -> rusqlite::Result<DocRow> {
    Ok(DocRow {
        id: r.get(0)?,
        key: r.get(1)?,
        kind: r.get(2)?,
        target: r.get(3)?,
        title: r.get(4)?,
        work_id: r.get(5)?,
        session_id: r.get(6)?,
        repo: r.get(7)?,
        actor_id: r.get(8)?,
        at: r.get(9)?,
    })
}

fn chunk_row(r: &rusqlite::Row) -> rusqlite::Result<ChunkRow> {
    Ok(ChunkRow {
        id: r.get(0)?,
        doc_id: r.get(1)?,
        n: r.get(2)?,
        text: r.get(3)?,
        src_line: r.get(4)?,
        src_from: r.get(5)?,
        src_len: r.get(6)?,
    })
}

impl SearchDb {
    /// The index on its own connection; `read_only` for queries. The schema is `SqliteStore::open`'s to migrate.
    pub fn open(path: &Path, read_only: bool) -> Result<SearchDb> {
        let flags = if read_only {
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX
        };
        let conn = Connection::open_with_flags(path, flags)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        if !read_only {
            conn.pragma_update(None, "foreign_keys", "ON")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        Ok(SearchDb { conn, committed: None, held: Duration::ZERO, commits: 0 })
    }

    /// How many transactions this connection has committed.
    pub fn commits(&self) -> u64 {
        self.commits
    }

    fn tx<T>(&mut self, f: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T> {
        if let Some(at) = self.committed {
            let (free, gap) = (at.elapsed(), gap_after(self.held));
            if free >= gap {
                self.held = Duration::ZERO;
            } else if self.held >= HOLD_BUDGET {
                crate::search::embed::sleep_on_time(gap - free);
                self.held = Duration::ZERO;
            }
        }
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let start = std::time::Instant::now();
        let out = f(&tx)?;
        tx.commit()?;
        self.committed = Some(std::time::Instant::now());
        self.held += start.elapsed();
        self.commits += 1;
        Ok(out)
    }

    /// The docs whose text differs from what is stored, told apart without the write lock.
    pub fn changed(&self, docs: Vec<NewDoc>) -> Result<Vec<NewDoc>> {
        let mut st = self.conn.prepare_cached("SELECT hash FROM search_doc WHERE key = ?")?;
        let mut out = Vec::new();
        for doc in docs {
            let old: Option<String> = st.query_row([&doc.key], |r| r.get(0)).optional()?;
            if old.as_deref() != Some(hash(&doc).as_str()) {
                out.push(doc);
            }
        }
        Ok(out)
    }

    /// Writes the docs whose text changed, in one transaction; returns how many changed. Unchanged docs are told
    /// apart before the write lock, so a pass that changes nothing never takes it.
    pub fn put(&mut self, docs: &[NewDoc]) -> Result<usize> {
        let mut changed_docs = Vec::new();
        {
            let mut st = self.conn.prepare_cached("SELECT hash FROM search_doc WHERE key = ?")?;
            for doc in docs {
                let h = hash(doc);
                let old: Option<String> = st.query_row([&doc.key], |r| r.get(0)).optional()?;
                if old.as_deref() != Some(h.as_str()) {
                    changed_docs.push((doc, h));
                }
            }
        }
        if changed_docs.is_empty() {
            return Ok(0);
        }
        self.tx(|c| {
            let mut changed = 0;
            let mut shift = Shift::default();
            for (doc, h) in changed_docs {
                let old: Option<(i64, String)> = c
                    .query_row("SELECT id, hash FROM search_doc WHERE key = ?", [&doc.key], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })
                    .optional()?;
                // Another writer may have put it since the look above.
                if old.as_ref().is_some_and(|(_, oh)| *oh == h) {
                    continue;
                }
                if let Some((id, _)) = old {
                    shift -= drop_doc(c, id)?;
                }
                c.execute(
                    "INSERT INTO search_doc (key, kind, target, title, work_id, session_id, repo, actor_id, at, hash) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    params![
                        doc.key,
                        doc.kind.as_str(),
                        doc.target,
                        doc.title,
                        doc.work_id,
                        doc.session_id,
                        doc.repo,
                        doc.actor_id,
                        doc.at,
                        h
                    ],
                )?;
                let doc_id = c.last_insert_rowid();
                for (n, ch) in doc.chunks.iter().enumerate() {
                    c.execute(
                        "INSERT INTO search_chunk (doc_id, n, text, src_line, src_from, src_len) VALUES (?, ?, ?, ?, ?, ?)",
                        params![
                            doc_id,
                            n as i64,
                            ch.keep.then_some(ch.body.as_str()),
                            ch.src_line,
                            ch.src_from,
                            ch.src_len
                        ],
                    )?;
                    let chunk_id = c.last_insert_rowid();
                    c.execute(
                        "INSERT INTO search_fts (rowid, title, body) VALUES (?, ?, ?)",
                        params![chunk_id, doc.title, ch.body],
                    )?;
                }
                for r in &doc.refs {
                    c.execute("INSERT OR IGNORE INTO search_ref (ref, doc_id) VALUES (?, ?)", params![r, doc_id])?;
                }
                // New chunks wait for their vectors.
                shift.waiting += doc.chunks.len() as i64;
                changed += 1;
            }
            shift_counts(c, shift)?;
            Ok(changed)
        })
    }

    pub fn remove(&mut self, keys: &[String]) -> Result<usize> {
        let mut st = self.conn.prepare_cached("SELECT 1 FROM search_doc WHERE key = ?")?;
        let mut any = false;
        for k in keys {
            if st.exists([k])? {
                any = true;
                break;
            }
        }
        drop(st);
        if !any {
            return Ok(0);
        }
        self.tx(|c| {
            let (mut n, mut shift) = (0, Shift::default());
            for k in keys {
                if let Some(id) =
                    c.query_row("SELECT id FROM search_doc WHERE key = ?", [k], |r| r.get(0)).optional()?
                {
                    shift -= drop_doc(c, id)?;
                    n += 1;
                }
            }
            shift_counts(c, shift)?;
            Ok(n)
        })
    }

    pub fn keys_with_prefix(&self, prefix: &str) -> Result<Vec<String>> {
        let mut st = self.conn.prepare("SELECT key FROM search_doc WHERE key >= ?1 AND key < ?1 || x'f48fbfbf'")?;
        let rows = st.query_map([prefix], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Docs a click on `target` (or with that key) opens: what `forget` deletes.
    pub fn keys_for(&self, target: &str) -> Result<Vec<String>> {
        let mut st = self.conn.prepare("SELECT key FROM search_doc WHERE key = ?1 OR target = ?1")?;
        let rows = st.query_map([target], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?", [key], |r| r.get(0)).optional()?)
    }

    /// Deletes the docs at `keys` and stores `deny` under `deny_key` in one transaction, with freed pages zeroed,
    /// then scrubs the files (`scrub`), so their text is gone from loom.db and its WAL as well as from search.
    /// Returns how many docs went, and whether the scrub finished or waits for open readers.
    pub fn forget(&mut self, keys: &[String], deny_key: &str, deny: &str) -> Result<(usize, Scrub)> {
        self.conn.pragma_update(None, "secure_delete", "ON")?;
        let removed = self.tx(|c| {
            let (mut n, mut shift) = (0, Shift::default());
            for k in keys {
                if let Some(id) =
                    c.query_row("SELECT id FROM search_doc WHERE key = ?", [k], |r| r.get(0)).optional()?
                {
                    shift -= drop_doc(c, id)?;
                    n += 1;
                }
            }
            c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)", [deny_key, deny])?;
            c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, 'merge')", [SCRUB_PENDING])?;
            shift_counts(c, shift)?;
            Ok(n)
        })?;
        Ok((removed, self.scrub(true)?))
    }

    /// Rewrites the FTS index into one segment a slice at a time, each its own short transaction with freed pages
    /// zeroed, so deleted rows' words leave the older segments; then empties the WAL. Open readers can hold the
    /// WAL: the scrub is then left pending for the keeper, and says so. `patient` (the owner's forget) tries the WAL
    /// a few times; the keeper tries once a pass.
    pub fn scrub(&mut self, patient: bool) -> Result<Scrub> {
        self.conn.pragma_update(None, "secure_delete", "ON")?;
        if self.meta(SCRUB_PENDING)?.as_deref() != Some(SCRUB_CHECKPOINT) {
            // Bounded however the index grows: each slice rewrites up to SCRUB_PAGES pages.
            for _ in 0..1_000_000 {
                let before = self.conn.total_changes();
                self.tx(|c| {
                    c.execute("INSERT INTO search_fts(search_fts, rank) VALUES('merge', ?)", [-scrub_pages()])
                })?;
                // The command alone counts one change; more means it rewrote pages.
                if self.conn.total_changes() - before < 2 {
                    break;
                }
            }
            self.tx(|c| c.execute("UPDATE meta SET value = ? WHERE key = ?", [SCRUB_CHECKPOINT, SCRUB_PENDING]))?;
        }
        let mut done = self.empty_wal()?;
        for wait in if patient { &CHECKPOINT_TRIES[..] } else { &[] } {
            if done {
                break;
            }
            std::thread::sleep(*wait);
            done = self.empty_wal()?;
        }
        self.conn.pragma_update(None, "secure_delete", "OFF")?;
        if !done {
            return Ok(Scrub::Pending);
        }
        self.tx(|c| c.execute("DELETE FROM meta WHERE key = ?", [SCRUB_PENDING]))?;
        // That delete's own frame leaves the WAL too.
        self.empty_wal()?;
        Ok(Scrub::Done)
    }

    /// Copies the WAL back without any lock a writer needs, and only once every frame is copied empties it, waiting
    /// `TRUNCATE_WAIT` at most for readers still on it; true once it is empty. A reader pinning old frames costs
    /// hooks nothing.
    fn empty_wal(&mut self) -> Result<bool> {
        let (busy, log, copied): (i64, i64, i64) =
            self.conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        if busy != 0 || copied != log {
            return Ok(false);
        }
        self.conn.busy_timeout(TRUNCATE_WAIT)?;
        let busy: rusqlite::Result<i64> = self.conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0));
        self.conn.busy_timeout(BUSY_TIMEOUT)?;
        Ok(busy? == 0)
    }

    pub fn set_meta(&mut self, key: &str, value: &str) -> Result<()> {
        self.tx(|c| c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)", [key, value]))?;
        Ok(())
    }

    pub fn source(&self, path: &str) -> Result<Option<SourceRow>> {
        Ok(self
            .conn
            .query_row("SELECT path, size, mtime, done_off, done_line FROM search_source WHERE path = ?", [path], |r| {
                Ok(SourceRow {
                    path: r.get(0)?,
                    size: r.get(1)?,
                    mtime: r.get(2)?,
                    done_off: r.get(3)?,
                    done_line: r.get(4)?,
                })
            })
            .optional()?)
    }

    pub fn sources(&self) -> Result<Vec<SourceRow>> {
        let mut st = self.conn.prepare("SELECT path, size, mtime, done_off, done_line FROM search_source")?;
        let rows = st.query_map([], |r| {
            Ok(SourceRow {
                path: r.get(0)?,
                size: r.get(1)?,
                mtime: r.get(2)?,
                done_off: r.get(3)?,
                done_line: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_source(&mut self, s: &SourceRow) -> Result<()> {
        self.tx(|c| {
            c.execute(
                "INSERT OR REPLACE INTO search_source (path, size, mtime, done_off, done_line) VALUES (?, ?, ?, ?, ?)",
                params![s.path, s.size, s.mtime, s.done_off, s.done_line],
            )
        })?;
        Ok(())
    }

    /// The indexed file whose path ends with `/<suffix>` (or `\<suffix>` on Windows, where `\` separates too): a
    /// session's or subagent's transcript. The name matches exactly, case and all; LIKE folded case and read
    /// `_` and `%` as wildcards, so another session's transcript could answer.
    pub fn source_ending(&self, suffix: &str) -> Result<Option<String>> {
        let back = if cfg!(windows) { "\\" } else { "/" };
        Ok(self
            .conn
            .query_row(
                "SELECT path FROM search_source WHERE substr(path, -length(?1) - 1) IN ('/' || ?1, ?2 || ?1) LIMIT 1",
                [suffix, back],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn drop_source(&mut self, path: &str) -> Result<()> {
        self.tx(|c| c.execute("DELETE FROM search_source WHERE path = ?", [path]))?;
        Ok(())
    }

    /// Empties the index and its cursors (`loom search reindex`); the deny list stays.
    pub fn clear(&mut self) -> Result<()> {
        self.tx(|c| {
            c.execute_batch(
                "DELETE FROM search_ref; DELETE FROM search_chunk; DELETE FROM search_doc; DELETE FROM search_source; \
                 DELETE FROM search_fts; \
                 DELETE FROM meta WHERE key IN ('search.cursor', 'search.gh_thread_at', 'search.indexed_at', \
                 'search.files_at');",
            )?;
            keep_counts(c, 0, 0)
        })
    }

    /// The best `limit` chunks matching `expr` within `scope`, at most `per_row` of them from one row, so one row's
    /// many chunks never crowd the others out; with no filter the cap is taken over the best `pool` chunks.
    pub fn lexical(
        &self,
        expr: &str,
        scope: &Scope,
        limit: usize,
        per_row: usize,
        pool: usize,
    ) -> Result<Vec<ChunkHit>> {
        let mut args = vec![SqlValue::Text(expr.to_string())];
        let ranked = if scope.is_open() {
            // With no filter the best `pool` chunks come from the index alone, and only they are joined to their docs.
            args.push(SqlValue::Integer(pool as i64));
            format!(
                "SELECT c.id, c.doc_id, f.s, {ROW_KEY} AS row FROM (SELECT rowid, bm25(search_fts, 3.0, 1.0) AS s \
                 FROM search_fts WHERE search_fts MATCH ? ORDER BY s LIMIT ?) f \
                 JOIN search_chunk c ON c.id = f.rowid JOIN search_doc d ON d.id = c.doc_id"
            )
        } else {
            let mut sql = format!(
                "SELECT c.id, c.doc_id, bm25(search_fts, 3.0, 1.0) AS s, {ROW_KEY} AS row FROM search_fts \
                 JOIN search_chunk c ON c.id = search_fts.rowid JOIN search_doc d ON d.id = c.doc_id \
                 WHERE search_fts MATCH ?"
            );
            scope_sql(scope, &mut sql, &mut args);
            sql
        };
        let sql = format!(
            "SELECT id, doc_id, s FROM (SELECT id, doc_id, s, ROW_NUMBER() OVER (PARTITION BY row ORDER BY s) AS n \
             FROM ({ranked})) WHERE n <= ? ORDER BY s LIMIT ?"
        );
        args.push(SqlValue::Integer(per_row as i64));
        args.push(SqlValue::Integer(limit as i64));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args), |r| {
            Ok(ChunkHit { chunk_id: r.get(0)?, doc_id: r.get(1)?, bm25: r.get(2)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The rows (an item with its handoff, comments and evidence is one; any other doc is its own) with a chunk
    /// matching `expr` within `scope`.
    pub fn rows_matching(&self, expr: &str, scope: &Scope) -> Result<std::collections::HashSet<String>> {
        let mut sql = format!(
            "SELECT DISTINCT {ROW_KEY} FROM search_fts \
             JOIN search_chunk c ON c.id = search_fts.rowid JOIN search_doc d ON d.id = c.doc_id \
             WHERE search_fts MATCH ?"
        );
        let mut args = vec![SqlValue::Text(expr.to_string())];
        scope_sql(scope, &mut sql, &mut args);
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args), |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The newest docs within `scope`: a query of filters only.
    pub fn recent(&self, scope: &Scope, limit: usize) -> Result<Vec<DocRow>> {
        let mut sql = format!("SELECT {DOC_COLS} FROM search_doc d WHERE 1 = 1");
        let mut args = Vec::new();
        scope_sql(scope, &mut sql, &mut args);
        sql.push_str(" ORDER BY d.at DESC LIMIT ?");
        args.push(SqlValue::Integer(limit as i64));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args), doc_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn docs(&self, ids: &[i64]) -> Result<Vec<DocRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut st =
            self.conn.prepare(&format!("SELECT {DOC_COLS} FROM search_doc WHERE id IN ({})", marks(ids.len())))?;
        let rows = st.query_map(params_from_iter(ids), doc_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The doc `key` names; an item's key (`work:<id>`) by any id or label of the item.
    pub fn doc_by_key(&self, key: &str) -> Result<Option<DocRow>> {
        let key = match key.strip_prefix("work:") {
            Some(id) => format!("work:{}", self.item(id)?),
            None => key.to_string(),
        };
        Ok(self
            .conn
            .query_row(&format!("SELECT {DOC_COLS} FROM search_doc WHERE key = ?"), [key], doc_row)
            .optional()?)
    }

    /// `reference` as the item it names (`label::resolve`), else as given: the index keys items by the id they
    /// were created with.
    pub fn item(&self, reference: &str) -> Result<String> {
        Ok(super::label::resolve(&self.conn, reference)?.unwrap_or_else(|| reference.to_string()))
    }

    pub fn chunks(&self, ids: &[i64]) -> Result<Vec<ChunkRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut st = self.conn.prepare(&format!(
            "SELECT id, doc_id, n, text, src_line, src_from, src_len FROM search_chunk WHERE id IN ({})",
            marks(ids.len())
        ))?;
        let rows = st.query_map(params_from_iter(ids), chunk_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn chunks_of(&self, doc_id: i64) -> Result<Vec<ChunkRow>> {
        let mut st = self.conn.prepare(
            "SELECT id, doc_id, n, text, src_line, src_from, src_len FROM search_chunk WHERE doc_id = ? ORDER BY n",
        )?;
        let rows = st.query_map([doc_id], chunk_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn refs(&self, doc_ids: &[i64]) -> Result<HashMap<i64, Vec<String>>> {
        let mut out: HashMap<i64, Vec<String>> = HashMap::new();
        if doc_ids.is_empty() {
            return Ok(out);
        }
        let mut st = self
            .conn
            .prepare(&format!("SELECT doc_id, ref FROM search_ref WHERE doc_id IN ({})", marks(doc_ids.len())))?;
        let rows = st.query_map(params_from_iter(doc_ids), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (d, r) = row?;
            out.entry(d).or_default().push(r);
        }
        Ok(out)
    }

    /// Docs that mention `reference`, newest first: for an item, by any id or label it has or had.
    pub fn mentions(&self, reference: &str, scope: &Scope, limit: usize) -> Result<Vec<DocRow>> {
        let spellings = self.spellings(reference)?;
        let mut sql = format!(
            "SELECT {} FROM search_ref r JOIN search_doc d ON d.id = r.doc_id WHERE r.ref IN ({})",
            DOC_COLS.split(", ").map(|c| format!("d.{c}")).collect::<Vec<_>>().join(", "),
            marks(spellings.len())
        );
        let mut args: Vec<SqlValue> = spellings.into_iter().map(SqlValue::Text).collect();
        scope_sql(scope, &mut sql, &mut args);
        sql.push_str(" ORDER BY d.at DESC LIMIT ?");
        args.push(SqlValue::Integer(limit as i64));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args), doc_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `reference` and, when it names an item, the id it was created with and every label it has or had.
    fn spellings(&self, reference: &str) -> Result<Vec<String>> {
        let mut out = vec![reference.to_string()];
        let item = super::label::resolve(&self.conn, reference)?;
        if let Some(id) = item {
            let mut st = self.conn.prepare_cached("SELECT label FROM work_label WHERE work_id = ?")?;
            let labels = st.query_map([&id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for s in std::iter::once(id).chain(labels) {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
        Ok(out)
    }

    /// Indexed words starting with `first`: candidates for a "did you mean".
    pub fn vocab(&self, first: char, min_docs: i64) -> Result<Vec<String>> {
        Ok(self.vocab_counts(first, min_docs)?.into_iter().map(|(t, _)| t).collect())
    }

    /// Indexed words starting with `first`, each with how many chunks hold it.
    pub fn vocab_counts(&self, first: char, min_docs: i64) -> Result<Vec<(String, i64)>> {
        let lo = first.to_string();
        let hi = char::from_u32(first as u32 + 1).map(|c| c.to_string()).unwrap_or_else(|| "\u{10ffff}".into());
        let mut st =
            self.conn.prepare("SELECT term, doc FROM search_vocab WHERE term >= ? AND term < ? AND doc >= ?")?;
        let rows = st.query_map(params![lo, hi, min_docs], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A typo's candidates: indexed words starting with `prefix` that could be within `max` edits of a word `n`
    /// characters long and are held by at least `near` chunks; one held by fewer than `far` counts only at one edit,
    /// so its length must be within one. Every word in the prefix's range is read, so a longer prefix and `rows`
    /// (`None` for no cap) bound the time.
    pub fn typo_candidates(
        &self,
        prefix: &str,
        n: usize,
        max: usize,
        (near, far): (i64, i64),
        rows: Option<usize>,
    ) -> Result<Vec<(String, i64)>> {
        let mut hi: Vec<char> = prefix.chars().collect();
        let hi = match hi.pop().and_then(|c| char::from_u32(c as u32 + 1)) {
            Some(next) => hi.into_iter().chain([next]).collect::<String>(),
            None => "\u{10ffff}".into(),
        };
        let mut st = self.conn.prepare_cached(
            "SELECT term, doc FROM (SELECT term, doc FROM search_vocab WHERE term >= ?1 AND term < ?2 LIMIT ?7) \
             WHERE doc >= ?3 AND length(term) BETWEEN ?4 - ?5 AND ?4 + ?5 \
             AND (doc >= ?6 OR length(term) BETWEEN ?4 - 1 AND ?4 + 1)",
        )?;
        let cap = rows.map_or(-1, |r| r as i64);
        let rows =
            st.query_map(params![prefix, hi, near, n as i64, max as i64, far, cap], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// How many chunks hold exactly this word.
    pub fn term_docs(&self, term: &str) -> Result<i64> {
        let n = self.conn.query_row("SELECT doc FROM search_vocab WHERE term = ?", [term], |r| r.get(0)).optional()?;
        Ok(n.unwrap_or(0))
    }

    /// (docs, chunks)
    pub fn counts(&self) -> Result<(i64, i64)> {
        Ok(self.conn.query_row(
            "SELECT (SELECT count(*) FROM search_doc), (SELECT count(*) FROM search_chunk)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    pub fn newest(&self, kind: &str, limit: usize) -> Result<Vec<DocRow>> {
        let mut st =
            self.conn.prepare(&format!("SELECT {DOC_COLS} FROM search_doc WHERE kind = ? ORDER BY at DESC LIMIT ?"))?;
        let rows = st.query_map(params![kind, limit as i64], doc_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Items' state and stage, decisions' answers, PRs' state, by id or URL.
    pub fn live(&self, work: &[String], decisions: &[String], prs: &[String]) -> Result<HashMap<String, Live>> {
        let mut out = HashMap::new();
        if !work.is_empty() {
            let mut st =
                self.conn.prepare(&format!("SELECT id, state, stage FROM work WHERE id IN ({})", marks(work.len())))?;
            for row in st.query_map(params_from_iter(texts(work)), |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })? {
                let (id, state, stage) = row?;
                out.insert(id, Live { state: Some(state), stage: Some(stage), ..Default::default() });
            }
        }
        if !decisions.is_empty() {
            let mut st = self.conn.prepare(&format!(
                "SELECT id, state, answer, answered_at FROM decision WHERE id IN ({})",
                marks(decisions.len())
            ))?;
            for row in st.query_map(params_from_iter(texts(decisions)), |r| {
                Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })? {
                let (id, state, answer, answered_at) = row?;
                out.insert(id, Live { state: Some(state), answer, answered_at, ..Default::default() });
            }
        }
        if !prs.is_empty() {
            let mut st =
                self.conn.prepare(&format!("SELECT url, state FROM pr WHERE url IN ({})", marks(prs.len())))?;
            for row in st.query_map(params_from_iter(texts(prs)), |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
                let (url, state) = row?;
                out.insert(url, Live { state: Some(state), ..Default::default() });
            }
        }
        Ok(out)
    }

    /// The latest handoff note of each item, by item id: an item row's "where it stands".
    pub fn handoff_lines(&self, work: &[String]) -> Result<HashMap<String, String>> {
        let mut out = HashMap::new();
        if work.is_empty() {
            return Ok(out);
        }
        let mut st = self.conn.prepare(&format!(
            "SELECT d.work_id, c.text FROM search_doc d JOIN search_chunk c ON c.doc_id = d.id AND c.n = 0 \
             WHERE d.kind = 'handoff' AND d.work_id IN ({})",
            marks(work.len())
        ))?;
        for row in st.query_map(params_from_iter(texts(work)), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })? {
            let (w, t) = row?;
            if let Some(t) = t {
                out.insert(w, t);
            }
        }
        Ok(out)
    }

    /// The keys the store's item ids and labels carry.
    pub fn item_keys(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(super::label::ITEM_KEYS)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn session_names(&self) -> Result<HashMap<String, String>> {
        let mut st = self.conn.prepare("SELECT id, name FROM session WHERE name IS NOT NULL AND name != ''")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn actor_names(&self) -> Result<HashMap<String, String>> {
        let mut st = self.conn.prepare("SELECT id, coalesce(name, id) FROM actor")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The thing an exact id names, as (key or target, title): `ITEM-n`, `D-n`, `M-n`, `MK-n`, `REL-n`, a PR, a sha.
    pub fn exists(&self, table: Exists, id: &str) -> Result<Option<(String, String)>> {
        let (sql, arg): (&str, String) = match table {
            Exists::Work => {
                let Some(id) = super::label::resolve(&self.conn, id)? else { return Ok(None) };
                ("SELECT id, title FROM work WHERE id = ?", id)
            }
            Exists::Decision => ("SELECT id, what FROM decision WHERE id = ?", id.to_string()),
            Exists::Mistake => {
                ("SELECT id, kind || coalesce(' ' || tool, '') FROM mistake WHERE id = ?", id.to_string())
            }
            Exists::Release => ("SELECT id, coalesce(tags, '') FROM release WHERE id = ?", id.to_string()),
            Exists::Message => (
                "SELECT 'M-' || seq, substr(json_extract(data, '$.text'), 1, 120) FROM event \
                 WHERE type = 'msg.sent' AND seq = ?",
                id.trim_start_matches("M-").to_string(),
            ),
            Exists::Pr => ("SELECT url, coalesce(title, '') FROM pr WHERE url = ?", id.to_string()),
            Exists::Commit => (
                "SELECT substr(id, length(rtrim(id, '0123456789abcdef')) + 1), body_md FROM gh_thread \
                 WHERE kind = 'commit' AND id LIKE 'commit:%:' || ?1 || '%' LIMIT 1",
                id.to_string(),
            ),
            Exists::Session => (
                "SELECT id, coalesce(name, id) FROM session WHERE id = ?1 OR lower(name) = lower(?1) \
                 OR (length(?1) >= 8 AND id >= ?1 AND id < ?1 || 'g') LIMIT 1",
                id.to_string(),
            ),
        };
        Ok(self.conn.query_row(sql, [arg], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    // The loom rows the indexer reads.

    pub fn last_seq(&self) -> Result<i64> {
        Ok(self.conn.query_row("SELECT coalesce(max(seq), 0) FROM event", [], |r| r.get(0))?)
    }

    pub fn events_after(&self, seq: i64, limit: usize) -> Result<Vec<EventRef>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT seq, ts, type, actor_id, session_id, work_id, decision_id, subject, \
             CASE WHEN type IN ('msg.sent', 'work.handoff', 'work.commented') THEN data END \
             FROM event WHERE seq > ? AND type NOT IN {UNINDEXED} ORDER BY seq LIMIT ?"
        ))?;
        let rows = st.query_map(params![seq, limit as i64], |r| {
            Ok(EventRef {
                seq: r.get(0)?,
                ts: r.get(1)?,
                kind: r.get(2)?,
                actor_id: r.get(3)?,
                session_id: r.get(4)?,
                work_id: r.get(5)?,
                decision_id: r.get(6)?,
                subject: r.get(7)?,
                data: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The indexed events after `seq`, counted up to `cap`, and when the first of them happened.
    pub fn behind(&self, seq: i64, cap: usize) -> Result<(i64, Option<String>)> {
        let n = self.conn.query_row(
            &format!("SELECT count(*) FROM (SELECT 1 FROM event WHERE seq > ? AND type NOT IN {UNINDEXED} LIMIT ?)"),
            params![seq, cap as i64],
            |r| r.get(0),
        )?;
        let first = if n == 0 {
            None
        } else {
            self.conn
                .query_row(
                    &format!("SELECT ts FROM event WHERE seq > ? AND type NOT IN {UNINDEXED} ORDER BY seq LIMIT 1"),
                    [seq],
                    |r| r.get(0),
                )
                .optional()?
        };
        Ok((n, first))
    }

    /// Every id of a loom source, for the backfill.
    pub fn all_ids(&self, table: AllIds) -> Result<Vec<String>> {
        let sql = match table {
            AllIds::Work => "SELECT id FROM work",
            AllIds::Decision => "SELECT id FROM decision",
            AllIds::Mistake => "SELECT id FROM mistake",
            AllIds::Pr => "SELECT url FROM pr",
            AllIds::Session => "SELECT id FROM session",
            AllIds::Message => "SELECT seq FROM event WHERE type = 'msg.sent'",
        };
        let mut st = self.conn.prepare(sql)?;
        let rows = st.query_map([], |r| match r.get_ref(0)? {
            rusqlite::types::ValueRef::Integer(i) => Ok(i.to_string()),
            v => Ok(v.as_str()?.to_string()),
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn work_src(&self, id: &str) -> Result<Option<WorkSrc>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, title, body_md, repo, coalesce(accountable_id, created_by), created_at, \
                 coalesce((SELECT label FROM work_label l WHERE l.work_id = work.id AND l.current = 1), id) \
                 FROM work WHERE id = ?",
                [id],
                |r| {
                    Ok(WorkSrc {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        body: r.get(2)?,
                        repo: r.get(3)?,
                        actor: r.get(4)?,
                        created_at: r.get(5)?,
                        label: r.get(6)?,
                    })
                },
            )
            .optional()?)
    }

    /// The latest `work.handoff` of an item: (body, actor, ts).
    pub fn handoff_src(&self, work_id: &str) -> Result<Option<(String, String, String)>> {
        Ok(self
            .conn
            .query_row(
                "SELECT json_extract(data, '$.body_md'), actor_id, ts FROM event \
                 WHERE work_id = ? AND type = 'work.handoff' ORDER BY seq DESC LIMIT 1",
                [work_id],
                |r| Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    /// Live comments of an item, and the ids of its deleted ones.
    pub fn comment_src(&self, work_id: &str) -> Result<(Vec<CommentSrc>, Vec<String>)> {
        let mut st = self
            .conn
            .prepare("SELECT id, work_id, actor_id, body_md, created_at, deleted_at FROM comment WHERE work_id = ?")?;
        let rows = st.query_map([work_id], |r| {
            Ok((
                CommentSrc { id: r.get(0)?, work_id: r.get(1)?, actor: r.get(2)?, body: r.get(3)?, at: r.get(4)? },
                r.get::<_, Option<String>>(5)?.is_some(),
            ))
        })?;
        let (mut live, mut gone) = (Vec::new(), Vec::new());
        for row in rows {
            let (c, deleted) = row?;
            if deleted { gone.push(c.id) } else { live.push(c) }
        }
        Ok((live, gone))
    }

    pub fn evidence_src(&self, work_id: &str) -> Result<Vec<EvidenceSrc>> {
        let mut st = self.conn.prepare(
            "SELECT id, work_id, kind, ref, substr(body_md, 1, 1600), created_by, created_at FROM evidence WHERE work_id = ?",
        )?;
        let rows = st.query_map([work_id], |r| {
            Ok(EvidenceSrc {
                id: r.get(0)?,
                work_id: r.get(1)?,
                kind: r.get(2)?,
                reference: r.get(3)?,
                body: r.get(4)?,
                actor: r.get(5)?,
                at: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn decision_src(&self, id: &str) -> Result<Option<DecisionSrc>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, what, ask, unblocks, options, answer, work_id, asked_by, opened_at FROM decision WHERE id = ?",
                [id],
                |r| {
                    Ok(DecisionSrc {
                        id: r.get(0)?,
                        what: r.get(1)?,
                        ask: r.get(2)?,
                        unblocks: r.get(3)?,
                        options: r.get(4)?,
                        answer: r.get(5)?,
                        work_id: r.get(6)?,
                        asked_by: r.get(7)?,
                        at: r.get(8)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn mistake_src(&self, id: &str) -> Result<Option<MistakeSrc>> {
        let m = self
            .conn
            .query_row(
                "SELECT id, kind, provenance, tool, error_text, work_id, session_id, repo, at FROM mistake WHERE id = ?",
                [id],
                |r| {
                    Ok(MistakeSrc {
                        id: r.get(0)?,
                        kind: r.get(1)?,
                        provenance: r.get(2)?,
                        tool: r.get(3)?,
                        error: r.get(4)?,
                        work_id: r.get(5)?,
                        session_id: r.get(6)?,
                        repo: r.get(7)?,
                        at: r.get(8)?,
                        notes: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut m) = m else { return Ok(None) };
        let mut st = self.conn.prepare("SELECT provenance, text FROM mistake_note WHERE mistake_id = ? ORDER BY n")?;
        m.notes = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(Some(m))
    }

    pub fn pr_src(&self, url: &str) -> Result<Option<PrSrc>> {
        let pr = self
            .conn
            .query_row(
                "SELECT url, repo, number, title, branch, work_id, author_id, coalesce(opened_at, synced_at) FROM pr \
                 WHERE url = ?",
                [url],
                |r| {
                    Ok(PrSrc {
                        url: r.get(0)?,
                        repo: r.get(1)?,
                        number: r.get(2)?,
                        title: r.get(3)?,
                        branch: r.get(4)?,
                        work_id: r.get(5)?,
                        author: r.get(6)?,
                        at: r.get(7)?,
                        thread: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut pr) = pr else { return Ok(None) };
        let mut st = self.conn.prepare(
            "SELECT kind, author, body_md FROM gh_thread WHERE parent = ? AND kind != 'commit' AND body_md != '' \
             ORDER BY created_at",
        )?;
        pr.thread = st.query_map([url], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok(Some(pr))
    }

    /// Threads synced after `after` (all when None): the PRs and commits they dirty, and the newest `synced_at`.
    pub fn threads_since(&self, after: Option<&str>) -> Result<(Vec<String>, Vec<CommitSrc>, Option<String>)> {
        let mut st = self.conn.prepare(
            "SELECT t.kind, t.parent, t.id, t.body_md, coalesce(t.work_id, p.work_id), t.created_at, t.synced_at \
             FROM gh_thread t LEFT JOIN pr p ON p.url = t.parent WHERE t.synced_at > ? ORDER BY t.synced_at",
        )?;
        let rows = st.query_map([after.unwrap_or("")], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        let (mut prs, mut commits, mut newest) = (Vec::new(), Vec::new(), None);
        for row in rows {
            let (kind, parent, id, body, work_id, at, synced) = row?;
            if kind == "commit" {
                commits.push(CommitSrc { sha: id, parent, subject: body, work_id, at });
            } else if parent.contains("/pull/") && !prs.contains(&parent) {
                prs.push(parent);
            }
            newest = Some(synced);
        }
        Ok((prs, commits, newest))
    }

    /// `msg.sent` M-n: (seq, ts, actor, session, work, data).
    pub fn message_src(&self, seq: i64) -> Result<Option<EventRef>> {
        Ok(self
            .conn
            .query_row(
                "SELECT seq, ts, type, actor_id, session_id, work_id, decision_id, subject, data FROM event \
                 WHERE seq = ? AND type = 'msg.sent'",
                [seq],
                |r| {
                    Ok(EventRef {
                        seq: r.get(0)?,
                        ts: r.get(1)?,
                        kind: r.get(2)?,
                        actor_id: r.get(3)?,
                        session_id: r.get(4)?,
                        work_id: r.get(5)?,
                        decision_id: r.get(6)?,
                        subject: r.get(7)?,
                        data: r.get(8)?,
                    })
                },
            )
            .optional()?)
    }

    pub fn session_src(&self, id: &str) -> Result<Option<SessionSrc>> {
        Ok(self
            .conn
            .query_row("SELECT id, name, cwd, started_at FROM session WHERE id = ?", [id], |r| {
                Ok(SessionSrc { id: r.get(0)?, name: r.get(1)?, cwd: r.get(2)?, started_at: r.get(3)? })
            })
            .optional()?)
    }

    pub fn run_by_agent(&self, agent_id: &str) -> Result<Option<RunSrc>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id, agent_id, kind, work_id, session_id, ended_at IS NOT NULL FROM run WHERE agent_id = ?",
                [agent_id],
                |r| {
                    Ok(RunSrc {
                        id: r.get(0)?,
                        agent_id: r.get(1)?,
                        kind: r.get(2)?,
                        work_id: r.get(3)?,
                        session_id: r.get(4)?,
                        ended: r.get(5)?,
                    })
                },
            )
            .optional()?)
    }
}

pub enum Exists {
    Work,
    Decision,
    Mistake,
    Release,
    Message,
    Pr,
    Commit,
    Session,
}

pub enum AllIds {
    Work,
    Decision,
    Mistake,
    Pr,
    Session,
    Message,
}

/// The embedded and waiting chunk counts, kept so an answer's footer needs no scan. Every chunk write shifts them in
/// its own transaction; a stamp from another version of loom, or none, means they are counted again.
pub(crate) const COUNTS: &str = "search.embed_counts";
const COUNTS_STAMP: &str = concat!("1 ", env!("CARGO_PKG_VERSION"));

/// A change to the kept counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shift {
    pub embedded: i64,
    pub waiting: i64,
}

impl std::ops::SubAssign for Shift {
    fn sub_assign(&mut self, o: Shift) {
        self.embedded -= o.embedded;
        self.waiting -= o.waiting;
    }
}

/// The kept counts, when this version of loom wrote them.
pub(crate) fn kept_counts(c: &Connection) -> rusqlite::Result<Option<(i64, i64)>> {
    let v: Option<String> = c.query_row("SELECT value FROM meta WHERE key = ?", [COUNTS], |r| r.get(0)).optional()?;
    Ok(v.and_then(|v| {
        let (stamp, counts) = v.split_once('|')?;
        let (e, w) = counts.split_once(' ')?;
        (stamp == COUNTS_STAMP).then_some((e.parse().ok()?, w.parse().ok()?))
    }))
}

pub(crate) fn keep_counts(c: &Connection, embedded: i64, waiting: i64) -> rusqlite::Result<()> {
    let value = format!("{COUNTS_STAMP}|{embedded} {waiting}");
    c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, ?)", params![COUNTS, value]).map(|_| ())
}

/// Moves the kept counts by `s`; with none kept there is nothing to move, and the keeper counts them.
pub(crate) fn shift_counts(c: &Connection, s: Shift) -> rusqlite::Result<()> {
    if s == Shift::default() {
        return Ok(());
    }
    match kept_counts(c)? {
        Some((e, w)) => keep_counts(c, e + s.embedded, w + s.waiting),
        None => Ok(()),
    }
}

/// Drops the kept counts, for a write whose change is not known without a scan.
pub(crate) fn stale_counts(c: &Connection) -> rusqlite::Result<()> {
    c.execute("DELETE FROM meta WHERE key = ?", [COUNTS]).map(|_| ())
}

/// Deletes a doc and everything of it; returns what its chunks held, so the kept counts can move.
fn drop_doc(c: &Connection, id: i64) -> rusqlite::Result<Shift> {
    let gone = c.query_row(
        "SELECT count(*) FILTER (WHERE length(emb) = ?2), count(*) FILTER (WHERE emb IS NULL) FROM search_chunk \
         WHERE doc_id = ?1",
        params![id, crate::search::embed::BLOB_LEN as i64],
        |r| Ok(Shift { embedded: r.get(0)?, waiting: r.get(1)? }),
    )?;
    c.execute("DELETE FROM search_fts WHERE rowid IN (SELECT id FROM search_chunk WHERE doc_id = ?)", [id])?;
    c.execute("DELETE FROM search_chunk WHERE doc_id = ?", [id])?;
    c.execute("DELETE FROM search_ref WHERE doc_id = ?", [id])?;
    c.execute("DELETE FROM search_doc WHERE id = ?", [id])?;
    Ok(gone)
}

fn scope_sql(scope: &Scope, sql: &mut String, args: &mut Vec<SqlValue>) {
    if !scope.kinds.is_empty() {
        sql.push_str(&format!(" AND d.kind IN ({})", marks(scope.kinds.len())));
        args.extend(texts(&scope.kinds));
    }
    if !scope.skip_kinds.is_empty() {
        sql.push_str(&format!(" AND d.kind NOT IN ({})", marks(scope.skip_kinds.len())));
        args.extend(texts(&scope.skip_kinds));
    }
    if let Some(repo) = &scope.repo {
        sql.push_str(" AND d.repo = ?");
        args.push(SqlValue::Text(repo.clone()));
    }
    if let Some(w) = &scope.work_id {
        sql.push_str(" AND d.work_id = ?");
        args.push(SqlValue::Text(w.clone()));
    }
    if !scope.by.is_empty() {
        let m = marks(scope.by.len());
        sql.push_str(&format!(" AND (d.actor_id IN ({m}) OR d.session_id IN ({m}))"));
        args.extend(texts(&scope.by));
        args.extend(texts(&scope.by));
    }
    if let Some(since) = &scope.since {
        sql.push_str(" AND d.at >= ?");
        args.push(SqlValue::Text(since.clone()));
    }
    if let Some(s) = &scope.skip_session {
        sql.push_str(&format!(
            " AND NOT (d.session_id IS ? AND d.kind IN ({}))",
            marks(scope.skip_kinds_for_session.len().max(1))
        ));
        args.push(SqlValue::Text(s.clone()));
        if scope.skip_kinds_for_session.is_empty() {
            args.push(SqlValue::Text(String::new()));
        } else {
            args.extend(texts(&scope.skip_kinds_for_session));
        }
    }
}
