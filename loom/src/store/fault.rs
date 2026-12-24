//! Fault injection for tests: a store write that fails as a real store error would, so a test can show
//! what a caller does with one. Never called by loom itself.

use std::path::Path;

use rusqlite::Connection;

use crate::error::{Error, Result};

fn table_ok(table: &str) -> Result<&str> {
    if table.is_empty() || !table.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(Error::usage(format!("{table:?} is no table name")));
    }
    Ok(table)
}

/// From now on every insert into `table` of the database at `path` fails with a store error.
pub fn fail_inserts(path: &Path, table: &str) -> Result<()> {
    let t = table_ok(table)?;
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch(&format!(
        "CREATE TRIGGER loom_fault_{t} BEFORE INSERT ON {t} BEGIN SELECT RAISE(ABORT, 'injected fault'); END;"
    ))
    .map_err(|e| Error::internal(e.to_string()))
}

/// Ends `fail_inserts` on `table`.
pub fn clear(path: &Path, table: &str) -> Result<()> {
    let t = table_ok(table)?;
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch(&format!("DROP TRIGGER IF EXISTS loom_fault_{t};")).map_err(|e| Error::internal(e.to_string()))
}

/// Drops `table`, as a database an older binary left behind would lack it.
pub fn drop_table(path: &Path, table: &str) -> Result<()> {
    let t = table_ok(table)?;
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch(&format!("DROP TABLE {t};")).map_err(|e| Error::internal(e.to_string()))
}

/// Drops one column of `table`, as a table made before the column existed lacks it.
pub fn drop_column(path: &Path, table: &str, column: &str) -> Result<()> {
    let (t, c) = (table_ok(table)?, table_ok(column)?);
    let conn = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    conn.execute_batch(&format!("ALTER TABLE {t} DROP COLUMN {c};")).map_err(|e| Error::internal(e.to_string()))
}

/// Sets the database's schema version, as another loom binary that migrated it would have.
pub fn set_schema_version(path: &Path, version: i64) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.pragma_update(None, "user_version", version).map_err(|e| Error::internal(e.to_string()))
}

/// Moves one rollup row off what the log says, as a bug in keeping it would.
pub fn corrupt_rollup(path: &Path) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch("UPDATE activity_day SET events = events + 7 WHERE scope = 'all' AND day = (SELECT min(day) FROM activity_day);")
        .map_err(|e| Error::internal(e.to_string()))
}

/// Makes the database look like one from before the rollups (schema v21): their tables gone, the version back.
pub fn before_rollups(path: &Path) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch(
        "DROP TABLE work_activity; DROP TABLE run_activity; DROP TABLE activity_day; DROP TABLE stage_fact; \
         DROP TABLE stage_change; DROP TABLE inbox_count; DROP TABLE event_fts; DROP TABLE event_archive; \
         PRAGMA user_version = 21;",
    )
    .map_err(|e| Error::internal(e.to_string()))
}

/// Appends an event the way a binary from before the rollups (v21) still running beside the migration would: the row
/// only, no rollup kept, the version left as the migration set it. A copy of the newest event on `work_id`, with a
/// new id, `minutes` later.
pub fn older_writer_appends(path: &Path, work_id: &str, minutes: i64) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute(
        "INSERT INTO event (id, ts, type, actor_id, session_id, run_id, work_id, decision_id, subject, outcome, data, \
         source, notify) SELECT id || '-old', strftime('%Y-%m-%dT%H:%M:%fZ', ts, ?2 || ' minutes'), type, actor_id, \
         session_id, run_id, work_id, decision_id, subject, outcome, data, source, 0 FROM event WHERE work_id = ?1 \
         ORDER BY seq DESC LIMIT 1",
        rusqlite::params![work_id, minutes],
    )
    .map_err(|e| Error::internal(e.to_string()))?;
    Ok(())
}

/// Comment events as a binary from before the text in their payloads wrote them: `work.commented` with its excerpt
/// only, `comment.edited` with the comment id only.
pub fn legacy_comment_events(path: &Path) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch(
        "UPDATE event SET data = json_remove(data, '$.body') WHERE type IN ('work.commented', 'comment.edited');",
    )
    .map_err(|e| Error::internal(e.to_string()))
}

/// Marks every waiting room message delivered the way an older binary's `room ack` did: the row updated, no event,
/// no rollup kept.
pub fn legacy_deliver_all(path: &Path) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch("UPDATE event SET delivered_at = ts WHERE type = 'msg.received' AND delivered_at IS NULL;")
        .map_err(|e| Error::internal(e.to_string()))
}

/// Leaves a run's rollup row as an earlier build computed it (a desk file's name as its "doing") and drops the
/// rules marker, as a database from before the marker has it.
pub fn earlier_rules_row(path: &Path, run_id: &str) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    let stale =
        "UPDATE run_activity SET doing_kind = 'artefact.added', doing_subject = 'acme-plan.md' WHERE run_id = ?1";
    c.execute(stale, [run_id]).map_err(|e| Error::internal(e.to_string()))?;
    c.execute("DELETE FROM meta WHERE key = 'rollup.rules'", []).map(|_| ()).map_err(|e| Error::internal(e.to_string()))
}

/// Loses every label `loom work rekey` gave, as a store restored without that table's rows would.
pub fn clear_labels(path: &Path) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch("DELETE FROM work_label;").map_err(|e| Error::internal(e.to_string()))
}

/// Makes the database look like one from before labels (schema v25): no label table, the version back.
pub fn before_labels(path: &Path) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch("DROP TABLE work_label; PRAGMA user_version = 25;").map_err(|e| Error::internal(e.to_string()))
}

/// Gives item `from` the id `to` in its row and its events, as a store whose key was once configured in another
/// case created it (`item-1`).
pub fn set_item_id(path: &Path, from: &str, to: &str) -> Result<()> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch("PRAGMA foreign_keys = OFF;").map_err(|e| Error::internal(e.to_string()))?;
    for sql in ["UPDATE work SET id = ?2 WHERE id = ?1", "UPDATE event SET work_id = ?2 WHERE work_id = ?1"] {
        c.execute(sql, [from, to]).map_err(|e| Error::internal(e.to_string()))?;
    }
    Ok(())
}

/// Another connection's write lock on the database at `path`, held until the value is dropped.
pub struct WriteLock {
    _conn: Connection,
}

/// Takes the write lock of the database at `path` as another writer would, and holds it.
pub fn hold_write_lock(path: &Path) -> Result<WriteLock> {
    let c = Connection::open(path).map_err(|e| Error::internal(e.to_string()))?;
    c.execute_batch("BEGIN IMMEDIATE").map_err(|e| Error::internal(e.to_string()))?;
    Ok(WriteLock { _conn: c })
}
