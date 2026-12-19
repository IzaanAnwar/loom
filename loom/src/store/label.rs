//! The ids people see. An item keeps the id it was created with in every record and every event; `loom work rekey`
//! gives it a label under another key (`work_label`), and the label is what loom shows. Every label an item ever had
//! keeps naming it, so history, links, branches and PR bodies never need rewriting.

use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::Ts;
use crate::domain::model::WorkLabel;
use crate::error::{Error, Result};

macro_rules! resolve_sql {
    () => {
        "SELECT id FROM work WHERE id IN (?1, upper(?1)) \
         UNION ALL SELECT work_id FROM work_label WHERE label = ?1 LIMIT 1"
    };
}

/// The item `?1` names: the item created with that id (any case of its key), else the item that has it as a label.
pub(super) const RESOLVE: &str = resolve_sql!();

/// The item `?1` names, as (id, title).
pub(super) const WORK_TITLE: &str = concat!("SELECT id, title FROM work WHERE id = (", resolve_sql!(), ")");

/// The keys the store's ids carry, upper case: its local items' (team outcomes are the hub's) and its labels'.
pub(super) const ITEM_KEYS: &str = "SELECT DISTINCT upper(substr(id, 1, instr(id, '-') - 1)) FROM work \
     WHERE num > 0 AND instr(id, '-') > 1 \
     UNION SELECT upper(key) FROM work_label";

/// Every label of every moved item.
pub(super) fn all(c: &Connection) -> Result<Vec<WorkLabel>> {
    let mut st = c.prepare_cached("SELECT label, work_id, current FROM work_label ORDER BY label")?;
    let rows = st.query_map([], |r| Ok(WorkLabel { label: r.get(0)?, work_id: r.get(1)?, current: r.get(2)? }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The labels `work_id` was shown with before its label now, newest first: its own id among them once it moved.
pub(super) fn earlier(c: &Connection, work_id: &str) -> Result<Vec<String>> {
    let mut st = c.prepare_cached("SELECT label, current FROM work_label WHERE work_id = ? ORDER BY at DESC, label")?;
    let rows = st.query_map([work_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)))?;
    let rows: Vec<(String, bool)> = rows.collect::<rusqlite::Result<_>>()?;
    let moved = rows.iter().any(|(_, now)| *now);
    let mut out: Vec<String> = rows.into_iter().filter(|(_, now)| !now).map(|(l, _)| l).collect();
    if moved {
        out.push(work_id.to_string());
    }
    Ok(out)
}

/// The highest number under `key` (any case) that an item's id or label holds, 0 with none.
pub(super) fn max_number(c: &Connection, key: &str) -> Result<u64> {
    let n: i64 = c.query_row(
        "SELECT COALESCE(MAX(n), 0) FROM ( \
           SELECT CAST(substr(id, length(?1) + 2) AS INTEGER) AS n FROM work \
             WHERE upper(substr(id, 1, length(?1) + 1)) = upper(?1) || '-' \
           UNION ALL SELECT n FROM work_label WHERE key = ?1)",
        [key],
        |r| r.get(0),
    )?;
    Ok(n.max(0) as u64)
}

/// Shows local item `work_id` as `label` (`KEY-n`) from now on; its own id clears its label. A label another item
/// has, or ever had, is refused: every label keeps naming one item.
pub(super) fn relabel(c: &Connection, work_id: &str, label: &str, at: Ts) -> Result<()> {
    let local: Option<i64> = c.query_row("SELECT num FROM work WHERE id = ?", [work_id], |r| r.get(0)).optional()?;
    match local {
        None => return Err(Error::not_found("work item", work_id)),
        Some(n) if n <= 0 => {
            return Err(Error::usage(format!("{work_id} is a team outcome: it keeps the team board's id")));
        }
        Some(_) => {}
    }
    let holder: Option<String> = c.query_row(RESOLVE, [label], |r| r.get(0)).optional()?;
    if holder.as_deref().is_some_and(|h| h != work_id) {
        return Err(Error::usage(format!("{label} already names {}", holder.unwrap_or_default())));
    }
    c.execute("UPDATE work_label SET current = 0 WHERE work_id = ? AND current = 1", [work_id])?;
    if label.eq_ignore_ascii_case(work_id) {
        return Ok(());
    }
    let (key, n) = label
        .rsplit_once('-')
        .and_then(|(k, n)| Some((k.to_ascii_uppercase(), n.parse::<i64>().ok()?)))
        .ok_or_else(|| Error::usage(format!("{label} is not <KEY>-<n>")))?;
    c.execute(
        "INSERT INTO work_label (label, work_id, key, n, at, current) VALUES (?1, ?2, ?3, ?4, ?5, 1) \
         ON CONFLICT (label) DO UPDATE SET current = 1",
        params![format!("{key}-{n}"), work_id, key, n, at],
    )?;
    Ok(())
}
