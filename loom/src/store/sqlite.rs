use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ToSqlOutput, Value as SqlValue, ValueRef};
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params, params_from_iter};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::busy::{self, Holder};
use super::*;
use crate::error::Error;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Distinct statements a connection keeps prepared (rusqlite's default is 16; one board read runs about 60).
const STATEMENT_CACHE: usize = 256;
/// How much of the database file a server connection maps (`map_for_reads`); the rest is read as before.
const MMAP_BYTES: i64 = 1 << 30;
/// Meta key set when a migration needs the log replayed (`ops::rebuild`), cleared by the replay.
pub const REPLAY_KEY: &str = "rebuild.pending";
/// A table's statement in the schema, created under `as_name` (SQLite's table rebuild: copy, drop, rename).
fn table_as(name: &str, as_name: &str) -> String {
    let head = format!("CREATE TABLE IF NOT EXISTS {name} (");
    let start = SCHEMA.find(&head).unwrap_or_else(|| panic!("schema.sql has the {name} table"));
    let end = start + SCHEMA[start..].find("\n);").expect("the table ends") + 2;
    SCHEMA[start..end].replace(&head, &format!("CREATE TABLE {as_name} ("))
}

/// The run columns a v14 table has, copied into the v15 one.
const RUN_V14: &str = "id, work_id, parent_run_id, resumes_run_id, session_id, agent_id, actor_id, kind, model, cc_version, cwd, branch, transcript_path, started_at, last_seen_at, exec_state, ended_at, end_reason, summary, resumed_by, tokens_in, tokens_out, cache_read, cache_write, tokens_exact";

/// The mistake columns a v15 table has, copied into the v16 one.
const MISTAKE_V15: &str = "id, num, kind, provenance, signal, at, recorded_at, recorded_by, session_id, run_id, agent_id, work_id, repo, cwd, git_head, git_branch, tool, tool_input, exit_code, is_error, error_text, loaded, context_tokens, transcript_path, transcript_ref, detected_by, fix_ref, impact_ref, dedupe";

/// The decision columns a v16 table has, copied into the v17 one.
const DECISION_V16: &str = "id, num, kind, what, ask, unblocks, options, gate_for, work_id, run_id, asked_by_session, asked_by, opened_at, state, answer, answered_by, answered_at, closed_at, answered_grant, stage, reviewed_head, answer_from";

pub struct SqliteStore {
    conn: Connection,
    path: PathBuf,
    /// Set for an agent's process: what it reads leaves out the desk messages it may not read (`Viewer`).
    viewer: Option<Viewer>,
    /// When set, no wait for the writer lock goes past it (`set_deadline`).
    deadline: Option<Instant>,
    /// The marker naming this database's writer while it holds the lock.
    holder: Holder,
    /// How long a write waits for the lock (`busy::budget`).
    busy_budget: Duration,
}

/// An agent's session reading the store: every event and feed read in its process leaves out the room
/// messages, and the files sent with them, that are another session's desk (`ops::desk::visible_to`). The one
/// filter every reader of events, current and future, goes through; the owner's processes and loom serve have
/// none. It keeps desk talk out of other sessions' views; it is no secret from anything that reads loom.db itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Viewer {
    /// The owner's actor id (`[self] id`), which says who wrote a message.
    pub owner: String,
    pub session: Option<String>,
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Error {
        // A statement busy past SQLite's own wait is the same retryable failure as a write that gave up.
        if busy::is_busy(&e) {
            return busy::statement_busy();
        }
        Error::internal(format!("sqlite: {e}"))
    }
}

impl SqliteStore {
    fn on(conn: Connection, path: &Path) -> SqliteStore {
        let (viewer, deadline, holder) = (None, None, Holder::new(path));
        SqliteStore { conn, path: path.to_path_buf(), viewer, deadline, holder, busy_budget: busy::budget() }
    }

    pub fn open(path: &Path) -> Result<SqliteStore> {
        create_private(path)?;
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        retry_busy(|| conn.pragma_update(None, "journal_mode", "WAL"))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        plan_once(&conn)?;
        let mut store = SqliteStore::on(conn, path);
        let born = store.schema_version()? == 0;
        if store.schema_version()? != SCHEMA_VERSION {
            // v15 rebuilds the run table, which other tables reference: SQLite's table rebuild needs foreign keys
            // off, and the pragma can't change inside a transaction.
            store.conn.pragma_update(None, "foreign_keys", "OFF")?;
            store.begin_immediate()?;
            let done = store.schema_version().and_then(|v| {
                if v != SCHEMA_VERSION {
                    // CREATE TABLE IF NOT EXISTS leaves an existing table as it was: columns added since go here.
                    if v == 1 {
                        store.conn.execute_batch("ALTER TABLE pr ADD COLUMN base TEXT")?;
                    }
                    if (1..=2).contains(&v) {
                        store.conn.execute_batch(
                            "ALTER TABLE pr ADD COLUMN detail TEXT NOT NULL DEFAULT '{}'; \
                             ALTER TABLE session ADD COLUMN name TEXT;",
                        )?;
                    }
                    // Checked, not assumed from `v`: an older binary run in between resets user_version to its own.
                    let has = |table: &str, col: &str| -> rusqlite::Result<bool> {
                        store.conn.query_row(
                            &format!("SELECT count(*) FROM pragma_table_info('{table}') WHERE name = ?"),
                            [col],
                            |r| r.get::<_, i64>(0).map(|n| n > 0),
                        )
                    };
                    if v >= 1 && !has("decision", "answered_grant")? {
                        store.conn.execute_batch("ALTER TABLE decision ADD COLUMN answered_grant TEXT")?;
                    }
                    for (col, ty) in [
                        ("edited_at", "TEXT"),
                        ("deleted_at", "TEXT"),
                        ("mirror_state", "TEXT CHECK (mirror_state IN ('pending', 'posted', 'failed'))"),
                        ("mirror_target", "TEXT"),
                        ("mirror_url", "TEXT"),
                        ("mirror_error", "TEXT"),
                    ] {
                        if v >= 1 && !has("comment", col)? {
                            store.conn.execute_batch(&format!("ALTER TABLE comment ADD COLUMN {col} {ty}"))?;
                        }
                    }
                    for (col, ty) in [
                        ("horizon", "TEXT NOT NULL DEFAULT 'now' CHECK (horizon IN ('now', 'next', 'later'))"),
                        ("plan_rank", "REAL"),
                    ] {
                        if v >= 1 && !has("work", col)? {
                            store.conn.execute_batch(&format!("ALTER TABLE work ADD COLUMN {col} {ty}"))?;
                        }
                    }
                    for col in ["stage", "reviewed_head"] {
                        if v >= 1 && !has("decision", col)? {
                            store.conn.execute_batch(&format!("ALTER TABLE decision ADD COLUMN {col} TEXT"))?;
                        }
                    }
                    for col in ["cache_read", "cache_write", "tokens_exact"] {
                        if v >= 1 && !has("run", col)? {
                            store.conn.execute_batch(&format!(
                                "ALTER TABLE run ADD COLUMN {col} INTEGER NOT NULL DEFAULT 0"
                            ))?;
                        }
                    }
                    if v >= 1 && !has("release", "merged_into")? {
                        store.conn.execute_batch("ALTER TABLE release ADD COLUMN merged_into TEXT")?;
                    }
                    if v >= 1 && !has("release", "rollback")? {
                        store.conn.execute_batch("ALTER TABLE release ADD COLUMN rollback TEXT NOT NULL DEFAULT '{}'")?;
                    }
                    // v10: stages are a replay of the whole log, so the first open after the columns appear asks
                    // for one (`App::open` runs it); the PRs' items seed `pr_link`.
                    let stages_new = v >= 1 && !has("work", "stage")?;
                    // v11: the feed is a projection of the whole log, so its first open replays it too.
                    let feed_new = v >= 1 && !store.conn.query_row(
                        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'feed'",
                        [],
                        |r| r.get::<_, i64>(0).map(|n| n > 0),
                    )?;
                    if stages_new {
                        store.conn.execute_batch(
                            "ALTER TABLE work ADD COLUMN stage TEXT NOT NULL DEFAULT 'planned' CHECK (stage IN \
                             ('planned', 'building', 'in_pr', 'merged', 'on_qa', 'qa_verified', 'in_prod', 'cancelled')); \
                             ALTER TABLE work ADD COLUMN stage_since TEXT; \
                             ALTER TABLE work ADD COLUMN stage_cause TEXT;",
                        )?;
                    }
                    // v20: a usage sample names its account, which joins the primary key: the old table moves
                    // aside and its rows come back as the unknown account.
                    let usage_old = v >= 1 && !has("usage_sample", "account")?;
                    if usage_old {
                        store.conn.execute_batch("ALTER TABLE usage_sample RENAME TO usage_sample_v19;")?;
                    }
                    // v13, v18: SQLite can't change a CHECK, so an evidence table that doesn't know the newest kind
                    // moves aside and is copied into the new one.
                    let evidence_old = v >= 1 && store.conn.query_row(
                        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'evidence' \
                         AND sql NOT LIKE '%review_eval%'",
                        [],
                        |r| r.get::<_, i64>(0).map(|n| n > 0),
                    )?;
                    let evidence_flags = evidence_old && has("evidence", "flags")?;
                    if evidence_old {
                        store.conn.execute_batch(
                            "DROP INDEX IF EXISTS evidence_work; ALTER TABLE evidence RENAME TO evidence_v12;",
                        )?;
                    }
                    if v >= 1 && !evidence_old && !has("evidence", "superseded_by")? {
                        store.conn.execute_batch("ALTER TABLE evidence ADD COLUMN superseded_by TEXT")?;
                    }
                    for col in ["account", "rest_since", "rest_by"] {
                        if v >= 1 && !has("session", col)? {
                            store.conn.execute_batch(&format!("ALTER TABLE session ADD COLUMN {col} TEXT"))?;
                        }
                    }
                    if v >= 1 && !has("lock", "pr")? {
                        store.conn.execute_batch("ALTER TABLE lock ADD COLUMN pr TEXT")?;
                    }
                    let provenance_new = v >= 1 && !has("decision", "answer_from")?;
                    if provenance_new {
                        store.conn.execute_batch("ALTER TABLE decision ADD COLUMN answer_from TEXT")?;
                    }
                    // v14: search (`search_*`) covers what work_fts held; `loom work find` and `work new` scan.
                    store.conn.execute_batch("DROP TABLE IF EXISTS work_fts")?;
                    // v15: a run table whose kinds lack research and qa is rebuilt under the new CHECK (SQLite's
                    // table rebuild: copy, drop, rename; foreign keys are off, so the references stay on `run`).
                    let runs_old = v >= 1 && store.conn.query_row(
                        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'run' \
                         AND sql NOT LIKE '%''research''%'",
                        [],
                        |r| r.get::<_, i64>(0).map(|n| n > 0),
                    )?;
                    if runs_old {
                        store.conn.execute_batch(&format!(
                            "{}; INSERT INTO run_v15 ({RUN_V14}) SELECT {RUN_V14} FROM run; DROP TABLE run; \
                             ALTER TABLE run_v15 RENAME TO run;",
                            table_as("run", "run_v15")
                        ))?;
                    }
                    // v16: the same rebuild gives mistake its new kinds and the outcome, set from the facts below.
                    let mistakes_old = v >= 1 && store.conn.query_row(
                        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'mistake' \
                         AND sql NOT LIKE '%code_defect%'",
                        [],
                        |r| r.get::<_, i64>(0).map(|n| n > 0),
                    )?;
                    if mistakes_old {
                        store.conn.execute_batch(&format!(
                            "{}; INSERT INTO mistake_v16 ({MISTAKE_V15}, outcome) SELECT {MISTAKE_V15}, \
                             'caught_before_merge' FROM mistake; DROP TABLE mistake; \
                             ALTER TABLE mistake_v16 RENAME TO mistake;",
                            table_as("mistake", "mistake_v16")
                        ))?;
                    }
                    // v24: who stopped the call a hook recorded; older rows keep none (`Mistake::by_loom`).
                    let mistake_table = store
                        .conn
                        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'mistake'")?
                        .exists([])?;
                    if mistake_table && !has("mistake", "source")? {
                        store.conn.execute_batch(
                            "ALTER TABLE mistake ADD COLUMN source TEXT \
                             CHECK (source IN ('loom_guard', 'harness', 'repeated_failure'))",
                        )?;
                    }
                    // v17: a decision table whose kinds lack task is rebuilt the same way, after the columns added
                    // above, so every one of them is copied.
                    let decisions_old = v >= 1 && store.conn.query_row(
                        "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'decision' \
                         AND sql NOT LIKE '%''task''%'",
                        [],
                        |r| r.get::<_, i64>(0).map(|n| n > 0),
                    )?;
                    if decisions_old {
                        store.conn.execute_batch(&format!(
                            "{}; INSERT INTO decision_v17 ({DECISION_V16}) SELECT {DECISION_V16} FROM decision; \
                             DROP TABLE decision; ALTER TABLE decision_v17 RENAME TO decision;",
                            table_as("decision", "decision_v17")
                        ))?;
                    }
                    // v22: the rollups are recomputed from the whole log in this migration, also when a binary from
                    // before v23 (which filled `fact_seq`) ran in between and left the rollups behind the log. Later
                    // binaries keep the rollups, and their watermark catches a gap (`reconcile_rollups`), so a
                    // version that only adds a table (v24, v25, v26) rewrites nothing.
                    let rollups_new = (1..23).contains(&v);
                    // v23: `work_activity.fact_seq`; the rollups are rebuilt below, which fills it.
                    let has_fact_seq = store
                        .conn
                        .prepare("SELECT 1 FROM pragma_table_info('work_activity') WHERE name = 'fact_seq'")?
                        .exists([])?;
                    let has_table = store
                        .conn
                        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'work_activity'")?
                        .exists([])?;
                    if has_table && !has_fact_seq {
                        store.conn.execute_batch("ALTER TABLE work_activity ADD COLUMN fact_seq INTEGER")?;
                    }
                    store.conn.execute_batch(SCHEMA)?;
                    if rollups_new {
                        rebuild_rollups(&store.conn)?;
                    }
                    if usage_old {
                        store.conn.execute_batch(
                            "INSERT OR IGNORE INTO usage_sample (ts, window, pct, resets_at, account) \
                             SELECT ts, window, pct, resets_at, '' FROM usage_sample_v19; DROP TABLE usage_sample_v19;",
                        )?;
                    }
                    if mistakes_old {
                        backfill_outcomes(&store.conn)?;
                    }
                    if evidence_old {
                        let cols = format!(
                            "id, work_id, run_id, proof_n, kind, revision, ref, body_md, ok, created_by, created_at{}",
                            if evidence_flags { ", flags" } else { "" }
                        );
                        store.conn.execute_batch(&format!(
                            "INSERT INTO evidence ({cols}) SELECT {cols} FROM evidence_v12; DROP TABLE evidence_v12;"
                        ))?;
                        // A review recorded without --revision was for the head its gates recorded; the matrix and
                        // the council read reviews by head.
                        store.conn.execute_batch(
                            "UPDATE evidence SET revision = (SELECT json_extract(e.data, '$.head') FROM event e \
                             WHERE e.type = 'decision.reviewed' AND json_extract(e.data, '$.evidence') = evidence.id \
                             AND json_extract(e.data, '$.head') IS NOT NULL ORDER BY e.seq LIMIT 1) \
                             WHERE kind = 'review' AND revision IS NULL;",
                        )?;
                    }
                    // Answers from before v13 get their provenance from their events' envelopes.
                    if provenance_new && !stages_new && !feed_new {
                        store.conn.execute(
                            "INSERT OR REPLACE INTO meta (key, value) VALUES (?, 'v13')",
                            [REPLAY_KEY],
                        )?;
                    }
                    if stages_new {
                        store.conn.execute_batch(
                            "INSERT OR IGNORE INTO pr_link (pr_url, work_id) SELECT url, work_id FROM pr \
                             WHERE work_id IS NOT NULL;",
                        )?;
                        store.conn.execute(
                            "INSERT OR REPLACE INTO meta (key, value) VALUES (?, 'v10')",
                            [REPLAY_KEY],
                        )?;
                    }
                    if feed_new && !stages_new {
                        store.conn.execute(
                            "INSERT OR REPLACE INTO meta (key, value) VALUES (?, 'v11')",
                            [REPLAY_KEY],
                        )?;
                    }
                    // Gates the sync opened before v7 wait on review, as the projection replays them.
                    store.conn.execute_batch(
                        "UPDATE decision SET stage = 'awaiting_review' \
                         WHERE stage IS NULL AND gate_for IS NOT NULL AND asked_by = 'service:gh'",
                    )?;
                    store.conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                }
                Ok(store.conn.execute_batch("COMMIT")?)
            });
            if let Err(e) = done {
                let _ = store.conn.execute_batch("ROLLBACK");
                let _ = store.conn.pragma_update(None, "foreign_keys", "ON");
                return Err(e);
            }
            store.conn.pragma_update(None, "foreign_keys", "ON")?;
        }
        // A v28 room_desks made before `seen_at` existed lacks it, which the version can't tell: checked at each open.
        let column = |name: &str| -> Result<bool> {
            let q = "SELECT count(*) FROM pragma_table_info('room_desks') WHERE name = ?";
            Ok(store.conn.query_row(q, [name], |r| r.get::<_, i64>(0))? > 0)
        };
        if column("handle")? && !column("seen_at")? {
            store.conn.execute_batch(
                "ALTER TABLE room_desks ADD COLUMN seen_at TEXT NOT NULL DEFAULT ''; \
                 UPDATE room_desks SET seen_at = placed_at;",
            )?;
        }
        // The rollups are checked against the log at every writer's open, not by
        // `user_version` alone: an older writer that ran across the migration left events they don't hold.
        if super::rollup::behind(&store.conn)? {
            store.begin_immediate()?;
            let done =
                super::rollup::behind(&store.conn).and_then(|b| if b { rebuild_rollups(&store.conn) } else { Ok(0) });
            match done {
                Ok(_) => store.conn.execute_batch("COMMIT")?,
                Err(e) => {
                    let _ = store.conn.execute_batch("ROLLBACK");
                    return Err(e);
                }
            }
        }
        if born && std::env::var(crate::owner::BIRTH_VAR).is_ok_and(|v| v == "off") {
            store
                .conn
                .execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, 'off')", [crate::owner::META_KEY])?;
        }
        Ok(store)
    }

    /// One meta value, read-only and on any schema version (no migration, no write): what a command checks before it
    /// decides to open the database at all (`loom github status` reads the owner-proof marker this way).
    pub fn peek_meta(path: &Path, key: &str) -> Result<Option<String>> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        Ok(conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    /// One of `loom serve`'s read connections. The writer (`open`) has already brought the schema up to
    /// date, so this one only reads: `query_only` refuses any write, and WAL lets it read beside the writer and the
    /// other readers. Its reads see every commit made before they begin.
    pub fn open_reader(path: &Path) -> Result<SqliteStore> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "query_only", true)?;
        plan_once(&conn)?;
        let store = SqliteStore::on(conn, path);
        let v = store.schema_version()?;
        if v != SCHEMA_VERSION {
            return Err(Error::internal(format!("a read connection found schema v{v}, not v{SCHEMA_VERSION}")));
        }
        store.map_for_reads()?;
        Ok(store)
    }

    /// Another writer beside one `open` already brought up to date (`loom serve`'s background sync): it checks
    /// the schema and refuses another version instead of migrating, so a long-running older server never re-runs its
    /// migration over a newer binary's database, and a newer one never migrates under its own writer.
    pub fn open_peer(path: &Path) -> Result<SqliteStore> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        plan_once(&conn)?;
        let store = SqliteStore::on(conn, path);
        let v = store.schema_version()?;
        if v != SCHEMA_VERSION {
            let restart = if v > SCHEMA_VERSION { "the newer loom that moved it" } else { "this loom" };
            return Err(Error::internal(format!(
                "the database is at schema v{v}, not v{SCHEMA_VERSION}: restart loom serve with {restart}"
            )));
        }
        Ok(store)
    }

    /// A database file opened so that nothing can write it: SQLite's read-only open (no create, no write lock, no
    /// journal of its own) and `query_only`. A reader of a live WAL database still shares its `-shm` index, as every
    /// reader does; `open_snapshot` is for a file that must stay byte for byte.
    pub fn open_read_only(path: &Path) -> Result<SqliteStore> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        SqliteStore::read_only_store(path, Connection::open_with_flags(path, flags)?)
    }

    /// A finalized snapshot read so that it stays byte for byte (`readonly::snapshot`): what `loom replay --check`
    /// reads.
    pub fn open_snapshot(path: &Path) -> Result<SqliteStore> {
        SqliteStore::read_only_store(path, super::readonly::snapshot(path)?)
    }

    fn read_only_store(path: &Path, conn: Connection) -> Result<SqliteStore> {
        conn.pragma_update(None, "query_only", true)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        plan_once(&conn)?;
        let store = SqliteStore::on(conn, path);
        let v = store.schema_version()?;
        if v != SCHEMA_VERSION {
            return Err(Error::usage(format!("{} has schema v{v}; this loom reads v{SCHEMA_VERSION}", path.display())));
        }
        Ok(store)
    }

    /// A database file read so that nothing on disk changes (`readonly::untouched`): what `loom skills audit` reads.
    pub fn open_untouched(path: &Path) -> Result<SqliteStore> {
        SqliteStore::read_only_store(path, super::readonly::untouched(path)?)
    }

    /// The server's connections read the file through a memory map instead of copying each page out of the
    /// OS cache (SQLite's own page cache is 2 MB; the board's reads touch far more of an 870k-event log).
    pub fn map_for_reads(&self) -> Result<()> {
        self.conn.pragma_update(None, "mmap_size", MMAP_BYTES)?;
        Ok(())
    }

    /// Housekeeping `loom serve` runs now and then on its write connection: the query planner's statistics
    /// (`PRAGMA optimize`), a merge step of the words index, and a WAL checkpoint that waits for no reader.
    pub fn maintain(&self) -> Result<()> {
        self.conn.execute_batch(
            "PRAGMA optimize; INSERT INTO event_fts (event_fts, rank) VALUES ('merge', 200); PRAGMA wal_checkpoint(PASSIVE);",
        )?;
        Ok(())
    }

    /// Ends a read a panic left open, so the connection's next read starts a transaction of its own.
    pub fn end_open_read(&self) {
        if !self.conn.is_autocommit() {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }

    fn schema_version(&self) -> Result<i64> {
        retry_busy(|| self.conn.pragma_query_value(None, "user_version", |r| r.get(0)))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn journal_mode(&self) -> Result<String> {
        Ok(self.conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?)
    }

    pub fn integrity(&self) -> Result<String> {
        Ok(self.conn.pragma_query_value(None, "quick_check", |r| r.get(0))?)
    }

    /// Takes the write lock, trying again with jittered backoff (`busy::retry`) for up to `busy::budget()` or to the
    /// deadline, whichever comes first. SQLite's own busy wait is off meanwhile, so the backoff alone paces the tries.
    fn begin_immediate(&mut self) -> Result<()> {
        let budget = self.busy_budget;
        let by_budget = Instant::now() + budget;
        let end = self.deadline.map_or(by_budget, |d| d.min(by_budget));
        self.conn.busy_timeout(Duration::ZERO)?;
        let got = busy::retry(end, || self.conn.execute_batch("BEGIN IMMEDIATE"));
        self.conn.busy_timeout(self.statement_timeout())?;
        match got? {
            Some(()) => Ok(()),
            None if self.deadline.is_some_and(|d| d < by_budget) => Err(busy_past_deadline()),
            None => Err(busy::stayed_busy(budget, self.holder.named())),
        }
    }

    /// SQLite's busy wait for one statement: `BUSY_TIMEOUT`, cut to what is left before the deadline.
    fn statement_timeout(&self) -> Duration {
        self.deadline.map_or(BUSY_TIMEOUT, |at| at.saturating_duration_since(Instant::now()).min(BUSY_TIMEOUT))
    }

    /// No wait for the writer lock goes past `at`: a write that can't start by then fails with `Timeout`. A hook has
    /// its runtime's timeout, after which the runtime goes on without it; a claim must answer before that, refused as
    /// busy, rather than be cut off and let the edit through unreserved.
    pub fn set_deadline(&mut self, at: Instant) -> Result<()> {
        self.deadline = Some(at);
        self.conn.busy_timeout(self.statement_timeout())?;
        Ok(())
    }

    /// Ends `set_deadline`: writes wait the whole busy budget again.
    pub fn clear_deadline(&mut self) -> Result<()> {
        self.deadline = None;
        self.conn.busy_timeout(BUSY_TIMEOUT)?;
        Ok(())
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }
}

/// v16: each mistake's outcome from its facts (`Outcome::derive`): its signal and who caught it, whether its linked
/// PR (`caused_by`, else a PR `impact_ref`, as a URL, `owner/name#N` or `name#N`) had merged by then, and whether its
/// `impact_ref` is a run on a merged commit or tag.
fn backfill_outcomes(conn: &Connection) -> Result<()> {
    let rows: Vec<Mistake> = {
        let mut stmt = conn.prepare(&format!("SELECT {MISTAKE_COLS} FROM mistake"))?;
        stmt.query_map([], mistake_row)?.collect::<rusqlite::Result<_>>()?
    };
    for m in rows {
        let linked =
            m.caused_by.as_deref().or(m.impact_ref.as_deref().filter(|r| r.contains('#') || r.contains("/pull/")));
        let merged_before = match linked {
            Some(r) => {
                conn.query_row(
                    "SELECT count(*) FROM pr WHERE merged_at IS NOT NULL AND merged_at <= ?2 AND (url = ?1 \
                 OR repo || '#' || number = ?1 OR substr(repo, instr(repo, '/') + 1) || '#' || number = ?1)",
                    params![r, m.at],
                    |r| r.get::<_, i64>(0),
                )? > 0
            }
            None => false,
        };
        let ran_after_merge = match m.impact_ref.as_deref() {
            Some(r) => conn.query_row("SELECT count(*) FROM deploy WHERE url = ?", [r], |r| r.get::<_, i64>(0))? > 0,
            None => false,
        };
        let outcome = Outcome::derive(&m, &OutcomeFacts { merged_before, ran_after_merge, ran_on: None });
        conn.execute("UPDATE mistake SET outcome = ? WHERE id = ?", params![outcome, m.id])?;
    }
    Ok(())
}

/// A cached statement is planned once. Without the planner stability guarantee SQLite marks nearly every
/// `col = ?` filter as "re-plan when rebound", and rusqlite clears a statement's bindings when it goes back to the
/// cache, so every read was parsed and planned again (a fifth of the board's time at 870k events). Loom keeps no
/// ANALYZE statistics, so a bound value never changes a plan anyway. The cache holds the board's distinct reads.
fn plan_once(conn: &Connection) -> Result<()> {
    conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
    conn.set_prepared_statement_cache_capacity(STATEMENT_CACHE);
    Ok(())
}

/// The busy handler already waits `BUSY_TIMEOUT`; retrying covers longer contention and the startup
/// steps (switching to WAL, reading the schema version) that can return busy without waiting.
fn retry_busy<T>(f: impl FnMut() -> rusqlite::Result<T>) -> Result<T> {
    let budget = busy::budget();
    busy::retry(Instant::now() + budget, f)?.ok_or_else(|| busy::stayed_busy(budget, None))
}

const PAST_DEADLINE: &str = "loom's database stayed busy past this command's deadline";

fn busy_past_deadline() -> Error {
    Error::new(crate::error::ErrorCode::Timeout, PAST_DEADLINE)
}

/// Whether `e` says the database stayed busy: past a write's budget, a statement's wait or the command's deadline.
pub fn stayed_busy(e: &Error) -> bool {
    e.code == crate::error::ErrorCode::Busy
        || (e.code == crate::error::ErrorCode::Timeout && e.message == PAST_DEADLINE)
}

/// The database holds commands, summaries and decisions: new directories are 0700 and a new file 0600
/// (SQLite gives its -wal and -shm files the database file's mode). On Windows a new file and a folder made here get
/// an access list naming only the user; the -wal and -shm files take their folder's, so a data folder that was
/// already there keeps its own access for them.
fn create_private(path: &Path) -> Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        crate::sys::create_private_dir(dir)?;
    }
    match crate::sys::open_private(std::fs::OpenOptions::new().write(true).create_new(true), path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}

struct RollbackOnDrop<'a>(&'a Connection);

impl Drop for RollbackOnDrop<'_> {
    fn drop(&mut self) {
        if !self.0.is_autocommit() {
            let _ = self.0.execute_batch("ROLLBACK");
        }
    }
}

impl Store for SqliteStore {
    #[track_caller]
    fn write<T>(&mut self, f: impl FnOnce(&mut dyn Tx) -> Result<T>) -> Result<T> {
        let op = busy::op(std::panic::Location::caller());
        self.begin_immediate()?;
        let held = Instant::now();
        let done = {
            let mut marked = busy::Marked::new(&mut self.holder, &op);
            let rollback = RollbackOnDrop(&self.conn);
            let mut tx = SqliteTx { c: rollback.0, seen: None, viewer: self.viewer.as_ref(), filtered: true };
            let value = f(&mut tx);
            marked.clear();
            value.and_then(|v| Ok(rollback.0.execute_batch("COMMIT").map(|_| v)?))
        };
        busy::log_slow(&self.path, held.elapsed(), &op);
        done
    }

    fn read<T>(&mut self, f: impl FnOnce(&dyn Reader) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN DEFERRED")?;
        let rollback = RollbackOnDrop(&self.conn);
        let seen = Memo::default();
        let value = f(&SqliteTx { c: rollback.0, seen: Some(&seen), viewer: self.viewer.as_ref(), filtered: true })?;
        rollback.0.execute_batch("COMMIT")?;
        Ok(value)
    }

    fn data_version(&mut self) -> Result<i64> {
        Ok(self.conn.pragma_query_value(None, "data_version", |r| r.get(0))?)
    }
}

struct SqliteTx<'a> {
    c: &'a Connection,
    /// What this read already read, by query (`memo`); none in a write, whose reads must see its writes.
    seen: Option<&'a Memo>,
    viewer: Option<&'a Viewer>,
    /// Off while a write derives state (projections, a rebuild): those read the whole log.
    filtered: bool,
}

impl SqliteStore {
    /// What this process may read of the desk (`Viewer`); `None` reads everything.
    pub fn set_viewer(&mut self, viewer: Option<Viewer>) {
        self.viewer = viewer;
    }

    /// Whether reads are filtered for an agent's session (`set_viewer`).
    pub fn filtered_for_agent(&self) -> bool {
        self.viewer.is_some()
    }

    /// Whether this database proves its owner: every database but a test one, born with `LOOM_OWNER_PROOF=off`
    /// (D-648). Read from the database, so every process on it, the CLI's and the desktop's alike, decides the same.
    pub fn proves_owner(&self) -> Result<bool> {
        let marker: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?", [crate::owner::META_KEY], |r| r.get(0))
            .optional()?;
        Ok(marker.as_deref() != Some("off"))
    }
}

/// One read's answers by query. A read transaction sees one snapshot, so a query asked twice in it (the
/// board's pages ask the same ones from several places: the week's messages, the stage history, the open PRs) is
/// answered from the first read.
type Memo = std::cell::RefCell<std::collections::HashMap<String, Box<dyn std::any::Any>>>;

/// A query `memo` has seen once whose answer was long: it is kept from the second ask on.
struct AskedOnce;

/// Rows an answer may have to be kept the first time it is read: a week of messages or the open PRs are; an item's
/// whole history or every tool call of a day wait for a second ask.
const MEMO_SMALL: usize = 2000;

/// How many rows an answer holds, for `memo`.
trait Weight {
    fn weight(&self) -> usize;
}

impl<T> Weight for Vec<T> {
    fn weight(&self) -> usize {
        self.len()
    }
}

impl<T> Weight for Option<T> {
    fn weight(&self) -> usize {
        1
    }
}

impl SqliteTx<'_> {
    /// `read`'s answer, or the one this read already got for the same `key`.
    /// A small answer is kept at once; a long one (an item's whole history, a week of events) only
    /// once its query comes a second time, so a read that asks for it once pays for no copy nobody reads back.
    fn memo<T: Clone + Weight + 'static>(
        &self,
        key: impl FnOnce() -> String,
        read: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let Some(seen) = self.seen else { return read() };
        let key = key();
        let asked = {
            let m = seen.borrow();
            match m.get(&key) {
                Some(v) => match v.downcast_ref::<T>() {
                    Some(v) => return Ok(v.clone()),
                    None => v.is::<AskedOnce>(),
                },
                None => false,
            }
        };
        let v = read()?;
        let keep: Box<dyn std::any::Any> =
            if asked || v.weight() <= MEMO_SMALL { Box::new(v.clone()) } else { Box::new(AskedOnce) };
        seen.borrow_mut().insert(key, keep);
        Ok(v)
    }

    /// The viewer this read is filtered for, if any.
    fn view(&self) -> Option<&Viewer> {
        self.viewer.filter(|_| self.filtered)
    }

    fn raw_feed(&self, q: &FeedQuery) -> Result<Vec<FeedRow>> {
        let mut f = Filter::default();
        if let Some((at, id)) = &q.before {
            let at = SqlValue::Text(at.to_string());
            f.raw("(at < ? OR (at = ? AND id < ?))", [at.clone(), at, SqlValue::Text(id.clone())]);
        }
        if let Some(t) = q.since {
            f.raw("at >= ?", [SqlValue::Text(t.to_string())]);
        }
        if let Some(s) = q.changed_after {
            f.raw("upd_seq > ?", [SqlValue::Integer(s)]);
        }
        let kinds: Vec<&str> = q.kinds.iter().map(String::as_str).collect();
        f.any_of("kind", &kinds);
        for (kind, verb) in &q.except {
            f.raw("NOT (kind = ? AND verb = ?)", [SqlValue::Text(kind.clone()), SqlValue::Text(verb.clone())]);
        }
        if let Some(w) = &q.work_id {
            f.raw("id IN (SELECT feed_id FROM feed_work WHERE work_id = ?)", [SqlValue::Text(w.clone())]);
        }
        let works: Vec<&str> = q.work_ids.iter().map(String::as_str).collect();
        if !works.is_empty() {
            let marks = vec!["?"; works.len()].join(", ");
            let linked = if q.newest_per_work {
                format!("w.work_id IN ({marks})")
            } else {
                format!("id IN (SELECT feed_id FROM feed_work WHERE work_id IN ({marks}))")
            };
            f.raw(&linked, works.iter().map(|w| SqlValue::Text(w.to_string())));
        }
        f.eq("repo", q.repo.as_deref());
        f.eq("branch", q.branch.as_deref());
        f.eq("person", q.person.as_deref());
        f.eq("session_id", q.session_id.as_deref());
        if q.sessioned {
            f.raw("session_id IS NOT NULL", []);
        }
        // Each item's newest row is the first of its rows by (at, id), its rows read through `feed_work_by`; a row
        // newest for several items is read once.
        let sql = if q.newest_per_work {
            format!(
                "SELECT {FEED_COLS} FROM feed WHERE id IN (SELECT feed_id FROM (SELECT w.feed_id, row_number() \
                 OVER (PARTITION BY w.work_id ORDER BY f.at DESC, f.id DESC) AS nth \
                 FROM feed_work w JOIN feed f ON f.id = w.feed_id{}) WHERE nth = 1) ORDER BY at DESC, id DESC{}",
                f.sql(),
                limit(q.limit)
            )
        } else {
            format!("SELECT {FEED_COLS} FROM feed{} ORDER BY at DESC, id DESC{}", f.sql(), limit(q.limit))
        };
        self.many(&sql, params_from_iter(f.args), feed_row)
    }

    fn raw_events(&self, q: &EventQuery) -> Result<Vec<Event>> {
        let (sql, args) = event_sql(q);
        self.many(&sql, params_from_iter(args), event_row)
    }

    fn raw_event(&self, seq: i64) -> Result<Option<Event>> {
        self.one(&format!("SELECT {EVENT_COLS} FROM event WHERE seq = ?"), [seq], event_row)
    }

    /// Whether the viewer may read `e`: a room message (or a chase or escalation of one) by its desk thread, a file
    /// by the desk it was sent on; everything else always.
    fn readable(&self, v: &Viewer, e: &Event, memo: &mut crate::domain::ops::desk::Memo) -> Result<bool> {
        use crate::domain::ops::desk;
        let id_of = |e: &Event, k: &str| {
            e.data.get(k).and_then(serde_json::Value::as_str).or(e.subject.as_deref()).map(str::to_string)
        };
        let message = match e.kind.as_str() {
            "msg.sent" => Some(e.clone()),
            "msg.received" | "msg.chased" | "msg.escalated" => {
                let seq = id_of(e, "msg").and_then(|m| m.strip_prefix("M-").and_then(|n| n.parse::<i64>().ok()));
                match seq {
                    Some(seq) => self.raw_event(seq)?.or_else(|| Some(e.clone())),
                    None => Some(e.clone()),
                }
            }
            "artefact.added" => {
                let d = e.data.get("desk").and_then(serde_json::Value::as_str);
                return Ok(desk::visible_to(true, v.session.as_deref(), d));
            }
            // A teammate's envelope held for the owner reaches no agent's read.
            "team.held" => return Ok(false),
            _ => None,
        };
        let Some(m) = message else { return Ok(true) };
        let d = desk::classify_with(&v.owner, &m, memo, &mut |seq| self.raw_event(seq))?;
        Ok(desk::visible_to(true, v.session.as_deref(), d.as_deref()))
    }

    fn visible_events(&self, events: Vec<Event>) -> Result<Vec<Event>> {
        let Some(v) = self.view() else { return Ok(events) };
        let mut memo = crate::domain::ops::desk::Memo::default();
        let mut out = Vec::with_capacity(events.len());
        for e in events {
            if self.readable(v, &e, &mut memo)? {
                out.push(e);
            }
        }
        Ok(out)
    }

    /// A feed line from a room message the viewer may not read (one written before desk messages stopped making
    /// lines) is left out.
    fn visible_feed(&self, rows: Vec<FeedRow>) -> Result<Vec<FeedRow>> {
        let Some(v) = self.view() else { return Ok(rows) };
        let mut memo = crate::domain::ops::desk::Memo::default();
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let hidden = match row.id.strip_prefix("room:").and_then(|n| n.parse::<i64>().ok()) {
                Some(seq) => match self.raw_event(seq)? {
                    Some(e) => !self.readable(v, &e, &mut memo)?,
                    None => false,
                },
                None => false,
            };
            if !hidden {
                out.push(row);
            }
        }
        Ok(out)
    }
}

macro_rules! sql_enum {
    ($($t:ty),+) => {$(
        impl FromSql for $t {
            fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
                v.as_str()?.parse().map_err(|e: Error| FromSqlError::Other(e.message.into()))
            }
        }
        impl ToSql for $t {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                Ok(ToSqlOutput::from(self.as_str()))
            }
        }
    )+};
}

sql_enum!(
    ActorKind,
    WorkType,
    Priority,
    Risk,
    ExtSource,
    WorkState,
    RunKind,
    ExecState,
    DecisionKind,
    DecisionState,
    GateFor,
    EvidenceKind,
    Source,
    PrState,
    PrReview,
    PrAwaiting,
    CiState,
    IssueState,
    ClaimKind,
    ClaimHow,
    HoldKind,
    RuleStatus,
    MirrorState,
    ThreadKind,
    Horizon,
    Stage,
    MistakeKind,
    Provenance,
    DetectedBy,
    Outcome,
    MistakeSource,
    EnforceLevel,
    ClassStatus,
    FindingSeverity,
    FindingOutcome,
    FlakeStatus,
    ResidentKind
);

impl FromSql for Ts {
    fn column_result(v: ValueRef<'_>) -> FromSqlResult<Self> {
        v.as_str()?.parse().map_err(|e: Error| FromSqlError::Other(e.message.into()))
    }
}

impl ToSql for Ts {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(ToSqlOutput::from(self.to_string()))
    }
}

fn json_text<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).expect("serializable")
}

fn opt_json<T: DeserializeOwned>(r: &Row, i: usize) -> rusqlite::Result<Option<T>> {
    let s: Option<String> = r.get(i)?;
    s.map(|s| {
        serde_json::from_str(&s)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, e.into()))
    })
    .transpose()
}

fn from_json<T: DeserializeOwned>(r: &Row, i: usize) -> rusqlite::Result<T> {
    let s: String = r.get(i)?;
    serde_json::from_str(&s)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, e.into()))
}

/// The `event_claim_subject` index's own term (schema.sql).
const CLAIM_EVENTS: &str = "type GLOB 'claim.*'";

/// The SQL and its values that read `q`'s events: what the reads run, and what a plan test explains.
fn event_sql(q: &EventQuery) -> (String, Vec<SqlValue>) {
    let mut f = Filter::default();
    if let Some(s) = q.after_seq {
        f.raw("seq > ?", [SqlValue::Integer(s)]);
    }
    if let Some(s) = q.before_seq {
        f.raw("seq < ?", [SqlValue::Integer(s)]);
    }
    let kinds: Vec<&str> = q.kinds.iter().map(String::as_str).collect();
    // A file's claim events by their subject: the partial index of claim events (schema v27) is used only by a read
    // whose terms include its own, word for word.
    let claim_subject = q.subject.is_some() && !kinds.is_empty() && kinds.iter().all(|k| k.starts_with("claim."));
    if claim_subject {
        f.raw(CLAIM_EVENTS, []);
    }
    // With a session, run, decision, claim subject or recipient named, its own index is the narrow one; SQLite (no
    // ANALYZE) took the type index and scanned every event of the kind. `+type` keeps the type off the index.
    // A session's events of some kinds use the (session, type, seq) index, so the type stays on it, a run named
    // too: walking the run's index would pass every other event of the run.
    let by_session_type = q.session_id.is_some() && !kinds.is_empty();
    let narrow = q.dedupe.is_some()
        || (q.run_id.is_some() && !by_session_type)
        || (q.session_id.is_some() && kinds.is_empty())
        || q.decision_id.is_some()
        || q.inbox_for.is_some()
        || q.to_session.is_some()
        || claim_subject
        || !q.reply_to.is_empty();
    // An item's newest event of some kinds (its last fact, on every board card) is the max over the
    // (work_id, type, seq) index, read from the index alone; walking the item's events back read row after row.
    if let (Some(work), true, Some(1), true) = (&q.work_id, q.newest_first, q.limit, !kinds.is_empty())
        && only_work_and_kinds(q)
    {
        let marks = vec!["?"; kinds.len()].join(", ");
        let sql = format!(
            "SELECT {EVENT_COLS} FROM event WHERE seq = \
             (SELECT max(seq) FROM event WHERE work_id = ? AND type IN ({marks}))"
        );
        let args = std::iter::once(work.as_str()).chain(kinds.iter().copied());
        return (sql, args.map(|a| SqlValue::Text(a.to_string())).collect());
    }
    f.any_of(if narrow { "+type" } else { "type" }, &kinds);
    f.eq("work_id", q.work_id.as_deref());
    f.eq("run_id", q.run_id.as_deref());
    f.eq("session_id", q.session_id.as_deref());
    f.eq("decision_id", q.decision_id.as_deref());
    f.eq("subject", q.subject.as_deref());
    f.eq("dedupe", q.dedupe.as_deref());
    if q.no_run {
        f.raw("run_id IS NULL", []);
    }
    match (q.since, &q.session_id) {
        // A session's window, newest first. The window's first seq comes from the (session, ts) index
        // alone; the rows are then read by seq, newest first, so the read stops at the limit instead of reading
        // (and sorting) every row of a long window. `+ts` keeps the outer read on the seq index.
        (Some(t), Some(sid)) => {
            let t = SqlValue::Text(t.to_string());
            f.raw(
                "seq >= (SELECT min(seq) FROM event WHERE session_id = ? AND ts >= ?) AND +ts >= ?",
                [SqlValue::Text(sid.clone()), t.clone(), t],
            );
        }
        (Some(t), None) => f.raw("ts >= ?", [SqlValue::Text(t.to_string())]),
        (None, _) => {}
    }
    if let Some(t) = q.until {
        f.raw("ts < ?", [SqlValue::Text(t.to_string())]);
    }
    if let Some(s) = &q.inbox_for {
        f.raw("notify = 1 AND delivered_at IS NULL AND to_session = ?", [SqlValue::Text(s.clone())]);
    }
    if q.undelivered {
        f.raw("notify = 1 AND delivered_at IS NULL", []);
    }
    if let Some(s) = &q.to_session {
        f.raw("notify = 1 AND to_session = ?", [SqlValue::Text(s.clone())]);
    }
    if let Some(t) = &q.text {
        f.raw("instr(lower(json_extract(data, '$.text')), lower(?)) > 0", [SqlValue::Text(t.clone())]);
    }
    let replies: Vec<&str> = q.reply_to.iter().map(String::as_str).collect();
    f.any_of("json_extract(data, '$.reply_to')", &replies);
    let on: Vec<&str> = q.on.iter().map(String::as_str).collect();
    f.any_of("json_extract(data, '$.on')", &on);
    if q.threaded {
        f.raw(
            "(json_extract(data, '$.kind') IN ('request', 'handoff') OR json_extract(data, '$.reply_to') IS NOT NULL)",
            [],
        );
    }
    let order = if q.newest_first { "DESC" } else { "ASC" };
    let sql = format!("SELECT {EVENT_COLS} FROM event{} ORDER BY seq {order}{}", f.sql(), limit(q.limit));
    (sql, f.args)
}

/// WHERE clauses with their bound values.
#[derive(Default)]
struct Filter {
    clauses: Vec<String>,
    args: Vec<SqlValue>,
}

impl Filter {
    fn eq(&mut self, col: &str, v: Option<&str>) {
        if let Some(v) = v {
            self.raw(&format!("{col} = ?"), [SqlValue::Text(v.to_string())]);
        }
    }

    fn any_of(&mut self, col: &str, vals: &[&str]) {
        if !vals.is_empty() {
            let marks = vec!["?"; vals.len()].join(", ");
            self.raw(&format!("{col} IN ({marks})"), vals.iter().map(|v| SqlValue::Text(v.to_string())));
        }
    }

    fn raw(&mut self, clause: &str, args: impl IntoIterator<Item = SqlValue>) {
        self.clauses.push(clause.to_string());
        self.args.extend(args);
    }

    fn sql(&self) -> String {
        if self.clauses.is_empty() { String::new() } else { format!(" WHERE {}", self.clauses.join(" AND ")) }
    }
}

/// The query names an item and kinds, and nothing else that narrows it.
fn only_work_and_kinds(q: &EventQuery) -> bool {
    q.after_seq.is_none()
        && q.before_seq.is_none()
        && q.run_id.is_none()
        && q.session_id.is_none()
        && q.decision_id.is_none()
        && q.subject.is_none()
        && !q.no_run
        && q.since.is_none()
        && q.until.is_none()
        && q.inbox_for.is_none()
        && !q.undelivered
        && q.to_session.is_none()
        && q.text.is_none()
        && q.reply_to.is_empty()
        && !q.threaded
        && q.on.is_empty()
        && q.dedupe.is_none()
}

fn limit(n: Option<usize>) -> String {
    n.map(|n| format!(" LIMIT {n}")).unwrap_or_default()
}

const ACTOR_COLS: &str = "id, kind, name, gh_login, linear_id, is_self";

fn actor_row(r: &Row) -> rusqlite::Result<Actor> {
    Ok(Actor {
        id: r.get(0)?,
        kind: r.get(1)?,
        name: r.get(2)?,
        gh_login: r.get(3)?,
        linear_id: r.get(4)?,
        is_self: r.get(5)?,
    })
}

const WORK_COLS: &str = "id, title, body_md, type, repo, areas, priority, risk, parent_id, accountable_id, \
     created_by, created_at, ext_source, ext_ref, state, state_since, overridden, block_note, blocked, \
     blocked_reasons, exec_summary, released_in, horizon, plan_rank, stage, stage_since, stage_cause";

fn work_row(r: &Row) -> rusqlite::Result<Work> {
    Ok(Work {
        id: r.get(0)?,
        title: r.get(1)?,
        body_md: r.get(2)?,
        kind: r.get(3)?,
        repo: r.get(4)?,
        areas: from_json(r, 5)?,
        priority: r.get(6)?,
        risk: r.get(7)?,
        parent_id: r.get(8)?,
        accountable_id: r.get(9)?,
        created_by: r.get(10)?,
        created_at: r.get(11)?,
        ext_source: r.get(12)?,
        ext_ref: r.get(13)?,
        state: r.get(14)?,
        state_since: r.get(15)?,
        overridden: r.get(16)?,
        block_note: r.get(17)?,
        blocked: r.get(18)?,
        blocked_reasons: from_json(r, 19)?,
        exec_summary: from_json(r, 20)?,
        released_in: r.get(21)?,
        horizon: r.get(22)?,
        plan_rank: r.get(23)?,
        stage: r.get(24)?,
        stage_since: r.get(25)?,
        stage_cause: opt_json(r, 26)?,
    })
}

const SESSION_COLS: &str =
    "id, cwd, started_at, last_seen_at, ended_at, end_reason, is_orchestrator, name, account, rest_since, rest_by";

fn session_row(r: &Row) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        cwd: r.get(1)?,
        started_at: r.get(2)?,
        last_seen_at: r.get(3)?,
        ended_at: r.get(4)?,
        end_reason: r.get(5)?,
        is_orchestrator: r.get(6)?,
        name: r.get(7)?,
        account: r.get(8)?,
        rest_since: r.get(9)?,
        rest_by: r.get(10)?,
    })
}

const RULE_COLS: &str = "num, status, scope, text, source, when_words, answer, gate, added_by, added_session, added_at, \
     confirmed_by, confirmed_at, retired_at, retired_why";

fn rule_row(r: &Row) -> rusqlite::Result<Rule> {
    let words: String = r.get(5)?;
    Ok(Rule {
        id: format!("R-{}", r.get::<_, i64>(0)?),
        status: r.get(1)?,
        scope: r.get(2)?,
        text: r.get(3)?,
        source: r.get(4)?,
        when_words: serde_json::from_str(&words).unwrap_or_default(),
        answer: r.get(6)?,
        gate: r.get(7)?,
        added_by: r.get(8)?,
        added_session: r.get(9)?,
        added_at: r.get(10)?,
        confirmed_by: r.get(11)?,
        confirmed_at: r.get(12)?,
        retired_at: r.get(13)?,
        retired_why: r.get(14)?,
    })
}

const WAIT_COLS: &str = "domain, pid, host, run_id, session_id, priority, command, queued_at, seen_at";

fn wait_row(r: &Row) -> rusqlite::Result<LockWait> {
    Ok(LockWait {
        domain: r.get(0)?,
        pid: r.get(1)?,
        host: r.get(2)?,
        run_id: r.get(3)?,
        session_id: r.get(4)?,
        priority: r.get(5)?,
        command: r.get(6)?,
        queued_at: r.get(7)?,
        seen_at: r.get(8)?,
    })
}

const RUN_COLS: &str = "id, work_id, parent_run_id, resumes_run_id, session_id, agent_id, actor_id, kind, model, \
     cc_version, cwd, branch, transcript_path, started_at, last_seen_at, exec_state, ended_at, end_reason, summary, \
     resumed_by, tokens_in, tokens_out, cache_read, cache_write, tokens_exact, \
     (SELECT json_group_array(domain) FROM (SELECT domain FROM run_domain d WHERE d.run_id = run.id ORDER BY domain))";

const RESIDENT_COLS: &str = "id, kind, name, full_name, session_id, agent_id, role, handle, born_at, seq";

fn resident_row(r: &Row) -> rusqlite::Result<Resident> {
    Ok(Resident {
        id: r.get(0)?,
        kind: r.get(1)?,
        name: r.get(2)?,
        full_name: r.get(3)?,
        session_id: r.get(4)?,
        agent_id: r.get(5)?,
        role: r.get(6)?,
        handle: r.get(7)?,
        born_at: r.get(8)?,
        seq: r.get(9)?,
    })
}

fn run_row(r: &Row) -> rusqlite::Result<Run> {
    Ok(Run {
        id: r.get(0)?,
        work_id: r.get(1)?,
        parent_run_id: r.get(2)?,
        resumes_run_id: r.get(3)?,
        session_id: r.get(4)?,
        agent_id: r.get(5)?,
        actor_id: r.get(6)?,
        kind: r.get(7)?,
        model: r.get(8)?,
        cc_version: r.get(9)?,
        cwd: r.get(10)?,
        branch: r.get(11)?,
        transcript_path: r.get(12)?,
        started_at: r.get(13)?,
        last_seen_at: r.get(14)?,
        exec_state: r.get(15)?,
        ended_at: r.get(16)?,
        end_reason: r.get(17)?,
        summary: r.get(18)?,
        resumed_by: r.get(19)?,
        tokens_in: r.get(20)?,
        tokens_out: r.get(21)?,
        cache_read: r.get(22)?,
        cache_write: r.get(23)?,
        tokens_exact: r.get(24)?,
        domains: from_json(r, 25)?,
    })
}

const DECISION_COLS: &str = "id, kind, what, ask, unblocks, options, gate_for, work_id, run_id, asked_by_session, \
     asked_by, opened_at, state, answer, answered_by, answered_at, closed_at, answered_grant, stage, reviewed_head, \
     answer_from";

fn decision_row(r: &Row) -> rusqlite::Result<Decision> {
    Ok(Decision {
        id: r.get(0)?,
        kind: r.get(1)?,
        what: r.get(2)?,
        ask: r.get(3)?,
        unblocks: r.get(4)?,
        options: from_json(r, 5)?,
        gate_for: r.get(6)?,
        work_id: r.get(7)?,
        run_id: r.get(8)?,
        asked_by_session: r.get(9)?,
        asked_by: r.get(10)?,
        opened_at: r.get(11)?,
        state: r.get(12)?,
        answer: r.get(13)?,
        answered_by: r.get(14)?,
        answered_at: r.get(15)?,
        closed_at: r.get(16)?,
        answered_grant: r.get(17)?,
        stage: r.get(18)?,
        reviewed_head: r.get(19)?,
        answer_from: opt_json(r, 20)?,
    })
}

const EVIDENCE_COLS: &str =
    "id, work_id, run_id, proof_n, kind, revision, ref, body_md, ok, created_by, created_at, flags";

fn evidence_row(r: &Row) -> rusqlite::Result<Evidence> {
    Ok(Evidence {
        id: r.get(0)?,
        work_id: r.get(1)?,
        run_id: r.get(2)?,
        proof_n: r.get(3)?,
        kind: r.get(4)?,
        revision: r.get(5)?,
        reference: r.get(6)?,
        body_md: r.get(7)?,
        ok: r.get(8)?,
        created_by: r.get(9)?,
        created_at: r.get(10)?,
        flags: from_json(r, 11)?,
    })
}

const PR_COLS: &str = "url, repo, number, author_id, branch, work_id, title, state, review, awaiting, review_rounds, \
     ci, checks, head_sha, merge_sha, opened_at, merged_at, synced_at, base, detail";

/// `PR_COLS` plus the items beyond `work_id` it links (`pr_link`).
const PR_SELECT: &str = "url, repo, number, author_id, branch, work_id, title, state, review, awaiting, review_rounds, \
     ci, checks, head_sha, merge_sha, opened_at, merged_at, synced_at, base, detail, \
     (SELECT json_group_array(w.work_id) FROM (SELECT work_id FROM pr_link WHERE pr_url = pr.url \
       AND work_id IS NOT pr.work_id ORDER BY work_id) w) AS also_work";

fn pr_row(r: &Row) -> rusqlite::Result<Pr> {
    Ok(Pr {
        url: r.get(0)?,
        repo: r.get(1)?,
        number: r.get(2)?,
        author_id: r.get(3)?,
        branch: r.get(4)?,
        base: r.get(18)?,
        work_id: r.get(5)?,
        title: r.get(6)?,
        state: r.get(7)?,
        review: r.get(8)?,
        awaiting: r.get(9)?,
        review_rounds: r.get(10)?,
        ci: r.get(11)?,
        checks: from_json(r, 12)?,
        head_sha: r.get(13)?,
        merge_sha: r.get(14)?,
        opened_at: r.get(15)?,
        merged_at: r.get(16)?,
        synced_at: r.get(17)?,
        detail: from_json(r, 19)?,
        also_work: from_json(r, 20)?,
    })
}

const ISSUE_COLS: &str =
    "ref, url, repo, number, title, state, author, assignees, labels, work_id, updated_at, synced_at";

fn issue_row(r: &Row) -> rusqlite::Result<GhIssue> {
    Ok(GhIssue {
        reference: r.get(0)?,
        url: r.get(1)?,
        repo: r.get(2)?,
        number: r.get(3)?,
        title: r.get(4)?,
        state: r.get(5)?,
        author: r.get(6)?,
        assignees: from_json(r, 7)?,
        labels: from_json(r, 8)?,
        work_id: r.get(9)?,
        updated_at: r.get(10)?,
        synced_at: r.get(11)?,
    })
}

const COMMENT_COLS: &str = "id, work_id, actor_id, body_md, created_at, edited_at, deleted_at, mirror_state, \
     mirror_target, mirror_url, mirror_error";

fn comment_row(r: &Row) -> rusqlite::Result<Comment> {
    let state: Option<MirrorState> = r.get(7)?;
    let target: Option<String> = r.get(8)?;
    let mirror = match (state, target) {
        (Some(state), Some(target)) => Some(Mirror { state, target, url: r.get(9)?, error: r.get(10)? }),
        _ => None,
    };
    Ok(Comment {
        id: r.get(0)?,
        work_id: r.get(1)?,
        actor_id: r.get(2)?,
        body_md: r.get(3)?,
        created_at: r.get(4)?,
        edited_at: r.get(5)?,
        deleted_at: r.get(6)?,
        mirror,
    })
}

fn write_comment(conn: &Connection, verb: &str, c: &Comment) -> rusqlite::Result<usize> {
    let m = c.mirror.as_ref();
    conn.execute(
        &format!("{verb} INTO comment ({COMMENT_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"),
        params![
            c.id,
            c.work_id,
            c.actor_id,
            c.body_md,
            c.created_at,
            c.edited_at,
            c.deleted_at,
            m.map(|m| m.state.as_str()),
            m.map(|m| m.target.as_str()),
            m.and_then(|m| m.url.as_deref()),
            m.and_then(|m| m.error.as_deref())
        ],
    )
}

const THREAD_COLS: &str =
    "id, work_id, parent, kind, author, body_md, state, path, line, url, created_at, updated_at, synced_at";

fn thread_row(r: &Row) -> rusqlite::Result<GhThread> {
    Ok(GhThread {
        id: r.get(0)?,
        work_id: r.get(1)?,
        parent: r.get(2)?,
        kind: r.get(3)?,
        author: r.get(4)?,
        body_md: r.get(5)?,
        state: r.get(6)?,
        path: r.get(7)?,
        line: r.get(8)?,
        url: r.get(9)?,
        created_at: r.get(10)?,
        updated_at: r.get(11)?,
        synced_at: r.get(12)?,
    })
}

const DEPLOY_COLS: &str =
    "id, repo, sha, workflow, event, branch, status, conclusion, url, created_at, updated_at, synced_at";

fn deploy_row(r: &Row) -> rusqlite::Result<Deploy> {
    Ok(Deploy {
        id: r.get(0)?,
        repo: r.get(1)?,
        sha: r.get(2)?,
        workflow: r.get(3)?,
        event: r.get(4)?,
        branch: r.get(5)?,
        status: r.get(6)?,
        conclusion: r.get(7)?,
        url: r.get(8)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
        synced_at: r.get(11)?,
    })
}

fn claim_row(r: &Row) -> rusqlite::Result<Claim> {
    Ok(Claim { kind: r.get(0)?, target: r.get(1)?, session_id: r.get(2)?, how: r.get(3)?, claimed_at: r.get(4)? })
}

fn issue_link_row(r: &Row) -> rusqlite::Result<IssueLink> {
    Ok(IssueLink {
        work_id: r.get(0)?,
        reference: r.get(1)?,
        linked_by: r.get(2)?,
        linked_at: r.get(3)?,
        written: r.get(4)?,
    })
}

const RELEASE_COLS: &str = "id, tags, recorded_at, verified_at, \
     (SELECT json_group_array(work_id) FROM (SELECT work_id FROM release_work w WHERE w.release_id = release.id \
      ORDER BY work_id)), merged_into, rollback";

fn release_row(r: &Row) -> rusqlite::Result<Release> {
    Ok(Release {
        id: r.get(0)?,
        tags: from_json(r, 1)?,
        recorded_at: r.get(2)?,
        verified_at: r.get(3)?,
        work_ids: from_json(r, 4)?,
        merged_into: r.get(5)?,
        rollback: from_json(r, 6)?,
    })
}

const MISTAKE_COLS: &str = "id, kind, provenance, signal, at, recorded_at, recorded_by, session_id, run_id, agent_id, \
     work_id, repo, cwd, git_head, git_branch, tool, tool_input, exit_code, is_error, error_text, loaded, context_tokens, \
     transcript_path, transcript_ref, detected_by, fix_ref, impact_ref, outcome, class_id, caused_by, files, leak, should_catch_at, \
     source";

fn mistake_row(r: &Row) -> rusqlite::Result<Mistake> {
    Ok(Mistake {
        id: r.get(0)?,
        kind: r.get(1)?,
        provenance: r.get(2)?,
        signal: r.get(3)?,
        at: r.get(4)?,
        recorded_at: r.get(5)?,
        recorded_by: r.get(6)?,
        session_id: r.get(7)?,
        run_id: r.get(8)?,
        agent_id: r.get(9)?,
        work_id: r.get(10)?,
        repo: r.get(11)?,
        cwd: r.get(12)?,
        git_head: r.get(13)?,
        git_branch: r.get(14)?,
        tool: r.get(15)?,
        tool_input: r.get(16)?,
        exit_code: r.get(17)?,
        is_error: r.get(18)?,
        error_text: r.get(19)?,
        loaded: from_json(r, 20)?,
        context_tokens: r.get(21)?,
        transcript_path: r.get(22)?,
        transcript_ref: r.get(23)?,
        detected_by: r.get(24)?,
        fix_ref: r.get(25)?,
        impact_ref: r.get(26)?,
        outcome: r.get(27)?,
        class_id: r.get(28)?,
        caused_by: r.get(29)?,
        files: from_json(r, 30)?,
        leak: r.get(31)?,
        caught_at: None,
        should_catch_at: r.get(32)?,
        source: r.get(33)?,
        notes: Vec::new(),
    })
}

const CLASS_COLS: &str = "id, title, kind, repo, scope, rule, level, min_level, enforcement_ref, proven_by, status, \
     work_id, created_by, created_at, updated_at, enforced_at";

fn class_row(r: &Row) -> rusqlite::Result<MistakeClass> {
    Ok(MistakeClass {
        id: r.get(0)?,
        title: r.get(1)?,
        kind: r.get(2)?,
        repo: r.get(3)?,
        scope: r.get(4)?,
        rule: r.get(5)?,
        level: r.get(6)?,
        min_level: r.get(7)?,
        enforcement_ref: r.get(8)?,
        proven_by: r.get(9)?,
        status: r.get(10)?,
        work_id: r.get(11)?,
        created_by: r.get(12)?,
        created_at: r.get(13)?,
        updated_at: r.get(14)?,
        enforced_at: r.get(15)?,
    })
}

const FINDING_COLS: &str = "id, pr_url, head, severity, asked, title, repro, files, reviewer, run_id, outcome, \
     rerun_ref, rerun_exit, mistake_id, created_by, created_at, resolved_at, bug_class, link, tokens";

fn finding_row(r: &Row) -> rusqlite::Result<Finding> {
    Ok(Finding {
        id: r.get(0)?,
        pr_url: r.get(1)?,
        head: r.get(2)?,
        severity: r.get(3)?,
        asked: r.get(4)?,
        title: r.get(5)?,
        repro: r.get(6)?,
        files: from_json(r, 7)?,
        reviewer: r.get(8)?,
        run_id: r.get(9)?,
        outcome: r.get(10)?,
        rerun_ref: r.get(11)?,
        rerun_exit: r.get(12)?,
        mistake_id: r.get(13)?,
        created_by: r.get(14)?,
        created_at: r.get(15)?,
        resolved_at: r.get(16)?,
        bug_class: r.get(17)?,
        link: r.get(18)?,
        tokens: r.get(19)?,
    })
}

fn flake_row(r: &Row) -> rusqlite::Result<Flake> {
    Ok(Flake {
        id: format!("FL-{}", r.get::<_, i64>(0)?),
        repo: r.get(1)?,
        test: r.get(2)?,
        status: r.get(3)?,
        fix_ref: r.get(4)?,
        work_id: r.get(5)?,
        created_at: r.get(6)?,
        quarantine_ref: r.get(7)?,
        hits: Vec::new(),
    })
}

fn flake_hit_row(r: &Row) -> rusqlite::Result<FlakeHit> {
    Ok(FlakeHit { run_ref: r.get(0)?, sha: r.get(1)?, at: r.get(2)?, provenance: r.get(3)?, recorded_by: r.get(4)? })
}

fn flake_num(id: &str) -> Option<i64> {
    id.strip_prefix("FL-")?.parse().ok()
}

fn mistake_note_row(r: &Row) -> rusqlite::Result<MistakeNote> {
    Ok(MistakeNote { n: r.get(0)?, provenance: r.get(1)?, actor_id: r.get(2)?, at: r.get(3)?, text: r.get(4)? })
}

const USAGE_COLS: &str = "ts, window, pct, resets_at, account";
/// At most this many accounts are read for `latest_usage_each`: one per Claude config dir on the laptop.
const USAGE_ACCOUNTS_MAX: usize = 32;

fn usage_row(r: &Row) -> rusqlite::Result<UsageSample> {
    Ok(UsageSample { ts: r.get(0)?, window: r.get(1)?, pct: r.get(2)?, resets_at: r.get(3)?, account: r.get(4)? })
}

const LOCK_COLS: &str = "domain, run_id, pid, child_pid, host, command, acquired_at, lease_until, pr";

const HOLD_COLS: &str =
    "num, kind, repo, value, label, session_id, run_id, work_id, branch, host, held_at, released_at, released_why";

fn hold_row(r: &Row) -> rusqlite::Result<Hold> {
    Ok(Hold {
        id: format!("H-{}", r.get::<_, i64>(0)?),
        kind: r.get(1)?,
        repo: r.get(2)?,
        value: r.get(3)?,
        label: r.get(4)?,
        session_id: r.get(5)?,
        run_id: r.get(6)?,
        work_id: r.get(7)?,
        branch: r.get(8)?,
        host: r.get(9)?,
        held_at: r.get(10)?,
        released_at: r.get(11)?,
        released_why: r.get(12)?,
    })
}

fn hold_num(id: &str) -> Option<i64> {
    id.trim().strip_prefix("H-").or_else(|| id.trim().strip_prefix("h-")).and_then(|n| n.parse().ok())
}

fn lock_row(r: &Row) -> rusqlite::Result<Lock> {
    Ok(Lock {
        domain: r.get(0)?,
        run_id: r.get(1)?,
        pid: r.get(2)?,
        child_pid: r.get(3)?,
        host: r.get(4)?,
        command: r.get(5)?,
        acquired_at: r.get(6)?,
        lease_until: r.get(7)?,
        pr: r.get(8)?,
    })
}

const EVENT_COLS: &str = "seq, id, ts, type, actor_id, session_id, run_id, work_id, decision_id, subject, outcome, \
     data, source, notify, to_session, delivered_at, dedupe";

fn event_row(r: &Row) -> rusqlite::Result<Event> {
    Ok(Event {
        seq: r.get(0)?,
        id: r.get(1)?,
        ts: r.get(2)?,
        kind: r.get(3)?,
        actor_id: r.get(4)?,
        session_id: r.get(5)?,
        run_id: r.get(6)?,
        work_id: r.get(7)?,
        decision_id: r.get(8)?,
        subject: r.get(9)?,
        outcome: r.get(10)?,
        data: from_json(r, 11)?,
        source: r.get(12)?,
        notify: r.get(13)?,
        to_session: r.get(14)?,
        delivered_at: r.get(15)?,
        dedupe: r.get(16)?,
    })
}

const FEED_COLS: &str = "id, at, seq, upd_seq, kind, verb, repo, branch, pr_url, person, actor_id, session_id, run_id, \
     outcome, data, (SELECT group_concat(work_id, ',') FROM feed_work w WHERE w.feed_id = feed.id)";

fn feed_row(r: &Row) -> rusqlite::Result<FeedRow> {
    let works: Option<String> = r.get(15)?;
    let mut works: Vec<String> = works.map(|w| w.split(',').map(str::to_string).collect()).unwrap_or_default();
    works.sort();
    Ok(FeedRow {
        id: r.get(0)?,
        at: r.get(1)?,
        seq: r.get(2)?,
        upd_seq: r.get(3)?,
        kind: r.get(4)?,
        verb: r.get(5)?,
        repo: r.get(6)?,
        branch: r.get(7)?,
        pr_url: r.get(8)?,
        person: r.get(9)?,
        actor_id: r.get(10)?,
        session_id: r.get(11)?,
        run_id: r.get(12)?,
        outcome: r.get(13)?,
        data: from_json(r, 14)?,
        works,
    })
}

impl SqliteTx<'_> {
    fn one<T>(&self, sql: &str, args: impl rusqlite::Params, f: fn(&Row) -> rusqlite::Result<T>) -> Result<Option<T>> {
        Ok(self.c.prepare_cached(sql)?.query_row(args, f).optional()?)
    }

    fn many<T>(&self, sql: &str, args: impl rusqlite::Params, f: fn(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>> {
        let mut stmt = self.c.prepare_cached(sql)?;
        let rows = stmt.query_map(args, f)?;
        Ok(rows.collect::<rusqlite::Result<Vec<T>>>()?)
    }

    /// `id` as the item it names (`label::resolve`): every read and every write keyed by an item uses the id it was
    /// created with, whichever id or label the caller had. Anything that names no item stays as given.
    fn item(&self, id: &str) -> Result<String> {
        Ok(super::label::resolve(self.c, id)?.unwrap_or_else(|| id.to_string()))
    }

    fn item_of(&self, id: Option<&str>) -> Result<Option<String>> {
        id.map(|id| self.item(id)).transpose()
    }

    fn items(&self, ids: &[String]) -> Result<Vec<String>> {
        ids.iter().map(|id| self.item(id)).collect()
    }

    fn strings(&self, sql: &str, arg: &str) -> Result<Vec<String>> {
        self.many(sql, [arg], |r| r.get(0))
    }

    fn max_num(&self, table: &str) -> Result<i64> {
        Ok(self.c.query_row(&format!("SELECT COALESCE(MAX(num), 0) FROM {table}"), [], |r| r.get(0))?)
    }

    fn flake_hits(&self, num: i64) -> Result<Vec<FlakeHit>> {
        self.many(
            "SELECT run_ref, sha, at, provenance, recorded_by FROM flake_hit WHERE flake_num = ? ORDER BY at",
            [num],
            flake_hit_row,
        )
    }

    fn set_run_domains(&self, run_id: &str, domains: &[String]) -> Result<()> {
        self.c.execute("DELETE FROM run_domain WHERE run_id = ?", [run_id])?;
        for d in domains {
            self.c.execute("INSERT OR IGNORE INTO run_domain (run_id, domain) VALUES (?, ?)", [run_id, d])?;
        }
        Ok(())
    }
}

/// Whether mail is held under a name range, read through `mailbox_name`.
const MAIL_HELD_UNDER: &str = "SELECT EXISTS (SELECT 1 FROM mailbox WHERE name >= ?1 AND name < ?2)";
/// Drops a name range's mail held before a time, found through `mailbox_name`.
const DROP_MAIL_BEFORE: &str = "DELETE FROM mailbox WHERE name >= ?1 AND name < ?2 AND held_at < ?3";

/// The names starting with `prefix`, as a range an index can search: [prefix, prefix with its last character + 1).
fn name_range(prefix: &str) -> (String, String) {
    let mut end: Vec<char> = prefix.chars().collect();
    if let Some(last) = end.pop() {
        end.push(char::from_u32(last as u32 + 1).unwrap_or(char::MAX));
    }
    (prefix.to_string(), end.into_iter().collect())
}

impl Reader for SqliteTx<'_> {
    fn meta(&self, key: &str) -> Result<Option<String>> {
        self.one("SELECT value FROM meta WHERE key = ?", [key], |r| r.get(0))
    }

    fn meta_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        self.many("SELECT key, value FROM meta WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key", [prefix], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
    }

    fn actor(&self, id: &str) -> Result<Option<Actor>> {
        self.one(&format!("SELECT {ACTOR_COLS} FROM actor WHERE id = ?"), [id], actor_row)
    }

    fn actor_by_gh(&self, login: &str) -> Result<Option<Actor>> {
        self.one(&format!("SELECT {ACTOR_COLS} FROM actor WHERE gh_login = ? COLLATE NOCASE"), [login], actor_row)
    }

    fn actor_by_linear(&self, linear_id: &str) -> Result<Option<Actor>> {
        self.one(&format!("SELECT {ACTOR_COLS} FROM actor WHERE linear_id = ?"), [linear_id], actor_row)
    }

    fn actors(&self) -> Result<Vec<Actor>> {
        self.many(&format!("SELECT {ACTOR_COLS} FROM actor ORDER BY id"), [], actor_row)
    }

    fn work(&self, id: &str) -> Result<Option<Work>> {
        self.memo(
            || format!("work {id}"),
            || {
                let Some(id) = super::label::resolve(self.c, id)? else { return Ok(None) };
                self.one(&format!("SELECT {WORK_COLS} FROM work WHERE id = ?"), [id], work_row)
            },
        )
    }

    fn resolve_work_id(&self, id: &str) -> Result<Option<String>> {
        super::label::resolve(self.c, id)
    }

    fn work_labels(&self) -> Result<Vec<WorkLabel>> {
        super::label::all(self.c)
    }

    fn earlier_labels(&self, work_id: &str) -> Result<Vec<String>> {
        let work_id = &self.item(work_id)?;
        super::label::earlier(self.c, work_id)
    }

    fn item_keys(&self) -> Result<Vec<String>> {
        self.many(super::label::ITEM_KEYS, [], |r| r.get(0))
    }

    fn max_item_number(&self, key: &str) -> Result<u64> {
        super::label::max_number(self.c, key)
    }

    fn number_holder(&self, key: &str, n: i64) -> Result<Option<String>> {
        super::label::number_holder(self.c, key, n)
    }

    fn work_by_ext(&self, source: ExtSource, ext_ref: &str) -> Result<Option<Work>> {
        self.one(
            &format!("SELECT {WORK_COLS} FROM work WHERE ext_source = ? AND ext_ref = ?"),
            params![source, ext_ref],
            work_row,
        )
    }

    fn works(&self, q: &WorkQuery) -> Result<Vec<Work>> {
        self.memo(
            || format!("works {q:?}"),
            || {
                let mut f = Filter::default();
                let states: Vec<&str> = q.states.iter().map(|s| s.as_str()).collect();
                f.any_of("state", &states);
                let horizons: Vec<&str> = q.horizons.iter().map(|h| h.as_str()).collect();
                f.any_of("horizon", &horizons);
                f.eq("repo", q.repo.as_deref());
                let parent = self.item_of(q.parent_id.as_deref())?;
                f.eq("parent_id", parent.as_deref());
                f.eq("accountable_id", q.accountable_id.as_deref());
                if let Some(area) = &q.area {
                    f.raw(
                        "EXISTS (SELECT 1 FROM json_each(work.areas) WHERE value = ?)",
                        [SqlValue::Text(area.clone())],
                    );
                }
                let ids: Vec<&str> = q.ids.iter().map(String::as_str).collect();
                f.any_of("id", &ids);
                if let Some(t) = q.done_since {
                    f.raw("(state != 'done' OR state_since >= ?)", [SqlValue::Text(t.to_string())]);
                }
                let cols =
                    if q.with_body { WORK_COLS.to_string() } else { WORK_COLS.replacen("body_md", "'' AS body_md", 1) };
                // Local items by number, then team outcomes (negated hub numbers) by theirs.
                let sql = format!("SELECT {cols} FROM work{} ORDER BY num <= 0, abs(num){}", f.sql(), limit(q.limit));
                self.many(&sql, params_from_iter(f.args), work_row)
            },
        )
    }

    fn max_work_num(&self) -> Result<i64> {
        // A team outcome is kept under its hub number negated; local numbering counts local items only.
        Ok(self.c.query_row("SELECT COALESCE(MAX(num), 0) FROM work WHERE num > 0", [], |r| r.get(0))?)
    }

    fn deps(&self, work_id: &str) -> Result<Vec<String>> {
        let work_id = &self.item(work_id)?;
        self.strings("SELECT blocked_by FROM work_dep WHERE work_id = ? ORDER BY blocked_by", work_id)
    }

    fn dependents(&self, work_id: &str) -> Result<Vec<String>> {
        let work_id = &self.item(work_id)?;
        self.strings("SELECT work_id FROM work_dep WHERE blocked_by = ? ORDER BY work_id", work_id)
    }

    fn work_domains(&self, work_id: &str) -> Result<Vec<String>> {
        let work_id = &self.item(work_id)?;
        self.strings("SELECT domain FROM work_domain WHERE work_id = ? ORDER BY domain", work_id)
    }

    fn proofs(&self, work_id: &str) -> Result<Vec<Proof>> {
        let work_id = &self.item(work_id)?;
        self.memo(
            || format!("proofs {work_id}"),
            || {
                self.many("SELECT n, text, evidence_id FROM proof WHERE work_id = ? ORDER BY n", [work_id], |r| {
                    Ok(Proof { n: r.get(0)?, text: r.get(1)?, evidence_id: r.get(2)? })
                })
            },
        )
    }

    fn comments(&self, work_id: &str) -> Result<Vec<Comment>> {
        let work_id = &self.item(work_id)?;
        self.many(
            &format!(
                "SELECT {COMMENT_COLS} FROM comment WHERE work_id = ? AND deleted_at IS NULL ORDER BY created_at, id"
            ),
            [work_id],
            comment_row,
        )
    }

    fn comment(&self, id: &str) -> Result<Option<Comment>> {
        self.one(&format!("SELECT {COMMENT_COLS} FROM comment WHERE id = ?"), [id], comment_row)
    }

    fn thread_parents(&self) -> Result<Vec<String>> {
        self.many("SELECT DISTINCT parent FROM gh_thread ORDER BY parent", [], |r| r.get(0))
    }

    fn pending_mirrors(&self) -> Result<Vec<Comment>> {
        self.many(
            &format!(
                "SELECT {COMMENT_COLS} FROM comment WHERE mirror_state = 'pending' AND deleted_at IS NULL \
                 ORDER BY created_at, id"
            ),
            [],
            comment_row,
        )
    }

    fn thread(&self, work_id: &str) -> Result<Vec<GhThread>> {
        let work_id = &self.item(work_id)?;
        self.many(
            &format!("SELECT {THREAD_COLS} FROM gh_thread WHERE work_id = ? ORDER BY created_at, id"),
            [work_id],
            thread_row,
        )
    }

    fn session(&self, id: &str) -> Result<Option<Session>> {
        self.memo(
            || format!("session {id}"),
            || self.one(&format!("SELECT {SESSION_COLS} FROM session WHERE id = ?"), [id], session_row),
        )
    }

    fn sessions_since(&self, since: Ts) -> Result<Vec<Session>> {
        self.many(
            &format!(
                "SELECT {SESSION_COLS} FROM session WHERE ended_at IS NULL OR last_seen_at >= ? \
                 ORDER BY last_seen_at DESC, id"
            ),
            [since],
            session_row,
        )
    }

    fn live_sessions(&self) -> Result<Vec<Session>> {
        self.many(
            &format!("SELECT {SESSION_COLS} FROM session WHERE ended_at IS NULL ORDER BY last_seen_at DESC, id"),
            [],
            session_row,
        )
    }

    fn run(&self, id: &str) -> Result<Option<Run>> {
        self.memo(
            || format!("run {id}"),
            || self.one(&format!("SELECT {RUN_COLS} FROM run WHERE id = ?"), [id], run_row),
        )
    }

    fn run_by_agent(&self, agent_id: &str) -> Result<Option<Run>> {
        self.one(&format!("SELECT {RUN_COLS} FROM run WHERE agent_id = ?"), [agent_id], run_row)
    }

    fn runs(&self, q: &RunQuery) -> Result<Vec<Run>> {
        let q = &RunQuery { work_id: self.item_of(q.work_id.as_deref())?, ..q.clone() };
        self.memo(
            || format!("runs {q:?}"),
            || {
                let mut f = Filter::default();
                f.eq("work_id", q.work_id.as_deref());
                f.eq("session_id", q.session_id.as_deref());
                f.eq("parent_run_id", q.parent_run_id.as_deref());
                f.eq("kind", q.kind.map(|k| k.as_str()));
                let states: Vec<&str> = q.states.iter().map(|s| s.as_str()).collect();
                f.any_of("exec_state", &states);
                if let Some(t) = q.started_after {
                    f.raw("started_at >= ?", [SqlValue::Text(t.to_string())]);
                }
                if let Some(t) = q.seen_before {
                    f.raw("last_seen_at < ?", [SqlValue::Text(t.to_string())]);
                }
                if let Some(t) = q.seen_after {
                    f.raw("last_seen_at >= ?", [SqlValue::Text(t.to_string())]);
                }
                if let Some(d) = &q.domain {
                    f.raw(
                        "EXISTS (SELECT 1 FROM run_domain d WHERE d.run_id = run.id AND d.domain = ?)",
                        [SqlValue::Text(d.clone())],
                    );
                }
                let order = if q.newest_first { "started_at DESC, id DESC" } else { "started_at, id" };
                let sql = format!("SELECT {RUN_COLS} FROM run{} ORDER BY {order}{}", f.sql(), limit(q.limit));
                self.many(&sql, params_from_iter(f.args), run_row)
            },
        )
    }

    fn decision(&self, id: &str) -> Result<Option<Decision>> {
        self.one(&format!("SELECT {DECISION_COLS} FROM decision WHERE id = ?"), [id], decision_row)
    }

    fn decisions(&self, q: &DecisionQuery) -> Result<Vec<Decision>> {
        let q = &DecisionQuery { work_id: self.item_of(q.work_id.as_deref())?, ..q.clone() };
        self.memo(
            || format!("decisions {q:?}"),
            || {
                let mut f = Filter::default();
                let states: Vec<&str> = q.states.iter().map(|s| s.as_str()).collect();
                f.any_of("state", &states);
                f.eq("work_id", q.work_id.as_deref());
                f.eq("run_id", q.run_id.as_deref());
                f.eq("gate_for", q.gate_for.map(|g| g.as_str()));
                f.eq("asked_by_session", q.asked_by_session.as_deref());
                if q.gates_only {
                    f.raw("gate_for IS NOT NULL", []);
                }
                let kinds: Vec<&str> = q.kinds.iter().map(|k| k.as_str()).collect();
                f.any_of("kind", &kinds);
                if let Some(t) = q.answered_since {
                    f.raw("answered_at >= ?", [SqlValue::Text(t.to_string())]);
                }
                if let Some(url) = &q.unblocks_pr {
                    f.raw("instr(unblocks, ?) > 0", [SqlValue::Text(format!("({url})"))]);
                }
                let sql = format!("SELECT {DECISION_COLS} FROM decision{} ORDER BY num", f.sql());
                self.many(&sql, params_from_iter(f.args), decision_row)
            },
        )
    }

    fn max_decision_num(&self) -> Result<i64> {
        self.max_num("decision")
    }

    fn evidence(&self, work_id: &str) -> Result<Vec<Evidence>> {
        let work_id = &self.item(work_id)?;
        self.memo(|| format!("evidence {work_id}"), || {
            self.many(
                &format!("SELECT {EVIDENCE_COLS} FROM evidence WHERE work_id = ? AND superseded_by IS NULL ORDER BY created_at, id"),
                [work_id],
                evidence_row,
            )
        })
    }

    fn evidence_of_kind(&self, kind: EvidenceKind) -> Result<Vec<Evidence>> {
        self.many(
            &format!(
                "SELECT {EVIDENCE_COLS} FROM evidence WHERE kind = ? AND superseded_by IS NULL ORDER BY created_at, id"
            ),
            [kind.as_str()],
            evidence_row,
        )
    }

    fn evidence_item(&self, id: &str) -> Result<Option<Evidence>> {
        self.one(&format!("SELECT {EVIDENCE_COLS} FROM evidence WHERE id = ?"), [id], evidence_row)
    }

    fn pr(&self, url: &str) -> Result<Option<Pr>> {
        self.one(&format!("SELECT {PR_SELECT} FROM pr WHERE url = ?"), [url], pr_row)
    }

    fn prs(&self, q: &PrQuery) -> Result<Vec<Pr>> {
        let q = &PrQuery { work_id: self.item_of(q.work_id.as_deref())?, ..q.clone() };
        self.memo(
            || format!("prs {q:?}"),
            || {
                let mut f = Filter::default();
                let states: Vec<&str> = q.states.iter().map(|s| s.as_str()).collect();
                f.any_of("state", &states);
                if let Some(w) = &q.work_id {
                    f.raw(
                        "(work_id = ? OR url IN (SELECT pr_url FROM pr_link WHERE work_id = ?))",
                        [SqlValue::Text(w.clone()), SqlValue::Text(w.clone())],
                    );
                }
                f.eq("author_id", q.author_id.as_deref());
                f.eq("awaiting", q.awaiting.map(|a| a.as_str()));
                f.eq("branch", q.branch.as_deref());
                let sql = format!("SELECT {PR_SELECT} FROM pr{} ORDER BY repo, number", f.sql());
                self.many(&sql, params_from_iter(f.args), pr_row)
            },
        )
    }

    fn pr_marks(&self) -> Result<Vec<PrMark>> {
        let mut stmt = self.c.prepare_cached(
            "SELECT url, repo, state, head_sha, base, ci, opened_at, synced_at, \
             json_extract(detail, '$.updated_at'), json_extract(detail, '$.mergeable'), json_extract(detail, '$.read_at'), \
             (SELECT NULLIF(MAX(MAX(COALESCE(json_extract(c.value, '$.started_at'), ''), \
                                    COALESCE(json_extract(c.value, '$.completed_at'), ''))), '') \
              FROM json_each(pr.checks) c) \
             FROM pr",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PrMark {
                url: r.get(0)?,
                repo: r.get(1)?,
                state: r.get(2)?,
                head_sha: r.get(3)?,
                base: r.get(4)?,
                ci: r.get(5)?,
                opened_at: r.get(6)?,
                synced_at: r.get(7)?,
                updated_at: r.get(8)?,
                mergeable: r.get(9)?,
                read_at: r.get(10)?,
                checks_at: r.get(11)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    fn prs_synced_at(&self) -> Result<Option<Ts>> {
        Ok(self.c.query_row("SELECT MAX(synced_at) FROM pr", [], |r| r.get(0))?)
    }

    fn release(&self, id: &str) -> Result<Option<Release>> {
        self.one(&format!("SELECT {RELEASE_COLS} FROM release WHERE id = ?"), [id], release_row)
    }

    fn releases(&self) -> Result<Vec<Release>> {
        self.many(
            &format!("SELECT {RELEASE_COLS} FROM release WHERE merged_into IS NULL ORDER BY num"),
            [],
            release_row,
        )
    }

    fn max_release_num(&self) -> Result<i64> {
        self.max_num("release")
    }

    fn mistake(&self, id: &str) -> Result<Option<Mistake>> {
        self.one(&format!("SELECT {MISTAKE_COLS} FROM mistake WHERE id = ?"), [id], mistake_row)
    }

    fn mistakes(&self, q: &MistakeQuery) -> Result<Vec<Mistake>> {
        let mut f = Filter::default();
        let kinds: Vec<&str> = q.kinds.iter().map(|k| k.as_str()).collect();
        f.any_of("kind", &kinds);
        let provenances: Vec<&str> = q.provenances.iter().map(|p| p.as_str()).collect();
        f.any_of("provenance", &provenances);
        f.eq("repo", q.repo.as_deref());
        f.eq("detected_by", q.detected_by.map(|d| d.as_str()));
        if let Some(since) = q.since {
            f.raw("at >= ?", [SqlValue::Text(since.to_string())]);
        }
        let sql = format!("SELECT {MISTAKE_COLS} FROM mistake{} ORDER BY at DESC, num DESC{}", f.sql(), limit(q.limit));
        self.many(&sql, params_from_iter(f.args), mistake_row)
    }

    fn max_mistake_num(&self) -> Result<i64> {
        self.max_num("mistake")
    }

    fn mistake_notes(&self, id: &str) -> Result<Vec<MistakeNote>> {
        self.many(
            "SELECT n, provenance, actor_id, at, text FROM mistake_note WHERE mistake_id = ? ORDER BY n",
            [id],
            mistake_note_row,
        )
    }

    fn has_mistake_dedupe(&self, key: &str) -> Result<bool> {
        Ok(self.c.query_row("SELECT count(*) FROM mistake WHERE dedupe = ?", [key], |r| r.get::<_, i64>(0))? > 0)
    }

    fn mistake_by_dedupe(&self, key: &str) -> Result<Option<Mistake>> {
        self.one(&format!("SELECT {MISTAKE_COLS} FROM mistake WHERE dedupe = ?"), [key], mistake_row)
    }

    fn class_members(&self, class_id: &str) -> Result<Vec<Mistake>> {
        self.many(
            &format!("SELECT {MISTAKE_COLS} FROM mistake WHERE class_id = ? ORDER BY at DESC, num DESC"),
            [class_id],
            mistake_row,
        )
    }

    fn mistake_class(&self, id: &str) -> Result<Option<MistakeClass>> {
        self.one(&format!("SELECT {CLASS_COLS} FROM mistake_class WHERE id = ?"), [id], class_row)
    }

    fn mistake_class_by_rule(&self, rule: &str) -> Result<Option<MistakeClass>> {
        self.one(&format!("SELECT {CLASS_COLS} FROM mistake_class WHERE rule = ?"), [rule], class_row)
    }

    fn mistake_classes(&self) -> Result<Vec<MistakeClass>> {
        self.many(&format!("SELECT {CLASS_COLS} FROM mistake_class ORDER BY num"), [], class_row)
    }

    fn max_class_num(&self) -> Result<i64> {
        self.max_num("mistake_class")
    }

    fn finding(&self, id: &str) -> Result<Option<Finding>> {
        self.one(&format!("SELECT {FINDING_COLS} FROM finding WHERE id = ?"), [id], finding_row)
    }

    fn findings(&self, pr_url: Option<&str>) -> Result<Vec<Finding>> {
        match pr_url {
            Some(u) => self.many(
                &format!("SELECT {FINDING_COLS} FROM finding WHERE pr_url = ? ORDER BY num"),
                [u],
                finding_row,
            ),
            None => self.many(&format!("SELECT {FINDING_COLS} FROM finding ORDER BY num"), [], finding_row),
        }
    }

    fn max_finding_num(&self) -> Result<i64> {
        self.max_num("finding")
    }

    fn flake(&self, id: &str) -> Result<Option<Flake>> {
        let Some(num) = flake_num(id) else { return Ok(None) };
        let mut f = self.one(
            "SELECT num, repo, test, status, fix_ref, work_id, created_at, quarantine_ref FROM flake WHERE num = ?",
            [num],
            flake_row,
        )?;
        if let Some(f) = &mut f {
            f.hits = self.flake_hits(num)?;
        }
        Ok(f)
    }

    fn flake_by_test(&self, repo: &str, test: &str) -> Result<Option<Flake>> {
        let num: Option<i64> = self
            .c
            .query_row("SELECT num FROM flake WHERE repo = ? AND test = ?", [repo, test], |r| r.get(0))
            .optional()?;
        match num {
            Some(n) => self.flake(&format!("FL-{n}")),
            None => Ok(None),
        }
    }

    fn flakes(&self) -> Result<Vec<Flake>> {
        let mut out = self.many(
            "SELECT num, repo, test, status, fix_ref, work_id, created_at, quarantine_ref FROM flake ORDER BY num",
            [],
            flake_row,
        )?;
        for f in &mut out {
            f.hits = self.flake_hits(flake_num(&f.id).unwrap_or(0))?;
        }
        Ok(out)
    }

    fn lock(&self, domain: &str) -> Result<Option<Lock>> {
        self.one(&format!("SELECT {LOCK_COLS} FROM lock WHERE domain = ?"), [domain], lock_row)
    }

    fn locks(&self) -> Result<Vec<Lock>> {
        self.many(&format!("SELECT {LOCK_COLS} FROM lock ORDER BY domain"), [], lock_row)
    }

    fn latest_usage(&self, window: &str) -> Result<Option<UsageSample>> {
        // usage_sample_window (window, ts).
        self.one(
            &format!("SELECT {USAGE_COLS} FROM usage_sample WHERE window = ? ORDER BY ts DESC LIMIT 1"),
            [window],
            usage_row,
        )
    }

    fn latest_usage_of(&self, window: &str, account: &str) -> Result<Option<UsageSample>> {
        // The primary key (account, window, ts).
        self.one(
            &format!("SELECT {USAGE_COLS} FROM usage_sample WHERE account = ? AND window = ? ORDER BY ts DESC LIMIT 1"),
            [account, window],
            usage_row,
        )
    }

    fn latest_usage_each(&self, window: &str) -> Result<Vec<UsageSample>> {
        // One row per account through the primary key: the accounts are few (one per Claude config dir).
        let accounts: Vec<String> =
            self.many("SELECT DISTINCT account FROM usage_sample ORDER BY account", [], |r| r.get(0))?;
        let mut out = Vec::new();
        for a in accounts.iter().take(USAGE_ACCOUNTS_MAX) {
            out.extend(self.latest_usage_of(window, a)?);
        }
        Ok(out)
    }

    fn usage_since(&self, window: &str, account: Option<&str>, since: Ts) -> Result<Vec<UsageSample>> {
        match account {
            Some(a) => self.many(
                &format!(
                    "SELECT {USAGE_COLS} FROM usage_sample WHERE account = ? AND window = ? AND ts >= ? ORDER BY ts"
                ),
                params![a, window, since],
                usage_row,
            ),
            None => self.many(
                &format!("SELECT {USAGE_COLS} FROM usage_sample WHERE window = ? AND ts >= ? ORDER BY ts"),
                params![window, since],
                usage_row,
            ),
        }
    }

    fn event(&self, seq: i64) -> Result<Option<Event>> {
        Ok(self.raw_event(seq)?.map(|e| self.visible_events(vec![e])).transpose()?.and_then(|mut v| v.pop()))
    }

    fn events(&self, q: &EventQuery) -> Result<Vec<Event>> {
        let q = &EventQuery { work_id: self.item_of(q.work_id.as_deref())?, ..q.clone() };
        self.memo(
            || format!("events {q:?} {}", self.view().is_some()),
            || {
                if self.view().is_none() {
                    return self.raw_events(q);
                }
                // Filtered rows mustn't shorten a limited page (a pager reads a short page as the end): read on by seq
                // until the page is full or the log ends.
                let Some(want) = q.limit else { return self.visible_events(self.raw_events(q)?) };
                let mut out = Vec::new();
                let mut page = q.clone();
                loop {
                    let rows = self.raw_events(&page)?;
                    let n = rows.len();
                    let last = rows.last().map(|e| e.seq);
                    out.extend(self.visible_events(rows)?);
                    match last {
                        Some(seq) if n == want && out.len() < want => {
                            if q.newest_first {
                                page.before_seq = Some(seq);
                            } else {
                                page.after_seq = Some(seq);
                            }
                        }
                        _ => break,
                    }
                }
                out.truncate(want);
                Ok(out)
            },
        )
    }

    fn issue(&self, reference: &str) -> Result<Option<GhIssue>> {
        self.one(&format!("SELECT {ISSUE_COLS} FROM gh_issue WHERE ref = ?"), [reference], issue_row)
    }

    fn issues(&self, q: &IssueQuery) -> Result<Vec<GhIssue>> {
        let q = &IssueQuery { work_id: self.item_of(q.work_id.as_deref())?, ..q.clone() };
        let mut f = Filter::default();
        f.eq("work_id", q.work_id.as_deref());
        f.eq("state", q.state.map(|s| s.as_str()));
        let refs: Vec<&str> = q.refs.iter().map(String::as_str).collect();
        f.any_of("ref", &refs);
        let sql = format!("SELECT {ISSUE_COLS} FROM gh_issue{} ORDER BY updated_at DESC, ref", f.sql());
        self.many(&sql, params_from_iter(f.args), issue_row)
    }

    fn issues_synced_at(&self) -> Result<Option<Ts>> {
        Ok(self.c.query_row("SELECT MAX(synced_at) FROM gh_issue", [], |r| r.get(0))?)
    }

    fn deploy_by_url(&self, url: &str) -> Result<Option<Deploy>> {
        self.one(&format!("SELECT {DEPLOY_COLS} FROM deploy WHERE url = ? LIMIT 1"), [url], deploy_row)
    }

    fn deploys(&self, repo: &str, sha: &str) -> Result<Vec<Deploy>> {
        self.many(
            &format!("SELECT {DEPLOY_COLS} FROM deploy WHERE repo = ? AND sha = ? ORDER BY created_at, id"),
            [repo, sha],
            deploy_row,
        )
    }

    fn commit_tags(&self, repo: &str, sha: &str) -> Result<Option<CommitTags>> {
        self.one("SELECT repo, sha, tags, checked_at FROM commit_tag WHERE repo = ? AND sha = ?", [repo, sha], |r| {
            Ok(CommitTags { repo: r.get(0)?, sha: r.get(1)?, tags: from_json(r, 2)?, checked_at: r.get(3)? })
        })
    }

    fn claim(&self, kind: ClaimKind, target: &str) -> Result<Option<Claim>> {
        self.memo(
            || format!("claim {kind:?} {target}"),
            || {
                self.one(
                    "SELECT kind, target, session_id, how, claimed_at FROM claim WHERE kind = ? AND target = ?",
                    params![kind.as_str(), target],
                    claim_row,
                )
            },
        )
    }

    fn claims(&self, session_id: Option<&str>) -> Result<Vec<Claim>> {
        self.memo(
            || format!("claims {session_id:?}"),
            || {
                let mut f = Filter::default();
                f.eq("session_id", session_id);
                let sql = format!(
                    "SELECT kind, target, session_id, how, claimed_at FROM claim{} ORDER BY claimed_at, kind, target",
                    f.sql()
                );
                self.many(&sql, params_from_iter(f.args), claim_row)
            },
        )
    }

    fn issue_links(&self, work_id: Option<&str>) -> Result<Vec<IssueLink>> {
        let work_id = self.item_of(work_id)?;
        let work_id = work_id.as_deref();
        let mut f = Filter::default();
        f.eq("work_id", work_id);
        let sql =
            format!("SELECT work_id, ref, linked_by, linked_at, written FROM issue_link{} ORDER BY linked_at", f.sql());
        self.many(&sql, params_from_iter(f.args), issue_link_row)
    }

    fn resident(&self, id: &str) -> Result<Option<Resident>> {
        self.one(&format!("SELECT {RESIDENT_COLS} FROM resident WHERE id = ?"), [id], resident_row)
    }

    fn resident_by_agent(&self, agent_id: &str) -> Result<Option<Resident>> {
        self.one(&format!("SELECT {RESIDENT_COLS} FROM resident WHERE agent_id = ?"), [agent_id], resident_row)
    }

    fn resident_by_full_name(&self, full_name: &str) -> Result<Option<Resident>> {
        self.one(&format!("SELECT {RESIDENT_COLS} FROM resident WHERE full_name = ?"), [full_name], resident_row)
    }

    fn residents_named(&self, name: &str) -> Result<Vec<Resident>> {
        self.many(&format!("SELECT {RESIDENT_COLS} FROM resident WHERE name = ? ORDER BY seq"), [name], resident_row)
    }

    fn residents_of_session(&self, session_id: &str) -> Result<Vec<Resident>> {
        self.many(
            &format!("SELECT {RESIDENT_COLS} FROM resident WHERE session_id = ? ORDER BY seq"),
            [session_id],
            resident_row,
        )
    }

    fn residents_newest(&self, limit: usize) -> Result<Vec<Resident>> {
        self.many(
            &format!("SELECT {RESIDENT_COLS} FROM resident ORDER BY seq DESC LIMIT ?"),
            [limit as i64],
            resident_row,
        )
    }

    fn room_desks(&self) -> Result<Vec<RoomDesk>> {
        self.many(
            "SELECT handle, x, z, pinned, pinned_by, pinned_at, placed_at, seen_at FROM room_desks ORDER BY handle",
            [],
            |r| {
                Ok(RoomDesk {
                    handle: r.get(0)?,
                    x: r.get(1)?,
                    z: r.get(2)?,
                    pinned: r.get(3)?,
                    pinned_by: r.get(4)?,
                    pinned_at: r.get(5)?,
                    placed_at: r.get(6)?,
                    seen_at: r.get(7)?,
                })
            },
        )
    }

    fn area_claims(&self, session_id: Option<&str>) -> Result<Vec<AreaClaim>> {
        let mut f = Filter::default();
        f.eq("session_id", session_id);
        let sql = format!("SELECT repo, glob, session_id, claimed_at FROM area_claim{} ORDER BY repo, glob", f.sql());
        self.many(&sql, params_from_iter(f.args), |r| {
            let glob: String = r.get(1)?;
            Ok(AreaClaim {
                repo: r.get(0)?,
                glob: (!glob.is_empty()).then_some(glob),
                session_id: r.get(2)?,
                claimed_at: r.get(3)?,
            })
        })
    }

    fn hold(&self, id: &str) -> Result<Option<Hold>> {
        let Some(num) = hold_num(id) else { return Ok(None) };
        self.one(&format!("SELECT {HOLD_COLS} FROM hold WHERE num = ?"), [num], hold_row)
    }

    fn holds(&self, q: &HoldQuery) -> Result<Vec<Hold>> {
        let mut f = Filter::default();
        let kinds: Vec<&str> = q.kinds.iter().map(|k| k.as_str()).collect();
        f.any_of("kind", &kinds);
        f.eq("session_id", q.session_id.as_deref());
        f.eq("repo", q.repo.as_deref());
        if !q.released {
            f.raw("released_at IS NULL", []);
        }
        let sql = format!("SELECT {HOLD_COLS} FROM hold{} ORDER BY num", f.sql());
        self.many(&sql, params_from_iter(f.args), hold_row)
    }

    fn rules(&self, retired: bool) -> Result<Vec<Rule>> {
        let filter = if retired { "" } else { " WHERE status != 'retired'" };
        self.many(&format!("SELECT {RULE_COLS} FROM rule{filter} ORDER BY num"), [], rule_row)
    }

    fn mailbox(&self, name: &str) -> Result<Vec<i64>> {
        self.many("SELECT seq FROM mailbox WHERE name = ? ORDER BY seq", [name], |r| r.get(0))
    }

    fn mailbox_names(&self) -> Result<Vec<(String, i64)>> {
        self.many("SELECT name, count(*) FROM mailbox GROUP BY name ORDER BY name", [], |r| Ok((r.get(0)?, r.get(1)?)))
    }

    fn mail_held_under(&self, prefix: &str) -> Result<bool> {
        let (from, to) = name_range(prefix);
        Ok(self.c.query_row(MAIL_HELD_UNDER, params![from, to], |r| r.get(0))?)
    }

    fn lock_waits(&self, domain: &str) -> Result<Vec<LockWait>> {
        self.many(
            &format!("SELECT {WAIT_COLS} FROM lock_wait WHERE domain = ? ORDER BY priority DESC, queued_at, pid"),
            [domain],
            wait_row,
        )
    }

    fn run_cache(&self, key: &str) -> Result<Option<CachedRun>> {
        self.one("SELECT key, tree, command, dir, ms, at FROM run_cache WHERE key = ?", [key], |r| {
            Ok(CachedRun {
                key: r.get(0)?,
                tree: r.get(1)?,
                command: r.get(2)?,
                dir: r.get(3)?,
                ms: r.get(4)?,
                at: r.get(5)?,
            })
        })
    }

    fn work_touched(&self) -> Result<std::collections::BTreeMap<String, Ts>> {
        // The `work_activity` rollup, one row per item, instead of a lookup in the log per item.
        let rows = self.many(
            "SELECT a.work_id, a.touched_at FROM work_activity a JOIN work w ON w.id = a.work_id",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Ts>(1)?)),
        )?;
        Ok(rows.into_iter().collect())
    }

    fn newest_at(&self, work_id: &str, kinds: &[&str]) -> Result<Option<Ts>> {
        if kinds.is_empty() {
            return Ok(None);
        }
        let marks = vec!["?"; kinds.len()].join(", ");
        let sql = format!(
            "SELECT ts FROM event WHERE seq = (SELECT max(seq) FROM event WHERE work_id = ? AND type IN ({marks}))"
        );
        let args = std::iter::once(work_id).chain(kinds.iter().copied());
        Ok(self.many(&sql, params_from_iter(args), |r| r.get::<_, Ts>(0))?.pop())
    }

    fn work_fact_seqs(&self) -> Result<std::collections::BTreeMap<String, i64>> {
        let rows = self.many("SELECT work_id, fact_seq FROM work_activity WHERE fact_seq IS NOT NULL", [], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        Ok(rows.into_iter().collect())
    }

    fn work_acted(&self) -> Result<std::collections::BTreeMap<String, (i64, Ts)>> {
        let rows = self.many(
            "SELECT a.work_id, a.acted_seq, a.acted_at FROM work_activity a JOIN work w ON w.id = a.work_id \
             WHERE a.acted_seq IS NOT NULL",
            [],
            |r| Ok((r.get::<_, String>(0)?, (r.get::<_, i64>(1)?, r.get::<_, Ts>(2)?))),
        )?;
        Ok(rows.into_iter().collect())
    }

    fn feed_row(&self, id: &str) -> Result<Option<FeedRow>> {
        let row = self.one(&format!("SELECT {FEED_COLS} FROM feed WHERE id = ?"), [id], feed_row)?;
        Ok(row.map(|r| self.visible_feed(vec![r])).transpose()?.and_then(|mut v| v.pop()))
    }

    fn feed(&self, q: &FeedQuery) -> Result<Vec<FeedRow>> {
        let q = &FeedQuery { work_id: self.item_of(q.work_id.as_deref())?, ..q.clone() };
        self.memo(
            || format!("feed {q:?} {}", self.view().is_some()),
            || {
                if self.view().is_none() {
                    return self.raw_feed(q);
                }
                // As for events: hidden lines mustn't shorten a limited page, or the page looks like the feed's end and
                // `next` is lost. Read on by the (at, id) cursor until the page is full or the feed ends.
                let Some(want) = q.limit else { return self.visible_feed(self.raw_feed(q)?) };
                let mut out = Vec::new();
                let mut page = q.clone();
                loop {
                    let rows = self.raw_feed(&page)?;
                    let n = rows.len();
                    let last = rows.last().map(|r| (r.at, r.id.clone()));
                    out.extend(self.visible_feed(rows)?);
                    match last {
                        Some(cursor) if n == want && out.len() < want => page.before = Some(cursor),
                        _ => break,
                    }
                }
                out.truncate(want);
                Ok(out)
            },
        )
    }

    fn has_dedupe(&self, key: &str) -> Result<bool> {
        Ok(self.one("SELECT 1 FROM event WHERE dedupe = ?", [key], |_| Ok(()))?.is_some())
    }

    fn last_seq(&self) -> Result<i64> {
        Ok(self.c.query_row("SELECT COALESCE(MAX(seq), 0) FROM event", [], |r| r.get(0))?)
    }

    fn data_mark(&self) -> Result<(i64, i64)> {
        let others: i64 = self.c.pragma_query_value(None, "data_version", |r| r.get(0))?;
        let own: i64 = self.c.query_row("SELECT total_changes()", [], |r| r.get(0))?;
        Ok((others, own))
    }

    fn event_kinds(&self, after_seq: i64, limit: usize) -> Result<Vec<(i64, String)>> {
        self.many(
            "SELECT seq, type FROM event WHERE seq > ? ORDER BY seq LIMIT ?",
            params![after_seq, limit as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    fn run_activity(&self, run_ids: &[String]) -> Result<Vec<RunActivity>> {
        let mut out = Vec::new();
        for id in run_ids {
            out.extend(self.one(
                "SELECT run_id, last_seq, last_at, action_at, doing_kind, doing_subject FROM run_activity \
                 WHERE run_id = ?",
                [id],
                |r| {
                    Ok(RunActivity {
                        run_id: r.get(0)?,
                        last_seq: r.get(1)?,
                        last_at: r.get(2)?,
                        action_at: r.get(3)?,
                        doing_kind: r.get(4)?,
                        doing_subject: r.get(5)?,
                    })
                },
            )?);
        }
        Ok(out)
    }

    fn inbox_counts(&self, session_id: &str) -> Result<Vec<(String, bool, i64)>> {
        self.many(
            "SELECT to_agent, from_self, n FROM inbox_count WHERE session_id = ? ORDER BY to_agent, from_self",
            [session_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }

    fn activity_days(&self, scope: &str, key: Option<&str>, since: &str) -> Result<Vec<ActivityDay>> {
        fn row(r: &Row) -> rusqlite::Result<ActivityDay> {
            Ok(ActivityDay {
                day: r.get(0)?,
                key: r.get(1)?,
                events: r.get(2)?,
                tools: r.get(3)?,
                tool_fails: r.get(4)?,
                tests: r.get(5)?,
                test_fails: r.get(6)?,
                commits: r.get(7)?,
                messages: r.get(8)?,
            })
        }
        let cols = "day, key, events, tools, tool_fails, tests, test_fails, commits, messages";
        match key {
            Some(k) => self.many(
                &format!("SELECT {cols} FROM activity_day WHERE scope = ? AND key = ? AND day >= ? ORDER BY day"),
                params![scope, k, since],
                row,
            ),
            None => self.many(
                &format!("SELECT {cols} FROM activity_day WHERE scope = ? AND day >= ? ORDER BY day, key"),
                params![scope, since],
                row,
            ),
        }
    }

    fn stage_facts(&self, since: Option<Ts>) -> Result<Vec<StageFact>> {
        fn row(r: &Row) -> rusqlite::Result<StageFact> {
            Ok(StageFact {
                work_id: r.get(0)?,
                stage: r.get(1)?,
                first_at: r.get(2)?,
                last_at: r.get(3)?,
                times: r.get(4)?,
            })
        }
        let cols = "work_id, stage, first_at, last_at, times";
        match since {
            Some(t) => self.many(
                &format!("SELECT {cols} FROM stage_fact WHERE first_at >= ?1 OR last_at >= ?1 ORDER BY first_at"),
                [t],
                row,
            ),
            None => self.many(&format!("SELECT {cols} FROM stage_fact ORDER BY first_at"), [], row),
        }
    }

    fn search_events(&self, words: &str, kinds: &[String], work: Option<&str>, limit: usize) -> Result<Vec<i64>> {
        let work = self.item_of(work)?;
        let work = work.as_deref();
        let Some(q) = crate::domain::rollup::match_query(words) else { return Ok(Vec::new()) };
        let kinds_json = serde_json::to_string(kinds).unwrap_or_else(|_| "[]".into());
        self.many(
            "SELECT f.rowid FROM event_fts f WHERE event_fts MATCH ?1 AND (?2 = '[]' OR EXISTS (SELECT 1 FROM event e \
             WHERE e.seq = f.rowid AND e.type IN (SELECT value FROM json_each(?2)))) AND (?4 IS NULL OR EXISTS \
             (SELECT 1 FROM event w WHERE w.seq = f.rowid AND w.work_id = ?4)) ORDER BY f.rowid DESC LIMIT ?3",
            params![q, kinds_json, limit as i64, work],
            |r| r.get(0),
        )
    }

    fn run_durations(&self, kind: RunKind, state: ExecState, since: Ts) -> Result<Vec<u64>> {
        self.many(
            "SELECT started_at, ended_at FROM run WHERE exec_state = ? AND kind = ? AND started_at >= ? \
             AND ended_at IS NOT NULL",
            params![state, kind, since],
            |r| Ok(r.get::<_, Ts>(1)?.secs_since(r.get::<_, Ts>(0)?).max(0) as u64),
        )
    }

    fn stage_changes(&self, work_id: Option<&str>) -> Result<Vec<(String, Ts, String, String)>> {
        let work_id = self.item_of(work_id)?;
        let work_id = work_id.as_deref();
        let row = |r: &Row| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
        match work_id {
            Some(w) => self.many(
                "SELECT work_id, at, from_stage, to_stage FROM stage_change WHERE work_id = ? ORDER BY seq",
                [w],
                row,
            ),
            None => self.many("SELECT work_id, at, from_stage, to_stage FROM stage_change ORDER BY seq", [], row),
        }
    }
}

/// A savepoint's name goes into SQL as is: letters, digits and `_` only.
fn savepoint_name(name: &str) -> Result<&str> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(Error::internal(format!("{name:?} is no savepoint name")));
    }
    Ok(name)
}

impl Tx for SqliteTx<'_> {
    fn set_filtered(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.filtered, on)
    }

    fn savepoint(&mut self, name: &str) -> Result<()> {
        self.c.execute_batch(&format!("SAVEPOINT {}", savepoint_name(name)?))?;
        Ok(())
    }

    fn rollback_to(&mut self, name: &str) -> Result<()> {
        self.c.execute_batch(&format!("ROLLBACK TO SAVEPOINT {}", savepoint_name(name)?))?;
        Ok(())
    }

    fn release_savepoint(&mut self, name: &str) -> Result<()> {
        self.c.execute_batch(&format!("RELEASE SAVEPOINT {}", savepoint_name(name)?))?;
        Ok(())
    }

    fn set_meta(&mut self, key: &str, value: &str) -> Result<()> {
        self.c.execute(
            "INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    fn delete_meta(&mut self, key: &str) -> Result<()> {
        self.c.execute("DELETE FROM meta WHERE key = ?", [key])?;
        Ok(())
    }

    fn insert_event(&mut self, ev: &NewEvent, id: &str, ts: Ts) -> Result<Option<Event>> {
        let ev = &NewEvent { work_id: self.item_of(ev.work_id.as_deref())?, ..ev.clone() };
        let n = self.c.execute(
            "INSERT INTO event (id, ts, type, actor_id, session_id, run_id, work_id, decision_id, subject, outcome, \
             data, source, notify, to_session, dedupe) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT (dedupe) DO NOTHING",
            params![
                id,
                ts,
                ev.kind,
                ev.actor_id,
                ev.session_id,
                ev.run_id,
                ev.work_id,
                ev.decision_id,
                ev.subject,
                ev.outcome,
                json_text(&ev.data),
                ev.source,
                ev.notify,
                ev.to_session,
                ev.dedupe
            ],
        )?;
        if n == 0 {
            return Ok(None);
        }
        let event = self.raw_event(self.c.last_insert_rowid())?;
        if let Some(e) = &event {
            super::rollup::apply(self.c, e)?;
        }
        Ok(event)
    }

    fn set_delivered_to(&mut self, seqs: &[i64], session_id: &str, agent: Option<&str>, at: Ts) -> Result<Vec<i64>> {
        let mut done = Vec::new();
        for &seq in seqs {
            let waiting = self.raw_event(seq)?.as_ref().and_then(crate::domain::rollup::inbox_key);
            let n = self.c.execute(
                "UPDATE event SET delivered_at = ?, data = CASE WHEN type = 'msg.received' \
                 THEN json_set(data, '$.delivered_to', ?) ELSE data END \
                 WHERE seq = ? AND notify = 1 AND to_session = ? AND delivered_at IS NULL",
                params![at, agent, seq, session_id],
            )?;
            if n > 0 {
                done.push(seq);
                if let Some(key) = waiting {
                    super::rollup::inbox(self.c, &key, -1)?;
                }
            }
        }
        Ok(done)
    }

    fn set_inbox_target(&mut self, seq: i64, session_id: &str) -> Result<()> {
        let before = self.raw_event(seq)?.as_ref().and_then(crate::domain::rollup::inbox_key);
        self.c.execute("UPDATE event SET to_session = ? WHERE seq = ? AND notify = 1", params![session_id, seq])?;
        let after = self.raw_event(seq)?.as_ref().and_then(crate::domain::rollup::inbox_key);
        if before != after {
            if let Some(k) = before {
                super::rollup::inbox(self.c, &k, -1)?;
            }
            if let Some(k) = after {
                super::rollup::inbox(self.c, &k, 1)?;
            }
        }
        Ok(())
    }

    fn merge_actor(&mut self, from: &str, into: &str) -> Result<()> {
        self.c.execute("UPDATE pr SET author_id = ?2 WHERE author_id = ?1", params![from, into])?;
        self.c.execute("UPDATE work SET accountable_id = ?2 WHERE accountable_id = ?1", params![from, into])?;
        self.c.execute("DELETE FROM actor WHERE id = ?", [from])?;
        Ok(())
    }

    fn upsert_actor(&mut self, a: &Actor) -> Result<()> {
        self.c.execute(
            &format!(
                "INSERT INTO actor ({ACTOR_COLS}) VALUES (?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET \
                 kind = excluded.kind, name = excluded.name, gh_login = excluded.gh_login, \
                 linear_id = excluded.linear_id, is_self = excluded.is_self"
            ),
            params![a.id, a.kind, a.name, a.gh_login, a.linear_id, a.is_self],
        )?;
        Ok(())
    }

    fn insert_work(&mut self, w: &Work, num: i64) -> Result<()> {
        self.c.execute(
            "INSERT INTO work (id, num, title, body_md, type, repo, areas, priority, risk, parent_id, accountable_id, \
             created_by, created_at, ext_source, ext_ref, state, state_since, overridden, block_note, blocked, \
             blocked_reasons, exec_summary, released_in, horizon, plan_rank, stage, stage_since, stage_cause) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                w.id,
                num,
                w.title,
                w.body_md,
                w.kind,
                w.repo,
                json_text(&w.areas),
                w.priority,
                w.risk,
                w.parent_id,
                w.accountable_id,
                w.created_by,
                w.created_at,
                w.ext_source,
                w.ext_ref,
                w.state,
                w.state_since,
                w.overridden,
                w.block_note,
                w.blocked,
                json_text(&w.blocked_reasons),
                json_text(&w.exec_summary),
                w.released_in,
                w.horizon,
                w.plan_rank,
                w.stage,
                w.stage_since,
                w.stage_cause.as_ref().map(json_text)
            ],
        )?;
        Ok(())
    }

    fn relabel_work(&mut self, work_id: &str, label: &str, n: i64, at: Ts) -> Result<()> {
        super::label::relabel(self.c, work_id, label, n, at)
    }

    fn update_work(&mut self, w: &Work) -> Result<()> {
        self.c.execute(
            "UPDATE work SET title = ?, body_md = ?, type = ?, repo = ?, areas = ?, priority = ?, risk = ?, \
             parent_id = ?, accountable_id = ?, ext_source = ?, ext_ref = ?, state = ?, state_since = ?, \
             overridden = ?, block_note = ?, blocked = ?, blocked_reasons = ?, exec_summary = ?, released_in = ?, \
             horizon = ?, plan_rank = ?, stage = ?, stage_since = ?, stage_cause = ? WHERE id = ?",
            params![
                w.title,
                w.body_md,
                w.kind,
                w.repo,
                json_text(&w.areas),
                w.priority,
                w.risk,
                w.parent_id,
                w.accountable_id,
                w.ext_source,
                w.ext_ref,
                w.state,
                w.state_since,
                w.overridden,
                w.block_note,
                w.blocked,
                json_text(&w.blocked_reasons),
                json_text(&w.exec_summary),
                w.released_in,
                w.horizon,
                w.plan_rank,
                w.stage,
                w.stage_since,
                w.stage_cause.as_ref().map(json_text),
                w.id
            ],
        )?;
        Ok(())
    }

    fn set_deps(&mut self, work_id: &str, blocked_by: &[String]) -> Result<()> {
        let (work_id, blocked_by) = (&self.item(work_id)?, &self.items(blocked_by)?);
        self.c.execute("DELETE FROM work_dep WHERE work_id = ?", [work_id])?;
        for b in blocked_by {
            self.c.execute("INSERT OR IGNORE INTO work_dep (work_id, blocked_by) VALUES (?, ?)", [work_id, b])?;
        }
        Ok(())
    }

    fn set_work_domains(&mut self, work_id: &str, domains: &[String]) -> Result<()> {
        let work_id = &self.item(work_id)?;
        self.c.execute("DELETE FROM work_domain WHERE work_id = ?", [work_id])?;
        for d in domains {
            self.c.execute("INSERT OR IGNORE INTO work_domain (work_id, domain) VALUES (?, ?)", [work_id, d])?;
        }
        Ok(())
    }

    fn add_proof(&mut self, work_id: &str, text: &str) -> Result<u32> {
        let work_id = &self.item(work_id)?;
        let n: u32 =
            self.c.query_row("SELECT COALESCE(MAX(n), 0) + 1 FROM proof WHERE work_id = ?", [work_id], |r| r.get(0))?;
        self.c.execute("INSERT INTO proof (work_id, n, text) VALUES (?, ?, ?)", params![work_id, n, text])?;
        Ok(n)
    }

    fn set_proof_evidence(&mut self, work_id: &str, n: u32, evidence_id: Option<&str>) -> Result<()> {
        let work_id = &self.item(work_id)?;
        self.c.execute(
            "UPDATE proof SET evidence_id = ? WHERE work_id = ? AND n = ?",
            params![evidence_id, work_id, n],
        )?;
        Ok(())
    }

    fn insert_comment(&mut self, c: &Comment) -> Result<()> {
        let c = &Comment { work_id: self.item(&c.work_id)?, ..c.clone() };
        write_comment(self.c, "INSERT", c)?;
        Ok(())
    }

    fn update_comment(&mut self, c: &Comment) -> Result<()> {
        let c = &Comment { work_id: self.item(&c.work_id)?, ..c.clone() };
        write_comment(self.c, "INSERT OR REPLACE", c)?;
        Ok(())
    }

    fn upsert_thread(&mut self, t: &GhThread) -> Result<()> {
        let t = &GhThread { work_id: self.item_of(t.work_id.as_deref())?, ..t.clone() };
        self.c.execute(
            &format!(
                "INSERT INTO gh_thread ({THREAD_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (id) DO UPDATE SET work_id = excluded.work_id, parent = excluded.parent, \
                 kind = excluded.kind, author = excluded.author, body_md = excluded.body_md, state = excluded.state, \
                 path = excluded.path, line = excluded.line, url = excluded.url, created_at = excluded.created_at, \
                 updated_at = excluded.updated_at, synced_at = excluded.synced_at"
            ),
            params![
                t.id,
                t.work_id,
                t.parent,
                t.kind.as_str(),
                t.author,
                t.body_md,
                t.state,
                t.path,
                t.line,
                t.url,
                t.created_at,
                t.updated_at,
                t.synced_at
            ],
        )?;
        Ok(())
    }

    fn upsert_session(&mut self, s: &Session) -> Result<()> {
        self.c.execute(
            "INSERT INTO session (id, cwd, started_at, last_seen_at, ended_at, end_reason, is_orchestrator, name) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET \
                 cwd = excluded.cwd, last_seen_at = excluded.last_seen_at, ended_at = excluded.ended_at, \
                 end_reason = excluded.end_reason, is_orchestrator = excluded.is_orchestrator, \
                 name = COALESCE(excluded.name, session.name)",
            params![s.id, s.cwd, s.started_at, s.last_seen_at, s.ended_at, s.end_reason, s.is_orchestrator, s.name],
        )?;
        Ok(())
    }

    fn touch_session(&mut self, id: &str, at: Ts) -> Result<()> {
        self.c.execute("UPDATE session SET last_seen_at = MAX(last_seen_at, ?) WHERE id = ?", params![at, id])?;
        Ok(())
    }

    fn set_orchestrator(&mut self, id: &str) -> Result<()> {
        self.c.execute("UPDATE session SET is_orchestrator = (id = ?)", [id])?;
        Ok(())
    }

    fn insert_run(&mut self, r: &Run) -> Result<()> {
        let r = &Run { work_id: self.item_of(r.work_id.as_deref())?, ..r.clone() };
        self.c.execute(
            "INSERT INTO run (id, work_id, parent_run_id, resumes_run_id, session_id, agent_id, actor_id, kind, model, \
             cc_version, cwd, branch, transcript_path, started_at, last_seen_at, exec_state, ended_at, end_reason, \
             summary, resumed_by, tokens_in, tokens_out, cache_read, cache_write, tokens_exact) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                r.id,
                r.work_id,
                r.parent_run_id,
                r.resumes_run_id,
                r.session_id,
                r.agent_id,
                r.actor_id,
                r.kind,
                r.model,
                r.cc_version,
                r.cwd,
                r.branch,
                r.transcript_path,
                r.started_at,
                r.last_seen_at,
                r.exec_state,
                r.ended_at,
                r.end_reason,
                r.summary,
                r.resumed_by,
                r.tokens_in,
                r.tokens_out,
                r.cache_read,
                r.cache_write,
                r.tokens_exact
            ],
        )?;
        self.set_run_domains(&r.id, &r.domains)
    }

    fn update_run(&mut self, r: &Run) -> Result<()> {
        let r = &Run { work_id: self.item_of(r.work_id.as_deref())?, ..r.clone() };
        self.c.execute(
            "UPDATE run SET work_id = ?, parent_run_id = ?, session_id = ?, agent_id = ?, actor_id = ?, kind = ?, model = ?, \
             cc_version = ?, cwd = ?, branch = ?, transcript_path = ?, exec_state = ?, ended_at = ?, end_reason = ?, \
             summary = ?, resumed_by = ?, tokens_in = ?, tokens_out = ?, cache_read = ?, cache_write = ?, \
             tokens_exact = ? WHERE id = ?",
            params![
                r.work_id,
                r.parent_run_id,
                r.session_id,
                r.agent_id,
                r.actor_id,
                r.kind,
                r.model,
                r.cc_version,
                r.cwd,
                r.branch,
                r.transcript_path,
                r.exec_state,
                r.ended_at,
                r.end_reason,
                r.summary,
                r.resumed_by,
                r.tokens_in,
                r.tokens_out,
                r.cache_read,
                r.cache_write,
                r.tokens_exact,
                r.id
            ],
        )?;
        self.set_run_domains(&r.id, &r.domains)
    }

    fn touch_run(&mut self, id: &str, at: Ts) -> Result<()> {
        self.c.execute("UPDATE run SET last_seen_at = MAX(last_seen_at, ?) WHERE id = ?", params![at, id])?;
        Ok(())
    }

    fn insert_decision(&mut self, d: &Decision, num: i64) -> Result<()> {
        let d = &Decision { work_id: self.item_of(d.work_id.as_deref())?, ..d.clone() };
        self.c.execute(
            "INSERT INTO decision (id, num, kind, what, ask, unblocks, options, gate_for, work_id, run_id, \
             asked_by_session, asked_by, opened_at, state, answer, answered_by, answered_at, closed_at, stage, \
             reviewed_head) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                d.id,
                num,
                d.kind,
                d.what,
                d.ask,
                d.unblocks,
                json_text(&d.options),
                d.gate_for,
                d.work_id,
                d.run_id,
                d.asked_by_session,
                d.asked_by,
                d.opened_at,
                d.state,
                d.answer,
                d.answered_by,
                d.answered_at,
                d.closed_at,
                d.stage,
                d.reviewed_head
            ],
        )?;
        Ok(())
    }

    fn update_decision(&mut self, d: &Decision) -> Result<()> {
        self.c.execute(
            "UPDATE decision SET what = ?, ask = ?, unblocks = ?, state = ?, answer = ?, answered_by = ?, \
             answered_grant = ?, answered_at = ?, closed_at = ?, stage = ?, reviewed_head = ?, answer_from = ? \
             WHERE id = ?",
            params![
                d.what,
                d.ask,
                d.unblocks,
                d.state,
                d.answer,
                d.answered_by,
                d.answered_grant,
                d.answered_at,
                d.closed_at,
                d.stage,
                d.reviewed_head,
                d.answer_from.as_ref().map(json_text),
                d.id
            ],
        )?;
        Ok(())
    }

    fn insert_evidence(&mut self, e: &Evidence) -> Result<()> {
        let e = &Evidence { work_id: self.item(&e.work_id)?, ..e.clone() };
        self.c.execute(
            &format!("INSERT INTO evidence ({EVIDENCE_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"),
            params![
                e.id,
                e.work_id,
                e.run_id,
                e.proof_n,
                e.kind,
                e.revision,
                e.reference,
                e.body_md,
                e.ok,
                e.created_by,
                e.created_at,
                json_text(&e.flags)
            ],
        )?;
        Ok(())
    }

    fn touch_prs(&mut self, urls: &[String], at: Ts) -> Result<()> {
        // A row from before `read_at` keeps its full read's time there, so a later full read still compares with it.
        let mut stmt = self.c.prepare_cached(
            "UPDATE pr SET detail = CASE WHEN json_extract(detail, '$.read_at') IS NULL \
             THEN json_set(detail, '$.read_at', synced_at) ELSE detail END, synced_at = ?1 \
             WHERE url = ?2 AND synced_at < ?1",
        )?;
        for url in urls {
            stmt.execute(params![at, url])?;
        }
        Ok(())
    }

    fn upsert_pr(&mut self, p: &Pr) -> Result<()> {
        let p = &Pr { work_id: self.item_of(p.work_id.as_deref())?, also_work: self.items(&p.also_work)?, ..p.clone() };
        self.c.execute(
            &format!(
                "INSERT INTO pr ({PR_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (url) DO UPDATE SET author_id = excluded.author_id, branch = excluded.branch, \
                 work_id = excluded.work_id, title = excluded.title, state = excluded.state, review = excluded.review, \
                 awaiting = excluded.awaiting, review_rounds = excluded.review_rounds, ci = excluded.ci, \
                 checks = excluded.checks, head_sha = excluded.head_sha, merge_sha = excluded.merge_sha, \
                 opened_at = excluded.opened_at, merged_at = excluded.merged_at, synced_at = excluded.synced_at, \
                 base = excluded.base, detail = excluded.detail"
            ),
            params![
                p.url,
                p.repo,
                p.number,
                p.author_id,
                p.branch,
                p.work_id,
                p.title,
                p.state,
                p.review,
                p.awaiting,
                p.review_rounds,
                p.ci,
                json_text(&p.checks),
                p.head_sha,
                p.merge_sha,
                p.opened_at,
                p.merged_at,
                p.synced_at,
                p.base,
                json_text(&p.detail)
            ],
        )?;
        self.c.execute("DELETE FROM pr_link WHERE pr_url = ?", [&p.url])?;
        for w in p.work_id.iter().chain(&p.also_work) {
            self.c.execute("INSERT OR IGNORE INTO pr_link (pr_url, work_id) VALUES (?, ?)", params![p.url, w])?;
        }
        Ok(())
    }

    fn insert_release(&mut self, r: &Release, num: i64) -> Result<()> {
        let r = &Release { work_ids: self.items(&r.work_ids)?, ..r.clone() };
        self.c.execute(
            "INSERT INTO release (id, num, tags, recorded_at, verified_at, rollback) VALUES (?, ?, ?, ?, ?, ?)",
            params![r.id, num, json_text(&r.tags), r.recorded_at, r.verified_at, json_text(&r.rollback)],
        )?;
        for w in &r.work_ids {
            self.c.execute("INSERT OR IGNORE INTO release_work (release_id, work_id) VALUES (?, ?)", [&r.id, w])?;
        }
        Ok(())
    }

    fn update_release(&mut self, r: &Release) -> Result<()> {
        let r = &Release { work_ids: self.items(&r.work_ids)?, ..r.clone() };
        self.c.execute(
            "UPDATE release SET tags = ?, verified_at = ?, merged_into = ?, rollback = ? WHERE id = ?",
            params![json_text(&r.tags), r.verified_at, r.merged_into, json_text(&r.rollback), r.id],
        )?;
        // The release claims exactly `work_ids`: an item `release unlink` took off loses its row too.
        self.c.execute(
            "DELETE FROM release_work WHERE release_id = ? AND work_id NOT IN (SELECT value FROM json_each(?))",
            params![r.id, json_text(&r.work_ids)],
        )?;
        for w in &r.work_ids {
            self.c.execute("INSERT OR IGNORE INTO release_work (release_id, work_id) VALUES (?, ?)", [&r.id, w])?;
        }
        Ok(())
    }

    fn insert_mistake(&mut self, m: &Mistake, num: i64, dedupe: Option<&str>) -> Result<()> {
        let m = &Mistake { work_id: self.item_of(m.work_id.as_deref())?, ..m.clone() };
        self.c.execute(
            &format!(
                "INSERT INTO mistake ({MISTAKE_COLS}, num, dedupe) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
                 ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
            ),
            params![
                m.id,
                m.kind,
                m.provenance,
                m.signal,
                m.at,
                m.recorded_at,
                m.recorded_by,
                m.session_id,
                m.run_id,
                m.agent_id,
                m.work_id,
                m.repo,
                m.cwd,
                m.git_head,
                m.git_branch,
                m.tool,
                m.tool_input,
                m.exit_code,
                m.is_error,
                m.error_text,
                json_text(&m.loaded),
                m.context_tokens,
                m.transcript_path,
                m.transcript_ref,
                m.detected_by,
                m.fix_ref,
                m.impact_ref,
                m.outcome,
                m.class_id,
                m.caused_by,
                json_text(&m.files),
                m.leak,
                m.should_catch_at,
                m.source,
                num,
                dedupe
            ],
        )?;
        Ok(())
    }

    fn update_mistake(&mut self, m: &Mistake) -> Result<()> {
        self.c.execute(
            "UPDATE mistake SET kind = ?, detected_by = ?, fix_ref = ?, impact_ref = ?, outcome = ?, class_id = ?, \
             caused_by = ?, files = ?, leak = ?, should_catch_at = ? WHERE id = ?",
            params![
                m.kind,
                m.detected_by,
                m.fix_ref,
                m.impact_ref,
                m.outcome,
                m.class_id,
                m.caused_by,
                json_text(&m.files),
                m.leak,
                m.should_catch_at,
                m.id
            ],
        )?;
        Ok(())
    }

    fn put_mistake_class(&mut self, c: &MistakeClass) -> Result<()> {
        let num: i64 = c.id.strip_prefix("MC-").and_then(|n| n.parse().ok()).unwrap_or(0);
        self.c.execute(
            &format!(
                "INSERT INTO mistake_class ({CLASS_COLS}, num) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT (id) DO UPDATE SET title = excluded.title, kind = excluded.kind, repo = excluded.repo, \
                 scope = excluded.scope, rule = excluded.rule, level = excluded.level, \
                 min_level = excluded.min_level, enforcement_ref = excluded.enforcement_ref, \
                 proven_by = excluded.proven_by, status = excluded.status, work_id = excluded.work_id, \
                 updated_at = excluded.updated_at, enforced_at = excluded.enforced_at"
            ),
            params![
                c.id,
                c.title,
                c.kind,
                c.repo,
                c.scope,
                c.rule,
                c.level,
                c.min_level,
                c.enforcement_ref,
                c.proven_by,
                c.status,
                c.work_id,
                c.created_by,
                c.created_at,
                c.updated_at,
                c.enforced_at,
                num
            ],
        )?;
        Ok(())
    }

    fn put_finding(&mut self, f: &Finding) -> Result<()> {
        let num: i64 = f.id.strip_prefix("F-").and_then(|n| n.parse().ok()).unwrap_or(0);
        self.c.execute(
            &format!(
                "INSERT INTO finding ({FINDING_COLS}, num) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
                 ?, ?) \
                 ON CONFLICT (id) DO UPDATE SET severity = excluded.severity, outcome = excluded.outcome, \
                 rerun_ref = excluded.rerun_ref, rerun_exit = excluded.rerun_exit, mistake_id = excluded.mistake_id, \
                 resolved_at = excluded.resolved_at"
            ),
            params![
                f.id,
                f.pr_url,
                f.head,
                f.severity,
                f.asked,
                f.title,
                f.repro,
                json_text(&f.files),
                f.reviewer,
                f.run_id,
                f.outcome,
                f.rerun_ref,
                f.rerun_exit,
                f.mistake_id,
                f.created_by,
                f.created_at,
                f.resolved_at,
                f.bug_class,
                f.link,
                f.tokens,
                num
            ],
        )?;
        Ok(())
    }

    fn put_flake(&mut self, f: &Flake) -> Result<Flake> {
        let f = &Flake { work_id: self.item_of(f.work_id.as_deref())?, ..f.clone() };
        match flake_num(&f.id) {
            Some(num) => {
                self.c.execute(
                    "UPDATE flake SET status = ?, fix_ref = ?, work_id = ?, quarantine_ref = ? WHERE num = ?",
                    params![f.status, f.fix_ref, f.work_id, f.quarantine_ref, num],
                )?;
            }
            None => {
                self.c.execute(
                    "INSERT INTO flake (repo, test, status, fix_ref, work_id, created_at) VALUES (?, ?, ?, ?, ?, ?)",
                    params![f.repo, f.test, f.status, f.fix_ref, f.work_id, f.created_at],
                )?;
            }
        }
        self.flake_by_test(&f.repo, &f.test)?.ok_or_else(|| Error::internal("flake not stored"))
    }

    fn add_flake_hit(&mut self, flake_id: &str, h: &FlakeHit) -> Result<bool> {
        let num = flake_num(flake_id).ok_or_else(|| Error::internal("not a flake id"))?;
        let n = self.c.execute(
            "INSERT OR IGNORE INTO flake_hit (flake_num, run_ref, sha, at, provenance, recorded_by) \
             VALUES (?, ?, ?, ?, ?, ?)",
            params![num, h.run_ref, h.sha, h.at, h.provenance, h.recorded_by],
        )?;
        Ok(n > 0)
    }

    fn add_mistake_note(&mut self, id: &str, note: &MistakeNote) -> Result<u32> {
        let n: u32 =
            self.c.query_row("SELECT COALESCE(MAX(n), 0) + 1 FROM mistake_note WHERE mistake_id = ?", [id], |r| {
                r.get(0)
            })?;
        self.c.execute(
            "INSERT INTO mistake_note (mistake_id, n, provenance, actor_id, at, text) VALUES (?, ?, ?, ?, ?, ?)",
            params![id, n, note.provenance, note.actor_id, note.at, note.text],
        )?;
        Ok(n)
    }

    fn put_lock(&mut self, l: &Lock) -> Result<()> {
        self.c.execute(
            &format!(
                "INSERT INTO lock ({LOCK_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (domain) DO UPDATE SET \
                 run_id = excluded.run_id, pid = excluded.pid, child_pid = excluded.child_pid, host = excluded.host, \
                 command = excluded.command, \
                 acquired_at = excluded.acquired_at, lease_until = excluded.lease_until, pr = excluded.pr"
            ),
            params![l.domain, l.run_id, l.pid, l.child_pid, l.host, l.command, l.acquired_at, l.lease_until, l.pr],
        )?;
        Ok(())
    }

    fn delete_lock(&mut self, domain: &str, pid: i64, host: &str) -> Result<bool> {
        Ok(self.c.execute("DELETE FROM lock WHERE domain = ? AND pid = ? AND host = ?", params![domain, pid, host])?
            > 0)
    }

    fn insert_usage(&mut self, s: &UsageSample) -> Result<()> {
        self.c.execute(
            "INSERT OR REPLACE INTO usage_sample (ts, window, pct, resets_at, account) VALUES (?, ?, ?, ?, ?)",
            params![s.ts, s.window, s.pct, s.resets_at, s.account],
        )?;
        Ok(())
    }

    fn upsert_issue(&mut self, i: &GhIssue) -> Result<()> {
        let i = &GhIssue { work_id: self.item_of(i.work_id.as_deref())?, ..i.clone() };
        self.c.execute(
            &format!(
                "INSERT INTO gh_issue ({ISSUE_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (ref) DO UPDATE \
                 SET url = excluded.url, title = excluded.title, state = excluded.state, author = excluded.author, \
                 assignees = excluded.assignees, labels = excluded.labels, work_id = excluded.work_id, \
                 updated_at = excluded.updated_at, synced_at = excluded.synced_at"
            ),
            params![
                i.reference,
                i.url,
                i.repo,
                i.number,
                i.title,
                i.state.as_str(),
                i.author,
                json_text(&i.assignees),
                json_text(&i.labels),
                i.work_id,
                i.updated_at,
                i.synced_at
            ],
        )?;
        Ok(())
    }

    fn upsert_deploy(&mut self, d: &Deploy) -> Result<()> {
        self.c.execute(
            &format!(
                "INSERT INTO deploy ({DEPLOY_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE \
                 SET workflow = excluded.workflow, event = excluded.event, branch = excluded.branch, status = excluded.status, \
                 conclusion = excluded.conclusion, url = excluded.url, created_at = excluded.created_at, \
                 updated_at = excluded.updated_at, synced_at = excluded.synced_at"
            ),
            params![
                d.id,
                d.repo,
                d.sha,
                d.workflow,
                d.event,
                d.branch,
                d.status,
                d.conclusion,
                d.url,
                d.created_at,
                d.updated_at,
                d.synced_at
            ],
        )?;
        Ok(())
    }

    fn put_commit_tags(&mut self, t: &CommitTags) -> Result<()> {
        self.c.execute(
            "INSERT OR REPLACE INTO commit_tag (repo, sha, tags, checked_at) VALUES (?, ?, ?, ?)",
            params![t.repo, t.sha, json_text(&t.tags), t.checked_at],
        )?;
        Ok(())
    }

    fn put_claim(&mut self, c: &Claim) -> Result<()> {
        self.c.execute(
            "INSERT OR REPLACE INTO claim (kind, target, session_id, how, claimed_at) VALUES (?, ?, ?, ?, ?)",
            params![c.kind.as_str(), c.target, c.session_id, c.how.as_str(), c.claimed_at],
        )?;
        Ok(())
    }

    fn delete_claim(&mut self, kind: ClaimKind, target: &str) -> Result<bool> {
        Ok(self.c.execute("DELETE FROM claim WHERE kind = ? AND target = ?", params![kind.as_str(), target])? > 0)
    }

    fn put_area_claim(&mut self, c: &AreaClaim) -> Result<()> {
        self.c.execute(
            "INSERT OR REPLACE INTO area_claim (repo, glob, session_id, claimed_at) VALUES (?, ?, ?, ?)",
            params![c.repo, c.glob.as_deref().unwrap_or(""), c.session_id, c.claimed_at],
        )?;
        Ok(())
    }

    fn insert_hold(&mut self, h: &Hold) -> Result<Hold> {
        let h = &Hold { work_id: self.item_of(h.work_id.as_deref())?, ..h.clone() };
        self.c.execute(
            "INSERT INTO hold (kind, repo, value, label, session_id, run_id, work_id, branch, host, held_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![h.kind, h.repo, h.value, h.label, h.session_id, h.run_id, h.work_id, h.branch, h.host, h.held_at],
        )?;
        Ok(Hold { id: format!("H-{}", self.c.last_insert_rowid()), ..h.clone() })
    }

    fn release_hold(&mut self, id: &str, at: Ts, why: &str) -> Result<bool> {
        let Some(num) = hold_num(id) else { return Ok(false) };
        let n = self.c.execute(
            "UPDATE hold SET released_at = ?, released_why = ? WHERE num = ? AND released_at IS NULL",
            params![at, why, num],
        )?;
        Ok(n > 0)
    }

    fn put_resident(&mut self, r: &Resident) -> Result<()> {
        self.c.execute(
            "INSERT INTO resident (id, kind, name, full_name, session_id, agent_id, role, handle, born_at, seq) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![r.id, r.kind, r.name, r.full_name, r.session_id, r.agent_id, r.role, r.handle, r.born_at, r.seq],
        )?;
        Ok(())
    }

    fn put_room_desk(&mut self, d: &RoomDesk) -> Result<()> {
        self.c.execute(
            "INSERT OR REPLACE INTO room_desks (handle, x, z, pinned, pinned_by, pinned_at, placed_at, seen_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
            params![d.handle, d.x, d.z, d.pinned, d.pinned_by, d.pinned_at, d.placed_at, d.seen_at],
        )?;
        Ok(())
    }

    fn delete_room_desk(&mut self, handle: &str) -> Result<bool> {
        Ok(self.c.execute("DELETE FROM room_desks WHERE handle = ?", [handle])? > 0)
    }

    fn delete_area_claim(&mut self, repo: &str, glob: Option<&str>) -> Result<bool> {
        Ok(self.c.execute("DELETE FROM area_claim WHERE repo = ? AND glob = ?", params![repo, glob.unwrap_or("")])? > 0)
    }

    fn put_issue_link(&mut self, l: &IssueLink) -> Result<()> {
        let l = &IssueLink { work_id: self.item(&l.work_id)?, ..l.clone() };
        self.c.execute(
            "INSERT INTO issue_link (work_id, ref, linked_by, linked_at, written) VALUES (?, ?, ?, ?, ?) \
             ON CONFLICT (work_id, ref) DO UPDATE SET written = excluded.written",
            params![l.work_id, l.reference, l.linked_by, l.linked_at, l.written],
        )?;
        Ok(())
    }

    fn delete_issue_link(&mut self, work_id: &str, reference: &str) -> Result<bool> {
        let work_id = &self.item(work_id)?;
        Ok(self.c.execute("DELETE FROM issue_link WHERE work_id = ? AND ref = ?", params![work_id, reference])? > 0)
    }

    fn put_rule(&mut self, r: &Rule) -> Result<Rule> {
        let words = serde_json::to_string(&r.when_words)?;
        let num = r.id.strip_prefix("R-").and_then(|n| n.parse::<i64>().ok());
        self.c.execute(
            "INSERT INTO rule (num, status, scope, text, source, when_words, answer, gate, added_by, added_session, \
             added_at, confirmed_by, confirmed_at, retired_at, retired_why) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, \
             ?, ?, ?) ON CONFLICT (num) DO UPDATE SET status = excluded.status, scope = excluded.scope, \
             text = excluded.text, when_words = excluded.when_words, answer = excluded.answer, gate = excluded.gate, \
             confirmed_by = excluded.confirmed_by, confirmed_at = excluded.confirmed_at, \
             retired_at = excluded.retired_at, retired_why = excluded.retired_why",
            params![
                num, r.status, r.scope, r.text, r.source, words, r.answer, r.gate, r.added_by, r.added_session,
                r.added_at, r.confirmed_by, r.confirmed_at, r.retired_at, r.retired_why
            ],
        )?;
        let num = num.unwrap_or_else(|| self.c.last_insert_rowid());
        Ok(Rule { id: format!("R-{num}"), ..r.clone() })
    }

    fn hold_mail(&mut self, seq: i64, name: &str, at: Ts) -> Result<()> {
        self.c
            .execute("INSERT OR IGNORE INTO mailbox (seq, name, held_at) VALUES (?, ?, ?)", params![seq, name, at])?;
        Ok(())
    }

    fn take_mail(&mut self, name: &str) -> Result<Vec<i64>> {
        let seqs = self.many("SELECT seq FROM mailbox WHERE name = ? ORDER BY seq", [name], |r| r.get(0))?;
        self.c.execute("DELETE FROM mailbox WHERE name = ?", [name])?;
        Ok(seqs)
    }

    fn drop_mail_before(&mut self, prefix: &str, before: Ts) -> Result<usize> {
        let (from, to) = name_range(prefix);
        Ok(self.c.execute(DROP_MAIL_BEFORE, params![from, to, before])?)
    }

    fn put_lock_wait(&mut self, w: &LockWait) -> Result<()> {
        self.c.execute(
            &format!(
                "INSERT INTO lock_wait ({WAIT_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (domain, pid, host) \
                 DO UPDATE SET seen_at = excluded.seen_at, priority = excluded.priority"
            ),
            params![w.domain, w.pid, w.host, w.run_id, w.session_id, w.priority, w.command, w.queued_at, w.seen_at],
        )?;
        Ok(())
    }

    fn delete_lock_wait(&mut self, domain: &str, pid: i64, host: &str) -> Result<()> {
        self.c
            .execute("DELETE FROM lock_wait WHERE domain = ? AND pid = ? AND host = ?", params![domain, pid, host])?;
        Ok(())
    }

    fn put_run_cache(&mut self, c: &CachedRun) -> Result<()> {
        self.c.execute(
            "INSERT OR REPLACE INTO run_cache (key, tree, command, dir, ms, at) VALUES (?, ?, ?, ?, ?, ?)",
            params![c.key, c.tree, c.command, c.dir, c.ms, c.at],
        )?;
        Ok(())
    }

    fn supersede_evidence(&mut self, id: &str, by: &str) -> Result<bool> {
        Ok(self
            .c
            .execute("UPDATE evidence SET superseded_by = ? WHERE id = ? AND superseded_by IS NULL", params![by, id])?
            > 0)
    }

    fn set_session_rest(&mut self, id: &str, since: Option<Ts>, by: Option<&str>) -> Result<()> {
        self.c.execute("UPDATE session SET rest_since = ?, rest_by = ? WHERE id = ?", params![since, by, id])?;
        Ok(())
    }

    fn set_session_account(&mut self, id: &str, account: &str) -> Result<()> {
        self.c.execute(
            "UPDATE session SET account = ? WHERE id = ? AND account IS NOT ?",
            params![account, id, account],
        )?;
        Ok(())
    }

    fn set_session_name(&mut self, id: &str, name: Option<&str>) -> Result<()> {
        self.c.execute("UPDATE session SET name = ? WHERE id = ?", params![name, id])?;
        Ok(())
    }

    fn put_feed(&mut self, row: &FeedRow) -> Result<()> {
        let row = &FeedRow { works: self.items(&row.works)?, ..row.clone() };
        self.c.execute(
            "INSERT INTO feed (id, at, seq, upd_seq, kind, verb, repo, branch, pr_url, person, actor_id, session_id, \
             run_id, outcome, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET \
             at = excluded.at, upd_seq = excluded.upd_seq, kind = excluded.kind, verb = excluded.verb, \
             repo = excluded.repo, branch = excluded.branch, pr_url = excluded.pr_url, person = excluded.person, \
             actor_id = excluded.actor_id, session_id = excluded.session_id, run_id = excluded.run_id, \
             outcome = excluded.outcome, data = excluded.data",
            params![
                row.id,
                row.at,
                row.seq,
                row.upd_seq,
                row.kind,
                row.verb,
                row.repo,
                row.branch,
                row.pr_url,
                row.person,
                row.actor_id,
                row.session_id,
                row.run_id,
                row.outcome,
                row.data.to_string()
            ],
        )?;
        for w in &row.works {
            self.c.execute("INSERT OR IGNORE INTO feed_work (feed_id, work_id) VALUES (?, ?)", [&row.id, w])?;
        }
        Ok(())
    }

    fn delete_feed(&mut self, id: &str) -> Result<()> {
        self.c.execute("DELETE FROM feed_work WHERE feed_id = ?", [id])?;
        self.c.execute("DELETE FROM feed WHERE id = ?", [id])?;
        Ok(())
    }

    fn reset_projections(&mut self) -> Result<()> {
        self.c.execute_batch(
            "DELETE FROM feed_work; DELETE FROM feed;
             UPDATE work SET state = 'todo', state_since = NULL, overridden = 0, block_note = NULL, blocked = 0, \
                 blocked_reasons = '[]', exec_summary = '{\"worst\":null,\"counts\":{}}', released_in = NULL, \
                 horizon = 'now', plan_rank = NULL, stage = 'planned', stage_since = NULL, stage_cause = NULL;
             UPDATE proof SET evidence_id = NULL;
             UPDATE session SET ended_at = NULL, end_reason = NULL, is_orchestrator = 0;
             UPDATE run SET work_id = NULL, kind = 'other', exec_state = 'running', ended_at = NULL, end_reason = NULL, summary = NULL, \
                 resumed_by = NULL, tokens_in = 0, tokens_out = 0, cache_read = 0, cache_write = 0, tokens_exact = 0;
             UPDATE decision SET state = 'open', answer = NULL, answered_by = NULL, answered_grant = NULL, answered_at = NULL, \
                 closed_at = NULL, stage = NULL, reviewed_head = NULL, answer_from = NULL;
             DELETE FROM work_label; DELETE FROM resident;",
        )?;
        Ok(())
    }

    fn projection_dump(&self) -> Result<Vec<String>> {
        let queries = [
            "SELECT json_array('work', id, state, state_since, overridden, block_note, blocked, blocked_reasons, \
             exec_summary, released_in, horizon, plan_rank, stage, stage_since, stage_cause) FROM work ORDER BY id",
            "SELECT json_array('proof', work_id, n, evidence_id) FROM proof ORDER BY work_id, n",
            "SELECT json_array('session', id, ended_at, end_reason, is_orchestrator) FROM session ORDER BY id",
            "SELECT json_array('run', id, work_id, kind, exec_state, ended_at, end_reason, summary, resumed_by, tokens_in, \
             tokens_out, cache_read, cache_write, tokens_exact) FROM run ORDER BY id",
            "SELECT json_array('decision', id, state, answer, answered_by, answered_at, closed_at, stage, reviewed_head, \
             answer_from) FROM decision ORDER BY id",
            "SELECT json_array('resident', id, kind, name, full_name, session_id, agent_id, role, handle, born_at, seq) \
             FROM resident ORDER BY id",
        ];
        let mut out = Vec::new();
        for q in queries {
            out.extend(self.many(q, [], |r| r.get::<_, String>(0))?);
        }
        out.extend(super::label::dump(self.c)?);
        Ok(out)
    }

    fn rebuild_rollups(&mut self) -> Result<u64> {
        rebuild_rollups(self.c)
    }

    fn rollup_dump(&self) -> Result<Vec<String>> {
        super::rollup::dump(self.c)
    }

    fn reconcile_rollups(&mut self) -> Result<bool> {
        if !super::rollup::drifted(self.c)? {
            return Ok(false);
        }
        rebuild_rollups(self.c)?;
        Ok(true)
    }
}

/// Every rollup recomputed from the log, archived commands put back, a page of events at a time.
fn rebuild_rollups(c: &Connection) -> Result<u64> {
    let cols = EVENT_COLS
        .split(", ")
        .map(|col| match col.trim() {
            "subject" => "COALESCE(a.subject, e.subject)".to_string(),
            "data" => "CASE WHEN a.seq IS NULL THEN e.data ELSE a.data END".to_string(),
            other => format!("e.{other}"),
        })
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT {cols} FROM event e LEFT JOIN event_archive a ON a.seq = e.seq WHERE e.seq > ? ORDER BY e.seq LIMIT 5000"
    );
    super::rollup::rebuild(c, |after| {
        let mut stmt = c.prepare_cached(&sql)?;
        let rows = stmt.query_map([after], event_row)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review S6: a read-only store can't write even a temporary table: SQLite's read-only open alone allows one,
    /// `query_only` refuses it.
    #[test]
    fn a_read_only_store_is_query_only() {
        let dir = std::env::temp_dir().join(format!("loom-ro-query-only-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let store = SqliteStore::open_read_only(&path).unwrap();
        let on: i64 = store.conn.query_row("pragma query_only", [], |r| r.get(0)).unwrap();
        assert_eq!(on, 1);
        assert!(store.conn.execute_batch("create temp table scratch (a integer)").is_err(), "wrote a temp table");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How SQLite reads `q`'s events, step by step, on a fresh schema.
    fn plan_of(name: &str, q: &EventQuery) -> Vec<String> {
        let dir = std::env::temp_dir().join(format!("loom-{name}-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SqliteStore::open(&dir.join("plan.db")).unwrap();
        let (sql, args) = event_sql(q);
        let plan: Vec<String> = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(params_from_iter(args), |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
        plan
    }

    /// The plan of a mailbox statement over the `work:` name range.
    fn mail_plan(name: &str, sql: &str) -> String {
        let dir = std::env::temp_dir().join(format!("loom-{name}-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SqliteStore::open(&dir.join("plan.db")).unwrap();
        let (from, to) = name_range("work:");
        let args: Vec<String> = vec![from, to, "2026-01-01T00:00:00.000Z".into()];
        let n = sql.matches('?').count();
        let plan: Vec<String> = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(params_from_iter(&args[..n]), |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
        plan.join(" | ")
    }

    /// Item mail is found and expired through the mailbox's name index, never a scan of every held message.
    #[test]
    fn item_mail_is_read_and_dropped_by_the_name_index() {
        for (name, sql) in [("mail-held", MAIL_HELD_UNDER), ("mail-drop", DROP_MAIL_BEFORE)] {
            let plan = mail_plan(name, sql);
            assert!(
                plan.contains("SEARCH mailbox USING") && plan.contains("mailbox_name (name>? AND name<?)"),
                "{plan}"
            );
        }
    }

    /// A name range holds exactly the names under its prefix, in any case.
    #[test]
    fn a_name_range_holds_its_prefix_only() {
        let dir = std::env::temp_dir().join(format!("loom-mail-range-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SqliteStore::open(&dir.join("range.db")).unwrap();
        let held = |name: &str, seq: i64| {
            store
                .conn
                .execute("INSERT INTO mailbox (seq, name, held_at) VALUES (?, ?, 'x')", params![seq, name])
                .unwrap();
        };
        held("worker", 1);
        held("WORK:ITEM-1", 2);
        let (from, to) = name_range("work:");
        let under: i64 = store
            .conn
            .query_row("SELECT count(*) FROM mailbox WHERE name >= ?1 AND name < ?2", params![from, to], |r| r.get(0))
            .unwrap();
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(under, 1);
    }

    /// Replies to one message are found by their target (`event_reply_to`), not by walking every message since it:
    /// the read `room wait` and `loom wait reply` repeat for as long as they wait.
    #[test]
    fn replies_to_a_message_are_read_by_their_target() {
        let q = EventQuery {
            kinds: vec!["msg.sent".into()],
            after_seq: Some(1),
            reply_to: vec!["M-1".into()],
            ..Default::default()
        };
        let plan = plan_of("reply", &q);
        assert!(plan.iter().any(|p| p.contains("USING INDEX event_reply_to")), "{plan:?}");
    }

    /// Review S70: a PR wait's sightings, read on every settle while it waits, are found by their dedupe key's
    /// unique index, not by walking every `commit.seen`.
    #[test]
    fn an_event_is_read_by_its_dedupe_key() {
        let q = EventQuery {
            kinds: vec!["commit.seen".into()],
            dedupe: Some("commit.seen:acme/app:abc".into()),
            limit: Some(1),
            ..Default::default()
        };
        let read = plan_of("dedupe", &q).join(" | ");
        assert!(read.contains("USING INDEX sqlite_autoindex_event"), "{read}");
    }

    /// PR #17 review S11: the claim guard reads one file's reservations, and their generation, on every edit: by
    /// their subject's index, in log order, never by walking every claim event of the kind and sorting.
    #[test]
    fn a_files_claim_events_are_read_by_their_subject() {
        let q = EventQuery {
            kinds: vec!["claim.take".into(), "claim.held".into(), "claim.cleared".into()],
            subject: Some("file:acme-app:src/app.rs".into()),
            ..Default::default()
        };
        let read = plan_of("subject", &q).join(" | ");
        assert!(read.contains("USING INDEX event_claim_subject (subject=?)"), "{read}");
        assert!(!read.contains("TEMP B-TREE"), "in log order by the index, no sort: {read}");
    }

    /// Review S68: the pre-bash guard's read of a run's last CI or head wait walks only its session's wait fires,
    /// newest first (`event_session_type`), never the run's other events, on every Bash call.
    #[test]
    fn the_guards_last_state_wait_walks_the_sessions_wait_fires() {
        let plan = plan_of("guard", &crate::cli::hook::poll::last_state_wait("s1", "r1"));
        let read = plan.join(" | ");
        assert!(read.contains("USING INDEX event_session_type (session_id=? AND type=?)"), "{read}");
        assert!(!read.contains("TEMP B-TREE"), "newest first by the index, no sort: {read}");
    }

    /// A meta value reads on an older schema (one awaiting migration) without migrating
    /// or writing anything, and a file that isn't a database is an error.
    #[test]
    fn peek_meta_reads_any_schema_and_writes_nothing() {
        let dir = std::env::temp_dir().join(format!("loom-peek-meta-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT); PRAGMA user_version = 3;").unwrap();
        conn.execute("INSERT INTO meta VALUES (?1, 'off')", [crate::owner::META_KEY]).unwrap();
        drop(conn);
        assert_eq!(SqliteStore::peek_meta(&path, crate::owner::META_KEY).unwrap().as_deref(), Some("off"));
        assert_eq!(SqliteStore::peek_meta(&path, "other").unwrap(), None);
        let version: i64 = Connection::open(&path).unwrap().query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(version, 3, "no migration ran");
        let garbage = dir.join("garbage.db");
        std::fs::write(&garbage, b"not a database at all, just some bytes that are long enough").unwrap();
        assert!(SqliteStore::peek_meta(&garbage, crate::owner::META_KEY).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn cols(store: &SqliteStore, table: &str) -> Vec<String> {
        store
            .conn
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    /// An older database: the v8 tables, the v7 columns and the v6 columns and table dropped, the v5 ones below v5, the v4 column below v4, the v3
    /// columns and tables below v3, and `base` for v1.
    #[test]
    fn v14_drops_work_fts() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v14-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE VIRTUAL TABLE work_fts USING fts5 (id UNINDEXED, title, body_md);").unwrap();
        conn.pragma_update(None, "user_version", 13).unwrap();
        drop(conn);
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let left: i64 = store
            .conn
            .query_row("SELECT count(*) FROM sqlite_master WHERE name LIKE 'work_fts%'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v15_run_kinds_keep_runs_and_their_references() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v15-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        let old = conn
            .query_row("SELECT sql FROM sqlite_master WHERE name = 'run'", [], |r| r.get::<_, String>(0))
            .unwrap()
            .replace("'reviewer', 'research', 'qa', 'other'", "'reviewer', 'other'");
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF; DROP TABLE run; {old}; \
             INSERT INTO run (id, actor_id, kind, started_at, last_seen_at) VALUES \
               ('R1', 'agent:main', 'session', '2026-11-07T00:00:00.000Z', '2026-11-07T00:00:00.000Z'); \
             INSERT INTO run (id, parent_run_id, actor_id, kind, started_at, last_seen_at) VALUES \
               ('R2', 'R1', 'agent:x', 'builder', '2026-11-07T00:00:00.000Z', '2026-11-07T00:00:00.000Z'); \
             INSERT INTO run_domain (run_id, domain) VALUES ('R2', 'heavy');"
        ))
        .unwrap();
        conn.pragma_update(None, "user_version", 14).unwrap();
        drop(conn);
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let kinds: Vec<String> = store
            .conn
            .prepare("SELECT kind FROM run ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|k| k.unwrap())
            .collect();
        assert_eq!(kinds, vec!["session", "builder"]);
        store
            .conn
            .execute(
                "INSERT INTO run (id, parent_run_id, actor_id, kind, started_at, last_seen_at) VALUES \
                 ('R3', 'R1', 'agent:x', 'research', '2026-11-07T00:00:00.000Z', '2026-11-07T00:00:00.000Z')",
                [],
            )
            .unwrap();
        let refs: String =
            store.conn.query_row("SELECT sql FROM sqlite_master WHERE name = 'run_domain'", [], |r| r.get(0)).unwrap();
        assert!(refs.contains("REFERENCES run (id)"), "{refs}");
        let fk: i64 = store.conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk, 0);
        let idx: i64 = store
            .conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND tbl_name = 'run' AND name LIKE 'run_%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(idx, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The v15 mistake table, as it was before v16 rebuilt it.
    const MISTAKE_V15_TABLE: &str = "CREATE TABLE mistake (id TEXT PRIMARY KEY, num INTEGER NOT NULL UNIQUE, \
        kind TEXT NOT NULL CHECK (kind IN ('tool_error', 'wrong_tool', 'hallucination', 'wrong_direction', \
        'instruction_conflict', 'context_overload', 'process_skip', 'other')), provenance TEXT NOT NULL, signal TEXT, \
        at TEXT NOT NULL, recorded_at TEXT NOT NULL, recorded_by TEXT NOT NULL, session_id TEXT, run_id TEXT, \
        agent_id TEXT, work_id TEXT, repo TEXT, cwd TEXT, git_head TEXT, git_branch TEXT, tool TEXT, tool_input TEXT, \
        exit_code INTEGER, is_error INTEGER, error_text TEXT, loaded TEXT NOT NULL DEFAULT '[]', context_tokens INTEGER, \
        transcript_path TEXT, transcript_ref TEXT, detected_by TEXT, fix_ref TEXT, impact_ref TEXT, dedupe TEXT UNIQUE)";

    #[test]
    fn v16_derives_each_mistakes_outcome_from_its_facts_and_keeps_its_notes() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v16-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        let t = "2026-11-06T10:00:00.000Z";
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF; DROP TABLE mistake; DROP TABLE mistake_class; {MISTAKE_V15_TABLE}; \
             INSERT INTO pr (url, repo, number, state, merged_at, synced_at) VALUES \
               ('https://github.com/o/app/pull/7', 'o/app', 7, 'merged', '2026-11-05T00:00:00.000Z', '{t}'), \
               ('https://github.com/o/app/pull/8', 'o/app', 8, 'open', NULL, '{t}'); \
             INSERT INTO deploy (id, repo, sha, workflow, status, conclusion, url, synced_at) VALUES \
               ('CS1', 'o/app', 'abc', 'Build', 'completed', 'failure', 'https://github.com/o/app/actions/runs/9', '{t}'); \
             INSERT INTO mistake (id, num, kind, provenance, signal, at, recorded_at, recorded_by, detected_by, \
               impact_ref, dedupe) VALUES \
               ('MK-1', 1, 'tool_error', 'observed', 'loom_guard', '{t}', '{t}', 'x', 'hook', NULL, 'tool:a'), \
               ('MK-2', 2, 'hallucination', 'human', NULL, '{t}', '{t}', 'x', 'owner', NULL, NULL), \
               ('MK-3', 3, 'process_skip', 'observed', 'flagged', '{t}', '{t}', 'x', 'ci', \
                 'https://github.com/o/app/actions/runs/9', NULL), \
               ('MK-4', 4, 'process_skip', 'human', NULL, '{t}', '{t}', 'x', 'reviewer', 'o/app#7', NULL), \
               ('MK-5', 5, 'process_skip', 'human', NULL, '{t}', '{t}', 'x', 'reviewer', 'app#8', NULL), \
               ('MK-6', 6, 'tool_error', 'observed', 'repeated_failure', '{t}', '{t}', 'x', 'hook', NULL, NULL); \
             INSERT INTO mistake_note (mistake_id, n, provenance, actor_id, at, text) VALUES \
               ('MK-2', 1, 'human', 'owner', '{t}', 'kept');"
        ))
        .unwrap();
        conn.pragma_update(None, "user_version", 15).unwrap();
        drop(conn);
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let outcomes: Vec<(String, String)> = store
            .conn
            .prepare("SELECT id, outcome FROM mistake ORDER BY num")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(|x| x.unwrap())
            .collect();
        let want = [
            ("MK-1", "prevented"),
            ("MK-2", "escaped"),
            ("MK-3", "escaped"),
            ("MK-4", "escaped"),
            ("MK-5", "caught_before_merge"),
            ("MK-6", "caught_before_merge"),
        ];
        assert_eq!(outcomes, want.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>());
        let note: String = store.conn.query_row("SELECT text FROM mistake_note", [], |r| r.get(0)).unwrap();
        assert_eq!(note, "kept");
        let refs: String = store
            .conn
            .query_row("SELECT sql FROM sqlite_master WHERE name = 'mistake_note'", [], |r| r.get(0))
            .unwrap();
        assert!(refs.contains("REFERENCES mistake (id)"), "{refs}");
        let fk: i64 = store.conn.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
        assert_eq!(fk, 0);
        store
            .conn
            .execute(
                "INSERT INTO mistake (id, num, kind, provenance, at, recorded_at, recorded_by, outcome) VALUES \
                 ('MK-7', 7, 'code_defect', 'human', ?1, ?1, 'x', 'escaped')",
                [t],
            )
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v17_decision_kinds_keep_decisions_and_their_answers() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v17-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        let old = conn
            .query_row("SELECT sql FROM sqlite_master WHERE name = 'decision'", [], |r| r.get::<_, String>(0))
            .unwrap()
            .replace("'note', 'task'", "'note'");
        conn.execute_batch(&format!(
            "PRAGMA foreign_keys = OFF; DROP TABLE decision; {old}; \
             DROP TABLE mistake; DROP TABLE mistake_class; {MISTAKE_V15_TABLE}; \
             INSERT INTO decision (id, num, kind, what, ask, unblocks, asked_by, opened_at, state, answer, \
               answer_from) VALUES ('D-1', 1, 'command', 'Send it', 'Hello,\nthe text', 'ITEM-1', 'agent:main', \
               '2026-11-07T00:00:00.000Z', 'answered', 'Sent', '{{\"via\":\"board\",\"actor\":\"owner\"}}');"
        ))
        .unwrap();
        conn.pragma_update(None, "user_version", 15).unwrap();
        drop(conn);
        let mut store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let d = store.read(|r| r.decision("D-1")).unwrap().unwrap();
        assert_eq!(
            (d.kind, d.ask.as_str(), d.answer.as_deref()),
            (DecisionKind::Command, "Hello,\nthe text", Some("Sent"))
        );
        assert_eq!(d.answer_from.map(|f| f.actor), Some("owner".to_string()));
        let mistake: String =
            store.conn.query_row("SELECT sql FROM sqlite_master WHERE name = 'mistake'", [], |r| r.get(0)).unwrap();
        assert!(mistake.contains("code_defect"), "v16 ran on the way: {mistake}");
        store
            .conn
            .execute(
                "INSERT INTO decision (id, num, kind, what, ask, unblocks, asked_by, opened_at) VALUES \
                 ('D-2', 2, 'task', 'Send it', 'body', 'ITEM-1', 'agent:main', '2026-11-07T00:00:00.000Z')",
                [],
            )
            .unwrap();
        let idx: i64 = store
            .conn
            .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'decision_work'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(idx, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v27 (plan r7 §9): a database stamped v25 or v26 (the project keys' build, now on desktop-app) opens as v27
    /// with the claims' subject index, re-running SCHEMA on the version step. The v26 one is #18's schema exactly:
    /// v27 adds only this index.
    #[test]
    fn v25_and_v26_open_as_v27_with_the_claim_subject_index() {
        for from in [25, 26] {
            let dir = std::env::temp_dir().join(format!("loom-migrate-v27-{from}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("loom.db");
            drop(SqliteStore::open(&path).unwrap());
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("DROP INDEX event_claim_subject;").unwrap();
            conn.pragma_update(None, "user_version", from).unwrap();
            drop(conn);
            let store = SqliteStore::open(&path).unwrap();
            assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
            let idx: i64 = store
                .conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'event_claim_subject'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(idx, 1, "from v{from}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_room_desks_table_without_seen_at_gains_it() {
        let dir = std::env::temp_dir().join(format!("loom-seen-at-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "INSERT INTO room_desks (handle, x, z, placed_at, seen_at) VALUES ('kai', 0, 0, '2026-12-01T00:00:00Z', ''); \
             ALTER TABLE room_desks DROP COLUMN seen_at;",
        )
        .unwrap();
        drop(conn);
        let store = SqliteStore::open(&path).unwrap();
        let seen: String = store.conn.query_row("SELECT seen_at FROM room_desks", [], |r| r.get(0)).unwrap();
        assert_eq!(seen, "2026-12-01T00:00:00Z", "an old desk is seen when it was placed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v28: a v27 database opens with the room map's desks table, empty.
    #[test]
    fn v27_opens_as_v28_with_room_desks() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v28-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DROP TABLE room_desks;").unwrap();
        conn.pragma_update(None, "user_version", 27).unwrap();
        drop(conn);
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let n: i64 = store.conn.query_row("SELECT count(*) FROM room_desks", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn migrated_from(version: i64) -> SqliteStore {
        // Tests run in parallel and several start from the same version.
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("loom-migrate-v{version}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "ALTER TABLE work DROP COLUMN horizon; ALTER TABLE work DROP COLUMN plan_rank; DROP TABLE area_claim; \
             ALTER TABLE decision DROP COLUMN stage; ALTER TABLE decision DROP COLUMN reviewed_head; \
             DROP TABLE mistake_note; DROP TABLE mistake; \
             DROP INDEX event_work_type; DROP TABLE pr_link; ALTER TABLE work DROP COLUMN stage; \
             ALTER TABLE work DROP COLUMN stage_since; ALTER TABLE work DROP COLUMN stage_cause; \
             DROP TABLE feed_work; DROP TABLE feed;",
        )
        .unwrap();
        if version < 5 {
            conn.execute_batch(
                "ALTER TABLE comment DROP COLUMN edited_at; ALTER TABLE comment DROP COLUMN deleted_at; \
                 ALTER TABLE comment DROP COLUMN mirror_state; ALTER TABLE comment DROP COLUMN mirror_target; \
                 ALTER TABLE comment DROP COLUMN mirror_url; ALTER TABLE comment DROP COLUMN mirror_error; \
                 DROP TABLE gh_thread;",
            )
            .unwrap();
        }
        if version < 4 {
            conn.execute_batch("ALTER TABLE decision DROP COLUMN answered_grant;").unwrap();
        }
        if version < 3 {
            conn.execute_batch(
                "ALTER TABLE pr DROP COLUMN detail; ALTER TABLE session DROP COLUMN name; DROP TABLE gh_issue; \
                 DROP TABLE deploy; DROP TABLE commit_tag; DROP TABLE claim; DROP TABLE issue_link;",
            )
            .unwrap();
        }
        if version == 1 {
            conn.execute_batch("ALTER TABLE pr DROP COLUMN base;").unwrap();
        }
        conn.pragma_update(None, "user_version", version).unwrap();
        drop(conn);
        SqliteStore::open(&path).unwrap()
    }

    #[test]
    fn a_v15_database_gains_the_v18_evidence_kinds_rollbacks_and_borrowed_locks() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v18-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE evidence; ALTER TABLE release DROP COLUMN rollback; ALTER TABLE lock DROP COLUMN pr;
             CREATE TABLE evidence (id TEXT PRIMARY KEY, work_id TEXT NOT NULL REFERENCES work (id), run_id TEXT,
               proof_n INTEGER, kind TEXT NOT NULL CHECK (kind IN ('test', 'ci', 'review', 'qa_deploy', 'qa_verified',
               'release', 'screenshot', 'manual', 'deploy_audit')), revision TEXT, ref TEXT,
               body_md TEXT NOT NULL DEFAULT '', ok INTEGER NOT NULL, created_by TEXT NOT NULL,
               created_at TEXT NOT NULL, flags TEXT NOT NULL DEFAULT '[]');
             INSERT INTO actor (id, kind) VALUES ('owner', 'human');
             INSERT INTO work (id, num, title, type, created_by, created_at)
               VALUES ('ITEM-1', 1, 't', 'feature', 'owner', '2026-11-03T10:00:00.000Z');
             INSERT INTO evidence (id, work_id, kind, ok, created_by, created_at, flags)
               VALUES ('E1', 'ITEM-1', 'manual', 1, 'owner', '2026-11-03T10:00:00.000Z', '[\"ui_rubric\"]');
             INSERT INTO release (id, num, tags, recorded_at) VALUES ('REL-1', 1, '{}', '2026-11-03T10:00:00.000Z');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 15).unwrap();
        drop(conn);
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let flags: String =
            store.conn.query_row("SELECT flags FROM evidence WHERE id = 'E1'", [], |r| r.get(0)).unwrap();
        assert_eq!(flags, "[\"ui_rubric\"]", "flags survive the rebuild");
        store
            .conn
            .execute_batch(
                "INSERT INTO evidence (id, work_id, kind, ok, created_by, created_at) VALUES \
                 ('E2', 'ITEM-1', 'pre_merge_e2e', 1, 'owner', '2026-11-03T10:00:00.000Z'), \
                 ('E3', 'ITEM-1', 'review_eval', 1, 'owner', '2026-11-03T10:00:00.000Z')",
            )
            .unwrap();
        assert!(cols(&store, "lock").iter().any(|c| c == "pr"));
        let rollback: String = store.conn.query_row("SELECT rollback FROM release", [], |r| r.get(0)).unwrap();
        assert_eq!(rollback, "{}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_v4_database_an_older_binary_reopened_opens_again() {
        let store = migrated_from(3);
        let path = store.path().to_path_buf();
        drop(store);
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 3).unwrap();
        drop(conn);
        let again = SqliteStore::open(&path).unwrap();
        assert_eq!(again.schema_version().unwrap(), SCHEMA_VERSION);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_v5_database_an_older_binary_reopened_opens_again() {
        for older in [3, 4] {
            let store = migrated_from(4);
            let path = store.path().to_path_buf();
            drop(store);
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", older).unwrap();
            drop(conn);
            let again = SqliteStore::open(&path).unwrap();
            assert_eq!(again.schema_version().unwrap(), SCHEMA_VERSION, "v{older}");
            assert!(cols(&again, "comment").iter().any(|c| c == "mirror_error"), "v{older}");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn a_v6_database_an_older_binary_reopened_opens_again() {
        for older in [3, 4, 5] {
            let store = migrated_from(5);
            let path = store.path().to_path_buf();
            drop(store);
            let conn = Connection::open(&path).unwrap();
            conn.pragma_update(None, "user_version", older).unwrap();
            drop(conn);
            let again = SqliteStore::open(&path).unwrap();
            assert_eq!(again.schema_version().unwrap(), SCHEMA_VERSION, "v{older}");
            assert!(cols(&again, "work").iter().any(|c| c == "horizon"), "v{older}");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn a_v6_gate_the_sync_opened_waits_on_review_after_the_upgrade() {
        let store = migrated_from(5);
        let path = store.path().to_path_buf();
        drop(store);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "INSERT INTO decision (id, num, kind, what, ask, unblocks, gate_for, asked_by, opened_at) VALUES \
             ('D-1', 1, 'approval', 'Merge gate: app#1 changes billing paths', 'a', 'u', 'merge', 'service:gh', '2026-11-03T10:00:00.000Z'), \
             ('D-2', 2, 'approval', 'Approve the copy', 'a', 'u', 'merge', 'owner', '2026-11-03T10:00:00.000Z'), \
             ('D-3', 3, 'decision', 'Pick a day', 'a', 'u', NULL, 'service:gh', '2026-11-03T10:00:00.000Z');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 6).unwrap();
        drop(conn);
        let mut again = SqliteStore::open(&path).unwrap();
        let mut stage = |id: &str| again.read(|r| r.decision(id)).unwrap().unwrap().stage;
        assert_eq!(stage("D-1").as_deref(), Some("awaiting_review"));
        assert_eq!((stage("D-2"), stage("D-3")), (None, None), "only gates the sync opened have a stage");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_v9_database_gains_stages_and_asks_for_one_replay() {
        let store = migrated_from(9);
        let path = store.path().to_path_buf();
        assert!(cols(&store, "work").iter().any(|c| c == "stage_cause"));
        assert!(!cols(&store, "pr_link").is_empty());
        let mut store = store;
        assert_eq!(store.read(|r| r.meta(REPLAY_KEY)).unwrap().as_deref(), Some("v10"));
        store.write(|tx| tx.set_meta(REPLAY_KEY, "")).unwrap();
        drop(store);
        let conn = Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", 9).unwrap();
        drop(conn);
        let mut again = SqliteStore::open(&path).unwrap();
        assert_eq!(
            again.read(|r| r.meta(REPLAY_KEY)).unwrap().as_deref(),
            Some(""),
            "the columns exist: no second replay"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_v11_database_gains_deploy_audits_flags_and_answer_provenance() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v11-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE evidence; ALTER TABLE decision DROP COLUMN answer_from;
             CREATE TABLE evidence (id TEXT PRIMARY KEY, work_id TEXT NOT NULL REFERENCES work (id), run_id TEXT,
               proof_n INTEGER, kind TEXT NOT NULL CHECK (kind IN ('test', 'ci', 'review', 'qa_deploy', 'qa_verified',
               'release', 'screenshot', 'manual')), revision TEXT, ref TEXT, body_md TEXT NOT NULL DEFAULT '',
               ok INTEGER NOT NULL, created_by TEXT NOT NULL, created_at TEXT NOT NULL);
             CREATE INDEX evidence_work ON evidence (work_id, created_at);
             INSERT INTO actor (id, kind) VALUES ('owner', 'human');
             INSERT INTO work (id, num, title, type, created_by, created_at) VALUES ('ITEM-1', 1, 't', 'feature', 'owner',
               '2026-11-03T10:00:00.000Z');
             INSERT INTO evidence (id, work_id, kind, ok, created_by, created_at) VALUES ('E1', 'ITEM-1', 'review', 1,
               'agent:main', '2026-11-03T10:00:00.000Z');
             INSERT INTO event (id, ts, type, actor_id, decision_id, data, source) VALUES ('V1',
               '2026-11-03T10:00:00.000Z', 'decision.reviewed', 'agent:main', 'D-1',
               '{\"head\": \"abcdef1234\", \"ok\": true, \"via\": \"evidence\", \"evidence\": \"E1\"}', 'cli');",
        )
        .unwrap();
        conn.pragma_update(None, "user_version", 11).unwrap();
        drop(conn);
        let mut store = SqliteStore::open(&path).unwrap();
        assert!(cols(&store, "evidence").iter().any(|c| c == "flags"));
        assert!(cols(&store, "decision").iter().any(|c| c == "answer_from"));
        let e = store.read(|r| r.evidence_item("E1")).unwrap().unwrap();
        assert_eq!((e.revision.as_deref(), e.flags.len()), (Some("abcdef1234"), 0), "kept, with the head its gate saw");
        assert_eq!(store.read(|r| r.meta(REPLAY_KEY)).unwrap().as_deref(), Some("v13"));
        store
            .write(|tx| {
                let mut audit = e.clone();
                audit.id = "E2".into();
                audit.kind = EvidenceKind::DeployAudit;
                tx.insert_evidence(&audit)
            })
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_v10_database_gains_the_feed_and_asks_for_one_replay() {
        let dir = std::env::temp_dir().join(format!("loom-migrate-v10-feed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        drop(SqliteStore::open(&path).unwrap());
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DROP TABLE feed_work; DROP TABLE feed;").unwrap();
        conn.pragma_update(None, "user_version", 10).unwrap();
        drop(conn);
        let mut store = SqliteStore::open(&path).unwrap();
        assert!(!cols(&store, "feed").is_empty());
        assert_eq!(store.read(|r| r.meta(REPLAY_KEY)).unwrap().as_deref(), Some("v11"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_replay_records_the_stage_history_a_log_from_before_stages_lacks() {
        use crate::domain::event::ty;
        use crate::domain::ops;
        let dir = std::env::temp_dir().join(format!("loom-stage-history-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut store = SqliteStore::open(&dir.join("loom.db")).unwrap();
        let cfg = crate::config::Config::parse(crate::config::TEST_CONFIG, "test").unwrap();
        let ctx = ops::Ctx {
            cfg: &cfg,
            now: "2026-11-03T10:00:00Z".parse().unwrap(),
            actor: ops::self_actor(&cfg),
            session_id: None,
            run_id: None,
            source: Source::Cli,
            grant: None,
            on_behalf_of: None,
        };
        store
            .write(|tx| {
                tx.upsert_actor(&ctx.actor)?;
                let input = crate::domain::input::WorkCreate {
                    title: "A".into(),
                    kind: Some(WorkType::Feature),
                    horizon: Some(Horizon::Now),
                    ..Default::default()
                };
                let id = ops::work::create(tx, &ctx, &input)?.work.id;
                ops::emit(tx, &ctx, ctx.event(ty::GIT_PUSH).work(Some(&id)).subject("item-1-a"))?;
                Ok(())
            })
            .unwrap();
        let count = |store: &mut SqliteStore| {
            store
                .read(|r| r.events(&EventQuery { kinds: vec![ty::WORK_STAGE_CHANGED.into()], ..Default::default() }))
                .unwrap()
        };
        assert_eq!(count(&mut store).len(), 1);
        // A log from before stage changes were recorded.
        store.conn.execute("DELETE FROM event WHERE type = 'work.stage_changed'", []).unwrap();
        store.write(|tx| ops::rebuild::rebuild(tx, &ctx)).unwrap();
        let replayed = count(&mut store);
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].data["replayed"], true);
        assert_eq!(replayed[0].data["to"], "building");
        assert_eq!(replayed[0].ts.to_string(), "2026-11-03T10:00:00.000Z", "at the fact's time");
        store.write(|tx| ops::rebuild::rebuild(tx, &ctx)).unwrap();
        assert_eq!(count(&mut store).len(), 1, "a second replay finds the history it recorded");
        let stage_lines =
            store.read(|r| r.feed(&FeedQuery { kinds: vec!["stage".into()], ..Default::default() })).unwrap();
        assert_eq!(stage_lines.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn older_databases_gain_the_new_columns_and_tables() {
        for v in [1, 2, 3, 4, 5, 6, 7] {
            let store = migrated_from(v);
            assert!(cols(&store, "decision").iter().any(|c| c == "answered_grant"), "v{v}");
            assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
            let pr = cols(&store, "pr");
            assert!(pr.iter().any(|c| c == "base") && pr.iter().any(|c| c == "detail"), "v{v}: {pr:?}");
            assert!(cols(&store, "session").iter().any(|c| c == "name"), "v{v}");
            for t in ["gh_issue", "deploy", "commit_tag", "claim", "issue_link", "gh_thread"] {
                assert!(!cols(&store, t).is_empty(), "v{v}: {t}");
            }
            assert!(cols(&store, "comment").iter().any(|c| c == "mirror_state"), "v{v}");
            let work = cols(&store, "work");
            assert!(work.iter().any(|c| c == "horizon") && work.iter().any(|c| c == "plan_rank"), "v{v}");
            assert!(!cols(&store, "area_claim").is_empty(), "v{v}");
            let decision = cols(&store, "decision");
            assert!(decision.iter().any(|c| c == "stage") && decision.iter().any(|c| c == "reviewed_head"), "v{v}");
            assert!(!cols(&store, "mistake").is_empty() && !cols(&store, "mistake_note").is_empty(), "v{v}");
            let _ = std::fs::remove_dir_all(store.path().parent().unwrap());
        }
    }

    /// A fresh database in a folder of its own, removed by the caller.
    fn scratch(name: &str) -> SqliteStore {
        let dir = std::env::temp_dir().join(format!("loom-item566-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        SqliteStore::open(&dir.join("loom.db")).unwrap()
    }

    fn add(tx: &mut dyn Tx, n: usize, kind: &str, session: &str, ts: &str) {
        let ev = NewEvent::new(kind, "owner", Source::Hook).session(Some(session));
        tx.insert_event(&ev, &format!("ev-{n}"), ts.parse().unwrap()).unwrap();
    }

    #[test]
    fn a_session_window_holds_its_events_in_time_whatever_their_order() {
        let mut store = scratch("window");
        store
            .write(|tx| {
                add(tx, 1, "tool.bash", "s1", "2026-01-01T10:00:00Z");
                add(tx, 2, "tool.bash", "s1", "2026-01-01T12:00:00Z");
                // Written later with an older time (an import): still in the window, still newest by seq.
                add(tx, 3, "tool.bash", "s1", "2026-01-01T11:00:00Z");
                add(tx, 4, "tool.bash", "s2", "2026-01-01T12:30:00Z");
                add(tx, 5, "test.ran", "s1", "2026-01-01T12:40:00Z");
                Ok(())
            })
            .unwrap();
        let q = |limit| EventQuery {
            session_id: Some("s1".into()),
            kinds: vec!["tool.bash".into()],
            since: Some("2026-01-01T10:30:00Z".parse().unwrap()),
            newest_first: true,
            limit,
            ..Default::default()
        };
        let ids = |es: Vec<Event>| es.into_iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(store.read(|r| r.events(&q(Some(10)))).map(ids).unwrap(), ["ev-3", "ev-2"]);
        assert_eq!(store.read(|r| r.events(&q(Some(1)))).map(ids).unwrap(), ["ev-3"]);
        let empty = EventQuery { since: Some("2026-01-02T00:00:00Z".parse().unwrap()), ..q(None) };
        assert!(store.read(|r| r.events(&empty)).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(store.path().parent().unwrap());
    }

    #[test]
    fn a_read_answers_a_repeated_query_from_its_first_answer_and_the_next_read_sees_new_writes() {
        let mut store = scratch("memo");
        store
            .write(|tx| {
                add(tx, 1, "tool.bash", "s1", "2026-01-01T10:00:00Z");
                Ok(())
            })
            .unwrap();
        let q = EventQuery { session_id: Some("s1".into()), ..Default::default() };
        let (a, b) = store.read(|r| Ok((r.events(&q)?, r.events(&q)?))).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a, b);
        store
            .write(|tx| {
                add(tx, 2, "tool.bash", "s1", "2026-01-01T10:01:00Z");
                Ok(())
            })
            .unwrap();
        assert_eq!(store.read(|r| r.events(&q)).unwrap().len(), 2);
        // A write reads what it wrote, never an earlier answer.
        let seen = store
            .write(|tx| {
                let before = tx.events(&q)?.len();
                add(tx, 3, "tool.bash", "s1", "2026-01-01T10:02:00Z");
                Ok((before, tx.events(&q)?.len()))
            })
            .unwrap();
        assert_eq!(seen, (2, 3));
        let _ = std::fs::remove_dir_all(store.path().parent().unwrap());
    }

    // A long answer is copied into the memo only when its query comes again; a small one at once.
    #[test]
    fn the_memo_keeps_a_long_answer_only_once_it_is_asked_again() {
        let store = scratch("memo-repeat");
        let seen = Memo::default();
        let tx = SqliteTx { c: &store.conn, seen: Some(&seen), viewer: None, filtered: true };
        let reads = std::cell::Cell::new(0);
        let ask = |key: &str, rows: usize| {
            tx.memo(
                || key.to_string(),
                || {
                    reads.set(reads.get() + 1);
                    Ok(vec![0u8; rows])
                },
            )
            .unwrap()
        };
        let long = MEMO_SMALL + 1;
        assert_eq!(ask("long", long).len(), long);
        assert!(seen.borrow().get("long").is_some_and(|v| v.is::<AskedOnce>()), "the first long answer is not copied");
        ask("long", long);
        ask("long", long);
        assert_eq!(reads.get(), 2, "read on the first and second ask, kept from then on");
        ask("small", 3);
        ask("small", 3);
        assert_eq!(reads.get(), 3, "a small answer is kept at once");
        let _ = std::fs::remove_dir_all(store.path().parent().unwrap());
    }

    #[test]
    fn a_read_connection_sees_every_commit_and_refuses_to_write() {
        let mut store = scratch("reader");
        let mut reader = SqliteStore::open_reader(store.path()).unwrap();
        assert_eq!(reader.read(|r| r.last_seq()).unwrap(), 0);
        store
            .write(|tx| {
                add(tx, 1, "tool.bash", "s1", "2026-01-01T10:00:00Z");
                Ok(())
            })
            .unwrap();
        assert_eq!(reader.read(|r| r.last_seq()).unwrap(), 1);
        let ev = NewEvent::new("tool.bash", "owner", Source::Hook).session(Some("s1"));
        assert!(reader.write(|tx| tx.insert_event(&ev, "ev-2", "2026-01-01T10:01:00Z".parse().unwrap())).is_err());
        assert_eq!(store.read(|r| r.last_seq()).unwrap(), 1);
        let _ = std::fs::remove_dir_all(store.path().parent().unwrap());
    }

    #[test]
    fn a_cached_statement_is_planned_once_however_its_values_change() {
        let store = scratch("plan");
        let sql = "SELECT count(*) FROM event WHERE subject = ? AND +type = 'tool.bash'";
        for v in ["a", "b", "c", "d"] {
            let mut st = store.conn.prepare_cached(sql).unwrap();
            let _: i64 = st.query_row([v], |r| r.get(0)).unwrap();
        }
        let st = store.conn.prepare_cached(sql).unwrap();
        assert_eq!(st.get_status(rusqlite::StatementStatus::RePrepare), 0);
        let _ = std::fs::remove_dir_all(store.path().parent().unwrap());
    }

    fn busy_store(name: &str) -> SqliteStore {
        let dir = std::env::temp_dir().join(format!("loom-busy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        SqliteStore::open(&dir.join("loom.db")).unwrap()
    }

    /// Holds the write lock of `path` from another loom store, on its own thread, for `held`.
    fn hold_lock(path: &Path, held: Duration) -> std::thread::JoinHandle<()> {
        let mut holder = SqliteStore::open(path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            holder
                .write(|_| {
                    tx.send(()).unwrap();
                    std::thread::sleep(held);
                    Ok(())
                })
                .unwrap();
        });
        rx.recv().unwrap();
        t
    }

    /// A write waits out a lock held for less than its budget, trying again with backoff.
    #[test]
    fn a_write_waits_out_a_briefly_held_lock() {
        let mut store = busy_store("brief");
        let path = store.path().to_path_buf();
        let holder = hold_lock(&path, Duration::from_millis(300));
        let start = Instant::now();
        store.write(|tx| tx.set_meta("busy.test", "1")).unwrap();
        assert!(start.elapsed() >= Duration::from_millis(250), "it waited for the lock");
        holder.join().unwrap();
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// Past its budget a write fails as busy (exit 75), naming the loom process that holds the lock and its op.
    #[test]
    fn a_write_busy_past_its_budget_names_the_holder() {
        let mut store = busy_store("held");
        store.busy_budget = Duration::from_millis(200);
        let path = store.path().to_path_buf();
        let holder = hold_lock(&path, Duration::from_millis(1500));
        let start = Instant::now();
        let e = store.write(|tx| tx.set_meta("busy.test", "1")).unwrap_err();
        let waited = start.elapsed();
        assert!(waited >= Duration::from_millis(200) && waited < Duration::from_secs(1), "{waited:?}");
        assert_eq!(e.exit, 75, "{e:?}");
        let held_by = format!("(held by pid {}, loom", std::process::id());
        assert!(
            e.message.starts_with("loom's database stayed busy for 200ms ") && e.message.contains(&held_by),
            "{e:?}"
        );
        assert!(e.message.contains("sqlite.rs:") && e.message.ends_with(": retry"), "the op names its line: {e:?}");
        holder.join().unwrap();
        assert!(Holder::new(&path).named().is_none(), "a released lock names no holder");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A write that panics still clears its holder mark, so the next busy failure doesn't name this process.
    #[test]
    fn a_panic_inside_a_write_clears_the_holder_mark() {
        let mut store = busy_store("panic");
        let path = store.path().to_path_buf();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            store.write(|_| -> Result<()> { panic!("inside a write") })
        }));
        assert!(panicked.is_err());
        assert!(Holder::new(&path).named().is_none(), "the mark was cleared on unwind");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// A write transaction over 50 ms is logged beside the database with its op; a quick one is not.
    #[test]
    fn a_slow_write_is_logged_with_its_op() {
        let mut store = busy_store("slow");
        let log = PathBuf::from(format!("{}-slow.log", store.path().display()));
        store.write(|tx| tx.set_meta("busy.test", "1")).unwrap();
        assert!(!log.exists(), "a quick write is not logged");
        store
            .write(|tx| {
                std::thread::sleep(Duration::from_millis(80));
                tx.set_meta("busy.test", "2")
            })
            .unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains(&format!("pid {} held ", std::process::id())) && text.contains("sqlite.rs:"), "{text}");
        let _ = std::fs::remove_dir_all(store.path().parent().unwrap());
    }
}
