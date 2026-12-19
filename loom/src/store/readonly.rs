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

/// Whether a database is open in a live loom: SQLite keeps its write-ahead log (`-wal`) beside it while it is.
pub fn live(path: &Path) -> bool {
    sidecar(path, "-wal").exists()
}

fn sidecar(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// A connection that reads `path` and changes nothing on disk, neither the database nor any file beside it. A
/// database no loom has open is read as unchanging (`immutable=1`), so SQLite creates no `-wal` or `-shm`; one a live
/// loom has open is read through its log with the shared-memory index opened read-only (`readonly_shm=1`), so this
/// reader writes no lock marks into it either. A live database without its index is refused: SQLite would create one.
/// A link is followed once, first: the sidecars checked and the file opened are the real database's.
pub fn untouched(path: &Path) -> Result<Connection> {
    let path = &real_file(path)?;
    let live = live(path);
    if live && !sidecar(path, "-shm").exists() {
        return Err(Error::usage(format!(
            "{} is open in a loom without its shared-memory file; read a copy (`loom db backup <file>`)",
            path.display()
        )));
    }
    let mode = if live { "mode=ro&readonly_shm=1" } else { "mode=ro&immutable=1" };
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(format!("file:{}?{mode}", uri_path(path)), flags).map_err(internal)?;
    conn.pragma_update(None, "query_only", true).map_err(internal)?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(internal)?;
    Ok(conn)
}

/// The database file `path` names, links resolved: what both the sidecar checks and the open use.
pub fn real_file(path: &Path) -> Result<std::path::PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(p) if p.is_file() => Ok(p),
        _ => Err(Error::usage(format!("{} is no file", path.display()))),
    }
}

/// `path` as a `file:` URI's path: `/` separators (on Windows, its backslashes and verbatim prefix too), every byte
/// but letters, digits and `/-._~` percent-encoded. A Unix name's backslash is a character and stays one.
fn uri_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    let s = if cfg!(windows) { s.trim_start_matches(r"\\?\").replace('\\', "/") } else { s.into_owned() };
    let s = if !s.starts_with('/') && path.is_absolute() { format!("/{s}") } else { s };
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A query's rows as objects by column name (at most its limit), the column names in order, and how many rows it
/// had in all: counted up to `COUNT_MAX`, and `more` says there were still others.
#[derive(Debug)]
pub struct Table {
    pub rows: Vec<Map<String, Value>>,
    pub columns: Vec<String>,
    pub total: usize,
    pub more: bool,
}

/// How many rows past its limit a query is read for, only to count them: one with no end still ends here.
const COUNT_MAX: usize = 10_000;

/// The pragmas an agent's query may run: each describes the schema and none reads a row or sets anything.
const SCHEMA_PRAGMAS: &[&str] =
    &["table_info", "table_xinfo", "table_list", "index_list", "index_info", "index_xinfo", "foreign_key_list"];

/// Tables an agent's query may not read: they hold room text whose desk filter lives in loom, not in SQL. `event`
/// is read only through the filtered view of the same name.
const RAW_TABLES: &[&str] = &["event", "mailbox", "feed", "inbox_count", "run_activity"];
/// And every table derived from them under their name: `event_fts` and its FTS5 shadow
/// tables (`event_fts_data` holds each word), `event_archive`, the search index. A new table that copies message
/// text must be named so too (tests/room.rs `r1_d_s1_…` searches every column of every table).
const RAW_PREFIXES: &[&str] = &["event_", "mailbox_", "feed_", "search_"];

fn raw(table: &str) -> bool {
    RAW_TABLES.contains(&table) || RAW_PREFIXES.iter().any(|p| table.starts_with(p))
}

/// `query` for an agent's session: `event` is a temp copy without the events it may not read (`hidden`, as
/// `store::Viewer` computes them: other sessions' desks, held team envelopes), and SQLite's authorizer refuses any
/// read of the raw tables that hold room text.
/// What an agent's process may not read, as judged at one moment: the events it may not read among those that
/// existed then (`seqs`), and the newest event that existed then (`upto`). An event committed after
/// the judgment has not been judged, so the agent's copy leaves out everything after `upto` too.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hidden {
    pub seqs: Vec<i64>,
    pub upto: i64,
}

/// The newest event's seq now (0 with none): taken before a judgment, it bounds what the judgment saw.
pub fn max_seq(path: &Path) -> Result<i64> {
    let conn = open(path)?;
    conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM event", [], |r| r.get(0)).map_err(internal)
}

/// The judgment for an agent's process: of the events of `kinds` up to `upto`, those its filtered read (`seen`) left
/// out. `upto` must be taken before the filtered read, so every event up to it was there to be judged.
pub fn hidden(path: &Path, kinds: &[String], seen: &std::collections::BTreeSet<i64>, upto: i64) -> Result<Hidden> {
    let placeholders = vec!["?"; kinds.len()].join(",");
    let mut params: Vec<String> = kinds.to_vec();
    params.push(upto.to_string());
    let table = query(
        path,
        &format!("SELECT seq FROM event WHERE type IN ({placeholders}) AND seq <= CAST(? AS INTEGER)"),
        &params,
        usize::MAX,
    )?;
    let seqs =
        table.rows.iter().filter_map(|r| r.get("seq").and_then(Value::as_i64)).filter(|s| !seen.contains(s)).collect();
    Ok(Hidden { seqs, upto })
}

pub fn query_as_agent(path: &Path, sql: &str, hidden: &Hidden, limit: usize) -> Result<Table> {
    let mut conn = open_unfiltered(path)?;
    conn.execute_batch("CREATE TEMP TABLE desk_hidden (seq INTEGER PRIMARY KEY)").map_err(internal)?;
    {
        let mut ins = conn.prepare("INSERT INTO temp.desk_hidden (seq) VALUES (?)").map_err(internal)?;
        for s in &hidden.seqs {
            ins.execute([s]).map_err(internal)?;
        }
    }
    // The rows an agent may read are copied into a temp table before its SQL runs, so
    // the authorizer below can deny every read of the raw table with no exception a caller could name its way into.
    // Only events the judgment saw (`upto`), less those it hid.
    conn.execute_batch(&format!(
        "CREATE TEMP TABLE event AS SELECT * FROM main.event WHERE seq <= {} AND seq NOT IN (SELECT seq FROM \
         temp.desk_hidden)",
        hidden.upto
    ))
    .map_err(internal)?;
    conn.pragma_update(None, "query_only", true).map_err(internal)?;
    // CER-561 review r2/r3 (F-44, F-79): the filter is enforced by SQLite as each statement is prepared, whatever
    // its spelling (`"MAIN".event`, `[main].[event]`, a comment, a CTE or subquery, one named `event`): the raw event,
    // mailbox, feed and search tables are never read; the filtered copy (`temp.event`), the other tables, the
    // schema pragmas, and nothing but reading.
    let denied = std::sync::Arc::new(std::sync::Mutex::new(None::<Denied>));
    let seen = denied.clone();
    conn.authorizer(Some(move |ctx: rusqlite::hooks::AuthContext<'_>| {
        let (verdict, why) = agent_access(&ctx);
        if let (Some(why), Ok(mut first)) = (why, seen.lock()) {
            first.get_or_insert(why);
        }
        verdict
    }))
    .map_err(internal)?;
    run_query(&conn, sql, &[], limit).map_err(|e| {
        let why = denied.lock().ok().and_then(|mut d| d.take());
        match why {
            Some(Denied::Raw) => Error::refused(
                "an agent's `loom db query` reads `event` only through loom's filter (other sessions' desks and \
                 held team messages left out), and can't read the mailbox, feed or search tables: read the room \
                 with `loom room`",
            ),
            Some(Denied::Other(what)) => Error::refused(format!(
                "an agent's `loom db query` only reads: {what} is refused. The schema pragmas ({}) run, and `loom db \
                 schema [table]` prints the tables",
                SCHEMA_PRAGMAS.join(", ")
            )),
            None => e,
        }
    })
}

/// Why the authorizer refused an agent's statement: a raw table's read, or another action.
#[derive(Debug)]
enum Denied {
    Raw,
    Other(String),
}

/// What an agent's read connection may do (`query_as_agent`), and why not when it may not.
fn agent_access(ctx: &rusqlite::hooks::AuthContext<'_>) -> (rusqlite::hooks::Authorization, Option<Denied>) {
    use rusqlite::hooks::{AuthAction, Authorization};
    let allow = (Authorization::Allow, None);
    let deny = |why: Denied| (Authorization::Deny, Some(why));
    match ctx.action {
        AuthAction::Select | AuthAction::Function { .. } | AuthAction::Recursive => allow,
        AuthAction::Pragma { pragma_name, .. } => {
            if SCHEMA_PRAGMAS.contains(&pragma_name.to_ascii_lowercase().as_str()) {
                allow
            } else {
                deny(Denied::Other(format!("`PRAGMA {pragma_name}`")))
            }
        }
        // A read of no column carries no text: `count(*)`, which SQLite runs on the table with no schema named. It
        // tells a raw table's row count at most; any column, a `WHERE` too, is a named read and denied below.
        AuthAction::Read { column_name: "", .. } => allow,
        AuthAction::Read { table_name, .. } => match ctx.database_name.unwrap_or("") {
            "temp" => allow,
            "main" if raw(table_name) => deny(Denied::Raw),
            "main" => allow,
            db => deny(Denied::Other(format!("reading `{db}.{table_name}`"))),
        },
        action => deny(Denied::Other(format!("{action:?}"))),
    }
}

fn open_unfiltered(path: &Path) -> Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).map_err(internal)?;
    conn.busy_timeout(std::time::Duration::from_secs(5)).map_err(internal)?;
    Ok(conn)
}

/// One statement's rows (at most `limit`); a statement that would write is refused.
pub fn query(path: &Path, sql: &str, params: &[String], limit: usize) -> Result<Table> {
    let conn = open(path)?;
    run_query(&conn, sql, params, limit)
}

fn run_query(conn: &Connection, sql: &str, params: &[String], limit: usize) -> Result<Table> {
    let bad = |e: rusqlite::Error| Error::usage(format!("query: {e}"));
    let mut stmt = conn.prepare(sql).map_err(bad)?;
    if !stmt.readonly() {
        return Err(Error::refused("loom db query only reads: write through `loom` commands"));
    }
    let columns: Vec<String> = stmt.column_names().map(str::to_string).collect();
    let mut rows = stmt.query(rusqlite::params_from_iter(params.iter())).map_err(bad)?;
    let mut out = Vec::new();
    let (mut total, mut more) = (0, false);
    while let Some(row) = rows.next().map_err(bad)? {
        if total >= limit.max(COUNT_MAX) {
            more = true;
            break;
        }
        total += 1;
        if out.len() >= limit {
            continue;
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
    Ok(Table { rows: out, columns, total, more })
}

/// The first column of the first row as a number, if any.
pub fn scalar(path: &Path, sql: &str, params: &[String]) -> Result<Option<f64>> {
    let t = query(path, sql, params, 1)?;
    Ok(t.rows.first().and_then(|r| t.columns.first().and_then(|c| r.get(c))).and_then(Value::as_f64))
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

    #[cfg(unix)]
    #[test]
    fn a_unix_backslash_stays_part_of_the_name() {
        assert_eq!(uri_path(Path::new("/d/a\\b c.db")), "/d/a%5Cb%20c.db");
    }

    #[test]
    fn a_query_reads_and_never_writes() {
        let dir = std::env::temp_dir().join(format!("loom-db-query-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        let w = Connection::open(&path).unwrap();
        w.execute_batch("create table t (a integer, b text); insert into t values (1, 'x'), (2, 'y');").unwrap();
        drop(w);
        let t = query(&path, "select a, b from t order by a", &[], 1).unwrap();
        assert_eq!(t.columns, ["a", "b"]);
        assert_eq!((t.rows.len(), t.total, t.more), (1, 2, false), "the limit holds, and the total counts every row");
        let endless = "with recursive c(x) as (select 1 union all select x + 1 from c) select x from c";
        let cut = query(&path, endless, &[], 5).unwrap();
        assert_eq!((cut.rows.len(), cut.total, cut.more), (5, COUNT_MAX, true), "the count stops at its bound");
        let all = query(&path, &format!("{endless} limit {COUNT_MAX}"), &[], 5).unwrap();
        assert_eq!((all.total, all.more), (COUNT_MAX, false), "exactly the bound is not more than it");
        assert_eq!(t.rows[0]["b"], "x");
        assert!(query(&path, "delete from t", &[], 10).is_err(), "a write is refused");
        assert_eq!(scalar(&path, "select count(*) from t where a >= ?1", &["2".into()]).unwrap(), Some(1.0));
        let copy = dir.join("copy.db");
        backup(&path, &copy).unwrap();
        assert!(backup(&path, &copy).is_err(), "never over an existing file");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An agent's query runs the schema pragmas, and a refusal names what was refused: the event filter only when
    /// a raw table was read.
    #[test]
    fn an_agent_reads_the_schema_and_a_refusal_names_its_cause() {
        let dir = std::env::temp_dir().join(format!("loom-db-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        let w = Connection::open(&path).unwrap();
        w.execute_batch(
            "create table event (seq integer primary key, type text, data text); create table t (a integer); \
             create index t_a on t (a); insert into event (type, data) values ('x', 'private words');",
        )
        .unwrap();
        drop(w);
        let hidden = Hidden { seqs: vec![], upto: 1 };
        for sql in ["PRAGMA table_info(t)", "pragma index_list('t')", "SELECT name FROM pragma_table_info('t')"] {
            let t = query_as_agent(&path, sql, &hidden, 10).unwrap_or_else(|e| panic!("{sql}: {}", e.message));
            assert!(!t.rows.is_empty(), "{sql}");
        }
        let raw = query_as_agent(&path, "SELECT data FROM main.event", &hidden, 10).unwrap_err();
        assert!(raw.message.contains("loom's filter"), "{}", raw.message);
        let other = query_as_agent(&path, "PRAGMA journal_mode", &hidden, 10).unwrap_err();
        assert!(
            other.message.contains("PRAGMA journal_mode") && !other.message.contains("filter"),
            "{}",
            other.message
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Whether the database at `path` has the meta row `key`, read without opening it for writes (a database with no
/// meta table has none).
pub fn has_meta(path: &Path, key: &str) -> Result<bool> {
    let conn = open(path)?;
    let tables: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = 'meta'", [], |r| r.get(0))
        .map_err(internal)?;
    if tables == 0 {
        return Ok(false);
    }
    let n: i64 = conn.query_row("SELECT count(*) FROM meta WHERE key = ?", [key], |r| r.get(0)).map_err(internal)?;
    Ok(n > 0)
}
