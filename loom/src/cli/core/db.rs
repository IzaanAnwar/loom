//! `loom db`: the supported way to read and copy loom's database. The hooks refuse `sqlite3` on the
//! database with anything but `-readonly`, and agents kept needing a backup or a query; both go through here, on a
//! read-only connection (`store::readonly`).

use std::path::PathBuf;

use clap::Subcommand;
use serde_json::Value;

use crate::cli::app::{App, Out};
use crate::error::Result;
use crate::store::readonly;

#[derive(Debug, Subcommand)]
pub enum DbCmd {
    /// Copy the database, consistent while loom runs, to a new file (`VACUUM INTO`).
    Backup { file: PathBuf },
    /// Run one read-only SQL statement and print its rows (JSON with --json: {rows, truncated, total, more}). When
    /// it has more rows than --limit, stderr says how many (`more than N` past the 10,000 it counts).
    Query {
        sql: String,
        /// At most this many rows.
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// The CREATE statements of loom's tables, views and indexes, or of one table and its indexes.
    Schema { table: Option<String> },
}

fn cell(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

pub fn run(app: &mut App, cmd: DbCmd) -> Result<Out> {
    let path = app.db.path().to_path_buf();
    match cmd {
        DbCmd::Backup { file } => {
            if app.db.filtered_for_agent() {
                return Err(crate::error::Error::refused(
                    "a backup is a full copy, other sessions' desk messages included: it is the owner's to make; \
                     read what you need with `loom db query`",
                ));
            }
            readonly::backup(&path, &file)?;
            let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            let v = serde_json::json!({"file": file, "bytes": bytes});
            Out::new(&v, format!("backed up loom's database to {} ({bytes} bytes)", file.display()))
        }
        DbCmd::Query { sql, limit } => {
            let t = if app.db.filtered_for_agent() {
                let hidden = desk_hidden(app)?;
                readonly::query_as_agent(&path, &sql, &hidden, limit)?
            } else {
                readonly::query(&path, &sql, &[], limit)?
            };
            let truncated = t.more || t.total > t.rows.len();
            if truncated {
                let of = if t.more { "more than " } else { "" };
                crate::errln!("loom: first {} of {of}{} rows; use --limit", t.rows.len(), t.total);
            }
            let text = std::iter::once(t.columns.join("\t"))
                .chain(t.rows.iter().map(|r| t.columns.iter().map(|c| cell(&r[c])).collect::<Vec<_>>().join("\t")))
                .collect::<Vec<_>>()
                .join("\n");
            let v = serde_json::json!({"rows": t.rows, "truncated": truncated, "total": t.total, "more": t.more});
            // Rows as stored: an item's id is its first id here, the one a next query matches.
            Ok(Out::new(&v, text)?.as_written())
        }
        DbCmd::Schema { table } => {
            let name = table.unwrap_or_default();
            let t = readonly::query(
                &path,
                "SELECT type, name, tbl_name AS \"table\", sql FROM sqlite_master WHERE sql IS NOT NULL AND name NOT \
                 LIKE 'sqlite_%' AND (?1 = '' OR tbl_name = ?1) ORDER BY tbl_name, type = 'index', name",
                std::slice::from_ref(&name),
                usize::MAX,
            )?;
            if t.rows.is_empty() && !name.is_empty() {
                return Err(crate::error::Error::usage(format!("no table {name:?}: `loom db schema` lists them all")));
            }
            let text = t.rows.iter().map(|r| format!("{};", cell(&r["sql"]))).collect::<Vec<_>>().join("\n\n");
            Out::new(&t.rows, text)
        }
    }
}

/// The events of other sessions' desks this caller's reads leave out: every room event minus those the filtered
/// store returns.
fn desk_hidden(app: &mut App) -> Result<readonly::Hidden> {
    use crate::domain::event::ty;
    // Teammates' envelopes held for the owner too.
    let kinds: Vec<String> = [
        ty::MSG_SENT,
        ty::MSG_RECEIVED,
        ty::MSG_CHASED,
        ty::MSG_ESCALATED,
        ty::ARTEFACT_ADDED,
        crate::domain::ops::team::HELD,
    ]
    .map(String::from)
    .to_vec();
    // The bound first, so every event up to it is there for the filtered read to judge.
    let upto = readonly::max_seq(app.db.path())?;
    let q = crate::store::EventQuery { kinds: kinds.clone(), ..Default::default() };
    let seen: std::collections::BTreeSet<i64> = app.read(|r, _| r.events(&q))?.into_iter().map(|e| e.seq).collect();
    readonly::hidden(app.db.path(), &kinds, &seen, upto)
}
