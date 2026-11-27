//! Fault injection for tests (CER-561): a store write that fails as a real store error would, so a test can show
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
