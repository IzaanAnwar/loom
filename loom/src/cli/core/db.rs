//! `loom db` (CER-485, B-8): the supported way to read and copy loom's database. The hooks refuse `sqlite3` on the
//! database with anything but `-readonly`, and agents kept needing a backup or a query; both go through here, on a
//! read-only connection.

use std::path::{Path, PathBuf};

use clap::Subcommand;
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::{Map, Value};

use crate::cli::app::{App, Out};
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum DbCmd {
    /// Copy the database, consistent while loom runs, to a new file (`VACUUM INTO`).
    Backup { file: PathBuf },
    /// Run one read-only SQL statement and print its rows (JSON with --json).
    Query {
        sql: String,
        /// At most this many rows.
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
}

fn read_only(path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(|e| Error::internal(e.to_string()))?;
    conn.pragma_update(None, "query_only", true).map_err(|e| Error::internal(e.to_string()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(|e| Error::internal(e.to_string()))?;
    Ok(conn)
}

pub fn run(app: &mut App, cmd: DbCmd) -> Result<Out> {
    let path = app.db.path().to_path_buf();
    match cmd {
        DbCmd::Backup { file } => {
            if file.exists() {
                return Err(Error::usage(format!("{} exists: back up to a new file", file.display())));
            }
            let conn = read_only(&path)?;
            conn.execute("VACUUM INTO ?1", [file.to_string_lossy()]).map_err(|e| Error::internal(e.to_string()))?;
            let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            let v = serde_json::json!({"file": file, "bytes": bytes});
            Out::new(&v, format!("backed up loom's database to {} ({bytes} bytes)", file.display()))
        }
        DbCmd::Query { sql, limit } => {
            let conn = read_only(&path)?;
            let (rows, columns) = query(&conn, &sql, limit)?;
            let text = std::iter::once(columns.join("\t"))
                .chain(rows.iter().map(|r| columns.iter().map(|c| cell(&r[c])).collect::<Vec<_>>().join("\t")))
                .collect::<Vec<_>>()
                .join("\n");
            Out::new(&rows, text)
        }
    }
}

fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// One statement's rows as objects by column name; a second statement or a write is refused.
/// Rows as objects by column name, and the column names in order.
type Rows = (Vec<Map<String, Value>>, Vec<String>);

fn query(conn: &Connection, sql: &str, limit: usize) -> Result<Rows> {
    let bad = |e: rusqlite::Error| Error::usage(format!("loom db query: {e}"));
    let mut stmt = conn.prepare(sql).map_err(bad)?;
    if !stmt.readonly() {
        return Err(Error::refused("loom db query only reads: write through `loom` commands"));
    }
    let columns: Vec<String> = stmt.column_names().map(str::to_string).collect();
    let mut rows = stmt.query([]).map_err(bad)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(bad)? {
        if out.len() >= limit {
            break;
        }
        let mut obj = Map::new();
        for (i, c) in columns.iter().enumerate() {
            let v = match row.get_ref(i).map_err(bad)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(n) => n.into(),
                ValueRef::Real(f) => f.into(),
                ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                ValueRef::Blob(b) => format!("<{} bytes>", b.len()).into(),
            };
            obj.insert(c.clone(), v);
        }
        out.push(obj);
    }
    Ok((out, columns))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_reads_and_never_writes() {
        let dir = std::env::temp_dir().join(format!("loom-db-query-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        let w = Connection::open(&path).unwrap();
        w.execute_batch("create table t (a integer, b text); insert into t values (1, 'x'), (2, 'y');").unwrap();
        drop(w);
        let conn = read_only(&path).unwrap();
        let (rows, cols) = query(&conn, "select a, b from t order by a", 1).unwrap();
        assert_eq!(cols, ["a", "b"]);
        assert_eq!(rows.len(), 1, "the limit holds");
        assert_eq!(rows[0]["b"], "x");
        assert!(query(&conn, "delete from t", 10).is_err(), "a write is refused");
        assert!(query(&conn, "insert into t values (3, 'z')", 10).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
