//! `search_log`: the owner's palette searches (the board's and the app's), for Insights (zero results, rephrasing,
//! clicks below rank 3). Queries only, never results, and never one that may hold a secret; 30 days, deleted with
//! their bytes zeroed; never indexed or exported; the owner can clear it.

use rusqlite::params;
use serde::Serialize;

use super::SearchDb;
use crate::error::Result;

/// A search asked again within this many seconds, with no click, was a rephrase.
pub const REPHRASE_S: i64 = 30;
pub const KEEP_DAYS: i64 = 30;

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct LogStats {
    pub searches: i64,
    pub zero_results: i64,
    pub rephrased: i64,
    pub clicks: i64,
    pub clicks_below_3: i64,
}

/// Set once this version of loom has dropped the log rows earlier versions kept with a secret in them.
const LOG_SCRUBBED: &str = "search.log_scrubbed";
/// A word this long that mixes letters and digits looks generated; counting searches never needs it.
const GENERATED_WORD: usize = 20;

/// Whether `q` may hold a secret, so it is never stored: loom's masking would change it, or a word in it looks
/// generated. Stricter than the masker, which keeps text readable; the log only counts searches.
fn holds_secret(q: &str) -> bool {
    use crate::domain::mask::{mask_command, withhold_lines};
    let generated =
        q.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '(' | ')' | ',' | ';')).any(|w| {
            w.chars().count() >= GENERATED_WORD
                && w.chars().any(|c| c.is_ascii_digit())
                && w.chars().any(|c| c.is_alphabetic())
        });
    generated || withhold_lines(q) != q || mask_command(q) != q
}

/// One palette search.
#[derive(Clone, Debug, Default)]
pub struct LogEntry {
    pub at: String,
    pub query: String,
    pub results: i64,
    pub clicked_rank: Option<i64>,
    pub ms_to_click: Option<i64>,
}

impl SearchDb {
    /// One palette search (the board's or the app's) at `now`, its query cut to 200 characters; false for an empty
    /// query, and for one that looks like it holds a secret (a token, a key, an assignment), which are not logged.
    pub fn log_palette(
        &mut self,
        now: crate::clock::Ts,
        q: &str,
        results: i64,
        clicked_rank: Option<i64>,
        ms_to_click: Option<i64>,
    ) -> Result<bool> {
        // The whole query is checked, so a key cut at the limit is never stored in part.
        if q.trim().is_empty() || holds_secret(q) {
            return Ok(false);
        }
        let query: String = q.trim().chars().take(200).collect();
        let window = now.minus(std::time::Duration::from_secs(REPHRASE_S as u64)).to_string();
        let cutoff = now.minus(std::time::Duration::from_secs(KEEP_DAYS as u64 * 86_400)).to_string();
        let entry = LogEntry { at: now.to_string(), query, results, clicked_rank, ms_to_click };
        self.scrub_log()?;
        self.log_search(&entry, &window, &cutoff)?;
        Ok(true)
    }

    /// Once per database: drops the rows earlier versions of loom logged that may hold a secret, their bytes zeroed.
    /// Returns how many went.
    pub fn scrub_log(&mut self) -> Result<usize> {
        if self.meta(LOG_SCRUBBED)?.is_some() {
            return Ok(0);
        }
        let held: Vec<i64> = {
            let mut st = self.conn.prepare("SELECT rowid, query FROM search_log")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            rows.filter_map(|r| r.ok()).filter(|(_, q)| holds_secret(q)).map(|(id, _)| id).collect()
        };
        self.zeroed(|c| {
            for id in &held {
                c.execute("DELETE FROM search_log WHERE rowid = ?", [id])?;
            }
            c.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?, '1')", [LOG_SCRUBBED])?;
            Ok(held.len())
        })
    }

    /// A write whose deletes zero the freed bytes, so a dropped query leaves the file too.
    fn zeroed<T>(&mut self, f: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>) -> Result<T> {
        self.conn.pragma_update(None, "secure_delete", "ON")?;
        let out = self.tx(f);
        self.conn.pragma_update(None, "secure_delete", "OFF")?;
        out
    }

    /// Records one search, marks the one before it rephrased when it came at or after `prev_window` with no click
    /// and another query, and drops rows older than `cutoff` (UTC timestamps).
    pub fn log_search(&mut self, e: &LogEntry, prev_window: &str, cutoff: &str) -> Result<()> {
        let LogEntry { at, query, results, clicked_rank, ms_to_click } = e;
        self.zeroed(|c| {
            c.execute(
                "UPDATE search_log SET rephrased = 1 WHERE rowid = (SELECT max(rowid) FROM search_log) \
                 AND clicked_rank IS NULL AND at >= ?1 AND query != ?2",
                params![prev_window, query],
            )?;
            c.execute(
                "INSERT INTO search_log (at, query, results, clicked_rank, ms_to_click) VALUES (?, ?, ?, ?, ?)",
                params![at, query, results, clicked_rank, ms_to_click],
            )?;
            c.execute("DELETE FROM search_log WHERE at < ?", [cutoff])?;
            Ok(())
        })
    }

    pub fn log_stats(&self, since: &str) -> Result<LogStats> {
        Ok(self.conn.query_row(
            "SELECT count(*), coalesce(sum(results = 0), 0), coalesce(sum(rephrased), 0), \
             coalesce(sum(clicked_rank IS NOT NULL), 0), coalesce(sum(clicked_rank > 3), 0) \
             FROM search_log WHERE at >= ?",
            [since],
            |r| {
                Ok(LogStats {
                    searches: r.get(0)?,
                    zero_results: r.get(1)?,
                    rephrased: r.get(2)?,
                    clicks: r.get(3)?,
                    clicks_below_3: r.get(4)?,
                })
            },
        )?)
    }

    pub fn clear_log(&mut self) -> Result<usize> {
        self.zeroed(|c| c.execute("DELETE FROM search_log", []))
    }
}
