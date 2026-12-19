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
/// A link is followed once, first: the file opened and the sidecars checked are the real database's, and a sidecar
/// beside the link's own name is refused (`link_sidecars`).
pub fn untouched(path: &Path) -> Result<Connection> {
    let path = &linked_file(path)?;
    let live = live(path);
    if live && !sidecar(path, "-shm").exists() {
        return Err(Error::usage(format!(
            "{} is open in a loom without its shared-memory file; read a copy (`loom db backup <file>`)",
            path.display()
        )));
    }
    open_uri(path, if live { "mode=ro&readonly_shm=1" } else { "mode=ro&immutable=1" })
}

/// A finalized snapshot (a rollback-journal file with no `-wal`, `-shm` or `-journal` beside it, as `VACUUM INTO`
/// writes), read immutable: SQLite reads the one file and never opens, creates or locks anything beside it. A WAL
/// file, or one with sidecars, is refused: its last writes may sit in a sidecar, and opening it may touch them. A
/// link is followed once, first, as in `untouched`.
pub fn snapshot(path: &Path) -> Result<Connection> {
    let path = &linked_file(path)?;
    for suffix in SIDECARS {
        if sidecar(path, suffix).exists() {
            return Err(Error::usage(format!(
                "{} has a {suffix} file beside it, so it is no finalized snapshot: make one with `loom db backup \
                 <file>`",
                path.display()
            )));
        }
    }
    if is_wal_file(path)? {
        return Err(Error::usage(format!(
            "{} is in WAL mode, so it is no finalized snapshot: make one with `loom db backup <file>`",
            path.display()
        )));
    }
    open_uri(path, "mode=ro&immutable=1")
}

/// The files SQLite may keep beside a database.
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];

/// The one read-only open by `file:` URI that `untouched` and `snapshot` share, safe for every caller: `query_only`,
/// and no attaching another file. A read-only open alone still lets `VACUUM INTO` write a whole copy, and
/// `query_only` alone still lets it create an empty file; both attach their file first, which is refused as the
/// statement is prepared.
fn open_uri(path: &Path, query: &str) -> Result<Connection> {
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let uri = file_uri(path.as_os_str().as_encoded_bytes(), cfg!(windows))?;
    let mut conn = Connection::open_with_flags(format!("{uri}?{query}"), flags).map_err(internal)?;
    conn.pragma_update(None, "query_only", true).map_err(internal)?;
    conn.authorizer(Some(|ctx: AuthContext<'_>| match ctx.action {
        AuthAction::Attach { .. } => Authorization::Deny,
        _ => Authorization::Allow,
    }))
    .map_err(internal)?;
    Ok(conn)
}

/// The database file `path` names (`real_file`), refusing a sidecar beside the name given when that name is a link: a
/// writer that opened the database through the link (Windows doesn't resolve it) left its journal or log there, and
/// an open by the target's name would read past it. A sidecar that is the very file beside the target (the same name
/// in other letters on a case-insensitive disk) is the database's own.
pub fn linked_file(path: &Path) -> Result<std::path::PathBuf> {
    let real = real_file(path)?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let named = std::fs::canonicalize(dir).ok().zip(path.file_name()).map(|(d, name)| d.join(name));
    if named.as_deref() == Some(real.as_path()) {
        return Ok(real);
    }
    let foreign = |suffix: &str| {
        let beside = sidecar(path, suffix);
        beside.exists() && !same_file(&beside, &sidecar(&real, suffix))
    };
    match SIDECARS.into_iter().find(|suffix| foreign(suffix)) {
        Some(suffix) => Err(Error::usage(format!(
            "{} is a link with a {suffix} file beside it, left by a loom that opened the database through it; read a \
             copy (`loom db backup <file>`)",
            path.display()
        ))),
        None => Ok(real),
    }
}

/// Whether `a` and `b` are one file: the same device and inode on Unix, the same resolved path elsewhere.
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
    }
}

/// Whether the file's header says WAL: bytes 18 and 19 (write and read format) are 2 in WAL mode, 1 otherwise.
fn is_wal_file(path: &Path) -> Result<bool> {
    use std::io::Read as _;
    let mut header = [0u8; 20];
    let mut file = std::fs::File::open(path).map_err(|e| Error::usage(format!("{}: {e}", path.display())))?;
    file.read_exact(&mut header).map_err(|e| Error::usage(format!("{}: no SQLite database ({e})", path.display())))?;
    Ok(header[18] == 2 || header[19] == 2)
}

/// The database file `path` names, links resolved: what both the sidecar checks and the open use.
pub fn real_file(path: &Path) -> Result<std::path::PathBuf> {
    match std::fs::canonicalize(path) {
        Ok(p) if p.is_file() => Ok(p),
        _ => Err(Error::usage(format!("{} is no file", path.display()))),
    }
}

/// A path's bytes as the OS holds them (a Unix name that is not UTF-8 keeps its bytes) as the `file:` URI SQLite
/// opens: an absolute path under an empty authority (`file:///...`; a UNC share `file:////server/share/...`, which
/// SQLite hands Windows as `//server/share/...`), since SQLite refuses a host there and reads `file:name` as relative.
/// On Windows a verbatim path (`\\?\...`) loses its prefix, so Windows normalizes what SQLite opens; one that
/// normalizing would change is refused (`rewritten`).
fn file_uri(bytes: &[u8], windows: bool) -> Result<String> {
    if let Some(why) = windows.then(|| bytes.strip_prefix(br"\\?\")).flatten().and_then(rewritten) {
        return Err(Error::usage(format!(
            "{}: Windows would open another file under this name ({why}); rename it or open it by another path",
            String::from_utf8_lossy(bytes)
        )));
    }
    let path = encode_uri_path(bytes, windows);
    Ok(match path.starts_with('/') {
        true => format!("file://{path}"),
        false => format!("file:{path}"),
    })
}

/// What Windows' path normalization would change in a verbatim path's rest (`C:\...` or `UNC\server\...`), if
/// anything: a component ending in a dot or space (trimmed), a `.` or `..` component (folded), or a device name
/// (`NUL`, `COM1`, with or without an extension: the device opens instead).
fn rewritten(rest: &[u8]) -> Option<&'static str> {
    const DEVICES: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];
    for part in rest.split(|&b| b == b'\\' || b == b'/') {
        if part == b"." || part == b".." {
            return Some("a . or .. folder is folded");
        }
        if matches!(part.last(), Some(b'.' | b' ')) {
            return Some("a trailing dot or space is trimmed");
        }
        let stem = part.split(|&b| b == b'.').next().unwrap_or_default().to_ascii_uppercase();
        let numbered = |prefix: &[u8]| stem.len() == 4 && stem.starts_with(prefix) && (b'1'..=b'9').contains(&stem[3]);
        if DEVICES.iter().any(|d| stem == d.as_bytes()) || numbered(b"COM") || numbered(b"LPT") {
            return Some("a device name opens the device");
        }
    }
    None
}

/// A path's bytes as a `file:` URI's path: every byte but letters, digits and `/-._~:` percent-encoded, so `?`, `#`
/// and `%` stay part of the name. On Windows the verbatim prefix goes (`\\?\C:\...` is `C:\...`, `\\?\UNC\server\...`
/// is `\\server\...`), backslashes become `/`, and a drive path gains a leading `/` (`/C:/...`); on Unix a backslash is a
/// character and stays one.
fn encode_uri_path(bytes: &[u8], windows: bool) -> String {
    let share;
    let bytes = match windows.then(|| bytes.strip_prefix(br"\\?\")).flatten() {
        Some(rest) => match rest.strip_prefix(br"UNC\") {
            Some(unc) => {
                share = [br"\\".as_slice(), unc].concat();
                share.as_slice()
            }
            None => rest,
        },
        None => bytes,
    };
    let mut out = String::with_capacity(bytes.len() + 1);
    if windows && bytes.get(1) == Some(&b':') {
        out.push('/');
    }
    for &b in bytes {
        match b {
            b'\\' if windows => out.push('/'),
            b if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) => out.push(b as char),
            b => out.push_str(&format!("%{b:02X}")),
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

    /// A path's bytes become the whole `file:` URI SQLite opens: an absolute path under an empty authority
    /// (`file:///...`), so a UNC share keeps its two leading slashes (`file:////server/share/...`) and never reads as
    /// an authority SQLite refuses or as a path relative to the working directory.
    #[test]
    fn a_path_becomes_a_file_uri_byte_for_byte() {
        let unix: &[(&[u8], &str)] = &[
            (b"/d/loom.db", "file:///d/loom.db"),
            (b"/d/a b.db", "file:///d/a%20b.db"),
            (b"/d/a?b#c%d.db", "file:///d/a%3Fb%23c%25d.db"),
            (b"/d/a\\b.db", "file:///d/a%5Cb.db"),
            (b"/d/a:b.db", "file:///d/a:b.db"),
            ("/d/caf\u{e9}.db".as_bytes(), "file:///d/caf%C3%A9.db"),
            (b"/d/a\xffb.db", "file:///d/a%FFb.db"),
            (b"//d/loom.db", "file:////d/loom.db"),
            (b"rel/loom.db", "file:rel/loom.db"),
        ];
        for (bytes, uri) in unix {
            assert_eq!(file_uri(bytes, false).unwrap(), *uri, "unix {:?}", String::from_utf8_lossy(bytes));
        }
        let windows: &[(&str, &str)] = &[
            (r"\\?\C:\Users\a b\loom.db", "file:///C:/Users/a%20b/loom.db"),
            (r"C:\Users\loom.db", "file:///C:/Users/loom.db"),
            (r"C:/Users/loom.db", "file:///C:/Users/loom.db"),
            ("\\\\?\\D:\\caf\u{e9}\\a#b.db", "file:///D:/caf%C3%A9/a%23b.db"),
            (r"\\?\UNC\server\share\a b\loom.db", "file:////server/share/a%20b/loom.db"),
            (r"\\server\share\loom.db", "file:////server/share/loom.db"),
            (r"rel\loom.db", "file:rel/loom.db"),
        ];
        for (path, uri) in windows {
            assert_eq!(file_uri(path.as_bytes(), true).unwrap(), *uri, "windows {path:?}");
        }
    }

    /// SQLite hands Windows the path without its verbatim `\\?\` prefix, so Windows normalizes it: a verbatim path
    /// that normalizing would change (a trailing dot or space trimmed, `.` or `..` folded, a device name) would open
    /// another file than the one checked, and is refused. On Unix the same bytes are an ordinary name.
    #[test]
    fn a_verbatim_path_windows_would_rewrite_is_refused() {
        let refused = [
            r"\\?\UNC\server\share\loom.db.",
            r"\\?\UNC\server\share\loom.db ",
            r"\\?\C:\data.\loom.db",
            r"\\?\C:\data\..\loom.db",
            r"\\?\C:\data\.\loom.db",
            r"\\?\C:\data\NUL",
            r"\\?\C:\data\com1.db",
            r"\\?\C:\data\Lpt9",
        ];
        for path in refused {
            let e = file_uri(path.as_bytes(), true).unwrap_err();
            assert!(e.message.contains("Windows would open another file"), "{path:?}: {}", e.message);
            assert!(file_uri(path.as_bytes(), false).is_ok(), "on Unix {path:?} is a name");
        }
        for kept in [r"\\?\UNC\server\share\loom.db", r"\\?\C:\data\console.db", r"\\?\C:\a.b\c.db"] {
            assert!(file_uri(kept.as_bytes(), true).is_ok(), "{kept:?}");
        }
    }

    /// SQLite's own reading of the shapes `file_uri` writes (its URI parser is the same on every OS): an empty
    /// authority opens the path after it, two leading slashes kept (a UNC share on Windows, the same directory on
    /// Unix), while a host in the authority is refused, never read as a relative path.
    #[cfg(unix)] // `//dir` names `/dir` only on Unix; on Windows it is a share
    #[test]
    fn sqlite_opens_an_empty_authority_and_refuses_a_host() {
        // A temp folder whose name holds `?` and `#`, which a URI would cut short unless encoded.
        let dir = std::env::temp_dir().join(format!("loom-db-probe ?#-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = std::fs::canonicalize(&dir).unwrap().join("loom.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("create table t (a integer); insert into t values (7);")
            .unwrap();
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI;
        let unc_shaped = format!("file:///{}", encode_uri_path(path.as_os_str().as_encoded_bytes(), false));
        assert!(unc_shaped.starts_with("file:////"), "{unc_shaped}");
        let conn = Connection::open_with_flags(&unc_shaped, flags).unwrap();
        assert_eq!(conn.query_row("select a from t", [], |r| r.get::<_, i64>(0)).unwrap(), 7);
        let encoded = encode_uri_path(path.as_os_str().as_encoded_bytes(), false);
        let host = Connection::open_with_flags(format!("file://server{encoded}"), flags).unwrap_err();
        assert!(host.to_string().contains("authority"), "{host}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Both no-touch opens go through the one URI path: a name with URI characters and a non-ASCII letter opens
    /// (`?` only where the OS allows it in a name), and so (on Linux, whose file names may be any bytes) does one that
    /// is not UTF-8.
    #[test]
    fn untouched_and_snapshot_open_names_a_uri_would_misread() {
        let dir = std::env::temp_dir().join(format!("loom-db-uri-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let odd = dir.join(if cfg!(windows) { "a #b%c \u{e9}" } else { "a ?b#c%d \u{e9}" });
        std::fs::create_dir_all(&odd).unwrap();
        #[cfg_attr(not(target_os = "linux"), allow(unused_mut))] // only Linux adds a name that is not UTF-8
        let mut names = vec![odd.join("loom.db")];
        #[cfg(target_os = "linux")]
        names.push(odd.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"lo\xffom.db")));
        for path in &names {
            let w = Connection::open(path).unwrap();
            w.execute_batch("create table t (a integer); insert into t values (7);").unwrap();
            drop(w);
            for conn in [untouched(path).unwrap(), snapshot(path).unwrap()] {
                assert_eq!(conn.query_row("select a from t", [], |r| r.get::<_, i64>(0)).unwrap(), 7, "{path:?}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Every caller of a no-touch open gets a connection that writes no file: not a `VACUUM INTO` copy, which a
    /// read-only open alone writes whole and `query_only` alone still creates empty, and no attached database.
    #[test]
    fn a_no_touch_open_writes_no_file() {
        let dir = std::env::temp_dir().join(format!("loom-db-nowrite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("loom.db");
        Connection::open(&path).unwrap().execute_batch("create table t (a integer);").unwrap();
        for (i, conn) in [untouched(&path).unwrap(), snapshot(&path).unwrap()].into_iter().enumerate() {
            let out = dir.join(format!("out{i}.db"));
            assert!(conn.execute("VACUUM INTO ?1", [out.to_string_lossy()]).is_err(), "open {i} wrote a copy");
            let attach = conn.execute("ATTACH ?1 AS other", [dir.join(format!("new{i}.db")).to_string_lossy()]);
            assert!(attach.is_err(), "open {i} attached a new file");
            let files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
            assert_eq!(files, [std::ffi::OsString::from("loom.db")], "open {i} wrote no file");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A link is read as its target, but sidecars beside the link's own name count too: a writer that opened the
    /// database through the link (Windows doesn't resolve it) leaves its journal or log there.
    #[cfg(unix)] // making a link
    #[test]
    fn sidecars_beside_a_links_name_are_refused() {
        let dir = std::env::temp_dir().join(format!("loom-db-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (real, link) = (dir.join("real.db"), dir.join("link.db"));
        Connection::open(&real).unwrap().execute_batch("create table t (a integer);").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(untouched(&link).is_ok() && snapshot(&link).is_ok(), "a clean link reads its target");
        for suffix in ["-journal", "-wal"] {
            let side = sidecar(&link, suffix);
            std::fs::write(&side, b"").unwrap();
            let refused = |r: Result<Connection>| r.err().map(|e| e.message).unwrap_or_default();
            assert!(refused(untouched(&link)).contains(suffix), "untouched with {suffix} beside the link");
            assert!(refused(snapshot(&link)).contains(suffix), "snapshot with {suffix} beside the link");
            std::fs::remove_file(&side).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On a case-insensitive file system another spelling of the live database's name is the same file, and so are its
    /// sidecars: no link, so they are read, never refused.
    #[cfg(unix)]
    #[test]
    fn another_spelling_of_a_live_database_on_a_case_insensitive_disk_reads() {
        let dir = std::env::temp_dir().join(format!("loom-db-case-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let stored = dir.join("Loom.db");
        let writer = Connection::open(&stored).unwrap();
        writer.execute_batch("pragma journal_mode=wal; create table t (a integer); insert into t values (7);").unwrap();
        let asked = dir.join("loom.db");
        if !asked.exists() {
            eprintln!("{} is case-sensitive: nothing to read under another spelling", dir.display());
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let conn = untouched(&asked).unwrap_or_else(|e| panic!("refused the database itself: {}", e.message));
        assert_eq!(conn.query_row("select a from t", [], |r| r.get::<_, i64>(0)).unwrap(), 7);
        drop((conn, writer));
        let _ = std::fs::remove_dir_all(&dir);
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
