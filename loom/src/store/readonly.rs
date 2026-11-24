//! Read-only access to loom's database file for the supported debugging and measuring commands (`loom db`, `loom kpi
//! v3`): a separate connection that can't write, so a query never changes the record.

use std::path::Path;

use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::{Map, Value};

use crate::error::{Error, Result};

fn internal(e: rusqlite::Error) -> Error {
    Error::internal(e.to_string())
}

pub fn open(path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(internal)?;
    conn.pragma_update(None, "query_only", true).map_err(internal)?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(internal)?;
    Ok(conn)
}

/// Rows as objects by column name, and the column names in order.
pub type Rows = (Vec<Map<String, Value>>, Vec<String>);

/// One statement's rows (at most `limit`); a statement that would write is refused.
pub fn query(path: &Path, sql: &str, params: &[String], limit: usize) -> Result<Rows> {
    let conn = open(path)?;
    let bad = |e: rusqlite::Error| Error::usage(format!("query: {e}"));
    let mut stmt = conn.prepare(sql).map_err(bad)?;
    if !stmt.readonly() {
        return Err(Error::refused("loom db query only reads: write through `loom` commands"));
    }
    let columns: Vec<String> = stmt.column_names().map(str::to_string).collect();
    let mut rows = stmt.query(rusqlite::params_from_iter(params.iter())).map_err(bad)?;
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

/// The first column of the first row as a number, if any.
pub fn scalar(path: &Path, sql: &str, params: &[String]) -> Result<Option<f64>> {
    let (rows, cols) = query(path, sql, params, 1)?;
    Ok(rows.first().and_then(|r| cols.first().and_then(|c| r.get(c))).and_then(Value::as_f64))
}

/// A consistent copy of the database into a new file (`VACUUM INTO`).
pub fn backup(path: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        return Err(Error::usage(format!("{} exists: back up to a new file", to.display())));
    }
    // VACUUM INTO writes only the new file; `query_only` would refuse it, the read-only open still holds.
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(internal)?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(internal)?;
    conn.execute("VACUUM INTO ?1", [to.to_string_lossy()]).map_err(internal)?;
    Ok(())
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
        let (rows, cols) = query(&path, "select a, b from t order by a", &[], 1).unwrap();
        assert_eq!(cols, ["a", "b"]);
        assert_eq!(rows.len(), 1, "the limit holds");
        assert_eq!(rows[0]["b"], "x");
        assert!(query(&path, "delete from t", &[], 10).is_err(), "a write is refused");
        assert_eq!(scalar(&path, "select count(*) from t where a >= ?1", &["2".into()]).unwrap(), Some(1.0));
        let copy = dir.join("copy.db");
        backup(&path, &copy).unwrap();
        assert!(backup(&path, &copy).is_err(), "never over an existing file");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
