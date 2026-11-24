//! `loom db` (CER-485, B-8): the supported way to read and copy loom's database. The hooks refuse `sqlite3` on the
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
    /// Run one read-only SQL statement and print its rows (JSON with --json).
    Query {
        sql: String,
        /// At most this many rows.
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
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
            readonly::backup(&path, &file)?;
            let bytes = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            let v = serde_json::json!({"file": file, "bytes": bytes});
            Out::new(&v, format!("backed up loom's database to {} ({bytes} bytes)", file.display()))
        }
        DbCmd::Query { sql, limit } => {
            let (rows, columns) = readonly::query(&path, &sql, &[], limit)?;
            let text = std::iter::once(columns.join("\t"))
                .chain(rows.iter().map(|r| columns.iter().map(|c| cell(&r[c])).collect::<Vec<_>>().join("\t")))
                .collect::<Vec<_>>()
                .join("\n");
            Out::new(&rows, text)
        }
    }
}
