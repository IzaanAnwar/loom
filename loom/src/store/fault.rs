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
