//! `loom work rekey` in the store: one item's id changed in every row that names it, the old id kept as its alias.
//! Texts that mention the old id (bodies, messages, event data) stay as written; every lookup resolves them.

use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::Ts;
use crate::error::{Error, Result};

macro_rules! resolve_sql {
    () => {
        "SELECT id FROM work WHERE id = ?1 UNION ALL SELECT work_id FROM work_alias WHERE old_id = ?1 LIMIT 1"
    };
}

/// The item id `?1` names now: itself while an item has it, else the item its alias moved to.
pub(super) const RESOLVE: &str = resolve_sql!();

/// The item `?1` names now, as (id, title).
pub(super) const WORK_TITLE: &str = concat!("SELECT id, title FROM work WHERE id = (", resolve_sql!(), ")");

/// The keys the store's ids carry: its local items' (team outcomes are the hub's) and its aliases'.
pub(super) const ITEM_KEYS: &str = "SELECT DISTINCT substr(id, 1, instr(id, '-') - 1) FROM work \
     WHERE num > 0 AND instr(id, '-') > 1 \
     UNION SELECT substr(old_id, 1, instr(old_id, '-') - 1) FROM work_alias WHERE instr(old_id, '-') > 1";

/// Every column that holds an item id, as `(table, column, condition)`. A new table that keeps an item id belongs
/// here (tests/rekey.rs reads every column of every table for the old id after a rekey).
const ID_COLUMNS: &[(&str, &str, &str)] = &[
    ("work", "parent_id", ""),
    ("work_dep", "work_id", ""),
    ("work_dep", "blocked_by", ""),
    ("work_domain", "work_id", ""),
    ("proof", "work_id", ""),
    ("comment", "work_id", ""),
    ("run", "work_id", ""),
    ("decision", "work_id", ""),
    ("evidence", "work_id", ""),
    ("pr", "work_id", ""),
    ("pr_link", "work_id", ""),
    ("gh_issue", "work_id", ""),
    ("gh_thread", "work_id", ""),
    ("hold", "work_id", ""),
    ("issue_link", "work_id", ""),
    ("release_work", "work_id", ""),
    ("mistake", "work_id", ""),
    ("mistake_class", "work_id", ""),
    ("flake", "work_id", ""),
    ("finding", "link", ""),
    ("feed_work", "work_id", ""),
    ("event", "work_id", ""),
    ("search_doc", "work_id", ""),
    ("work_activity", "work_id", ""),
    ("stage_fact", "work_id", ""),
    ("stage_change", "work_id", ""),
    ("work_alias", "work_id", ""),
    ("claim", "target", " AND kind = 'work'"),
    ("activity_day", "key", " AND scope = 'item'"),
];

/// Renames `from` to `to`. Foreign keys are checked at commit (`defer_foreign_keys`), once every row names `to`.
pub fn rekey_work(c: &Connection, from: &str, to: &str, at: Ts) -> Result<()> {
    if from == to {
        return Err(Error::usage(format!("{from} already has that id")));
    }
    let local: Option<i64> = c.query_row("SELECT num FROM work WHERE id = ?", [from], |r| r.get(0)).optional()?;
    match local {
        None => return Err(Error::not_found("work item", from)),
        Some(n) if n <= 0 => {
            return Err(Error::usage(format!("{from} is a team outcome: it keeps the team board's id")));
        }
        Some(_) => {}
    }
    let holder: Option<String> = c.query_row(RESOLVE, [to], |r| r.get(0)).optional()?;
    if holder.as_deref().is_some_and(|h| h != from) {
        return Err(Error::usage(format!("{to} already names {}", holder.unwrap_or_default())));
    }
    c.pragma_update(None, "defer_foreign_keys", true)?;
    c.execute("DELETE FROM work_alias WHERE old_id = ?", [to])?;
    c.execute("UPDATE work SET id = ?2 WHERE id = ?1", params![from, to])?;
    for (table, column, only) in ID_COLUMNS {
        c.execute(&format!("UPDATE {table} SET {column} = ?2 WHERE {column} = ?1{only}"), params![from, to])?;
    }
    // Per-item keys such as `room.read.<id>` and `hill.<id>`: ids hold no GLOB wildcards (`item_key` keys).
    c.execute(
        "UPDATE OR REPLACE meta SET key = substr(key, 1, length(key) - length(?1)) || ?2 WHERE key GLOB '*.' || ?1",
        params![from, to],
    )?;
    c.execute("INSERT INTO work_alias (old_id, work_id, moved_at) VALUES (?, ?, ?)", params![from, to, at])?;
    Ok(())
}
