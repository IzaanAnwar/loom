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
            let (rows, columns) = if app.db.filtered_for_agent() {
                let hidden = desk_hidden(app)?;
                readonly::query_as_agent(&path, &sql, &hidden, limit)?
            } else {
                readonly::query(&path, &sql, &[], limit)?
            };
            let text = std::iter::once(columns.join("\t"))
                .chain(rows.iter().map(|r| columns.iter().map(|c| cell(&r[c])).collect::<Vec<_>>().join("\t")))
                .collect::<Vec<_>>()
                .join("\n");
            Out::new(&rows, text)
        }
    }
}

/// The events of other sessions' desks this caller's reads leave out: every room event minus those the filtered
/// store returns.
fn desk_hidden(app: &mut App) -> Result<Vec<i64>> {
    use crate::domain::event::ty;
    // CER-561 review r1 (F-44): teammates' envelopes held for the owner too.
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
    let q = crate::store::EventQuery { kinds: kinds.clone(), ..Default::default() };
    let seen: std::collections::BTreeSet<i64> = app.read(|r, _| r.events(&q))?.into_iter().map(|e| e.seq).collect();
    let placeholders = vec!["?"; kinds.len()].join(",");
    let (rows, _) = readonly::query(
        app.db.path(),
        &format!("SELECT seq FROM event WHERE type IN ({placeholders})"),
        &kinds,
        usize::MAX,
    )?;
    Ok(rows.iter().filter_map(|r| r.get("seq").and_then(Value::as_i64)).filter(|s| !seen.contains(s)).collect())
}
