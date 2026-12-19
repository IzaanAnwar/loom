//! The ids people see. An item keeps the id it was created with in every record and every event; `loom work rekey`
//! gives it a label under another key (`work_label`), and the label is what loom shows. Every label an item ever had
//! keeps naming it, so history, links, branches and PR bodies never need rewriting.

use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::Ts;
use crate::domain::model::WorkLabel;
use crate::error::{Error, Result};

/// The item `reference` names, as the id it was created with: the item with that id; else the item that has or
/// had it as a label (any case); else an item whose id is it in another case (`item-1`, made while a key was
/// configured in lower case). Every lookup of an item, in the store and in search, goes through here.
pub(crate) fn resolve(c: &Connection, reference: &str) -> Result<Option<String>> {
    for sql in [
        "SELECT id FROM work WHERE id = ?1",
        "SELECT work_id FROM work_label WHERE label = ?1",
        "SELECT id FROM work WHERE upper(id) = upper(?1) ORDER BY id LIMIT 1",
    ] {
        let found: Option<String> = c.prepare_cached(sql)?.query_row([reference], |r| r.get(0)).optional()?;
        if found.is_some() {
            return Ok(found);
        }
    }
    Ok(None)
}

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

/// The item that holds number `n` under `key`, in any spelling: an id under the key (any case) whose digits are `n`
/// (`OPS-1`, `OPS-01`), else a label. An id comes first, so an item's own earlier label never hides another item's id.
pub(super) fn number_holder(c: &Connection, key: &str, n: i64) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT id FROM ( \
           SELECT id, 0 AS rank FROM work \
             WHERE upper(substr(id, 1, length(?1) + 1)) = upper(?1) || '-' \
               AND substr(id, length(?1) + 2) <> '' AND substr(id, length(?1) + 2) NOT GLOB '*[^0-9]*' \
               AND CAST(substr(id, length(?1) + 2) AS INTEGER) = ?2 \
           UNION ALL SELECT work_id, 1 FROM work_label WHERE key = upper(?1) AND n = ?2) \
         ORDER BY rank, id LIMIT 1",
        params![key, n],
        |r| r.get(0),
    )
    .optional()?)
}

/// Shows local item `work_id` as `label` (`KEY-n`, its number `n`) from now on; its own id clears its label. A label
/// another item has, or ever had, is refused: every label keeps naming one item. `work.rekeyed` is projected here,
/// live and on a rebuild.
pub(super) fn relabel(c: &Connection, work_id: &str, label: &str, n: i64, at: Ts) -> Result<()> {
    let local: Option<i64> = c.query_row("SELECT num FROM work WHERE id = ?", [work_id], |r| r.get(0)).optional()?;
    match local {
        None => return Err(Error::not_found("work item", work_id)),
        Some(num) if num <= 0 => {
            return Err(Error::usage(format!("{work_id} is a team outcome: it keeps the team board's id")));
        }
        Some(_) => {}
    }
    if let Some(holder) = resolve(c, label)?.filter(|h| h != work_id) {
        return Err(Error::usage(format!("{label} already names {holder}")));
    }
    c.execute("UPDATE work_label SET current = 0 WHERE work_id = ? AND current = 1", [work_id])?;
    if label.eq_ignore_ascii_case(work_id) {
        return Ok(());
    }
    let key = label
        .rsplit_once('-')
        .filter(|(_, num)| num.parse::<i64>() == Ok(n) && *num == n.to_string())
        .map(|(k, _)| k.to_ascii_uppercase())
        .ok_or_else(|| Error::usage(format!("{label} is not <KEY>-{n}")))?;
    c.execute(
        "INSERT INTO work_label (label, work_id, key, n, at, current) VALUES (?1, ?2, ?3, ?4, ?5, 1) \
         ON CONFLICT (label) DO UPDATE SET current = 1",
        params![format!("{key}-{n}"), work_id, key, n, at],
    )?;
    Ok(())
}

/// Every label row, for a rebuild to compare: what the log gave back must be what was there.
pub(super) fn dump(c: &Connection) -> Result<Vec<String>> {
    let mut st = c.prepare_cached(
        "SELECT json_array('work_label', label, work_id, key, n, at, current) FROM work_label ORDER BY label",
    )?;
    let rows = st.query_map([], |r| r.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
