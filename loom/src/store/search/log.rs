//! `search_log`: the owner's palette searches (the board's and the app's), for Insights (zero results, rephrasing,
//! clicks below rank 3). Queries only, never results, and never one masking would change; 30 days; never indexed or
//! exported; the owner can clear it.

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

/// Whether loom's masking would change `q`: then it is never stored.
fn holds_secret(q: &str) -> bool {
    use crate::domain::mask::{mask_command, withhold_lines};
    withhold_lines(q) != q || mask_command(q) != q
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
        let query: String = q.trim().chars().take(200).collect();
        if query.is_empty() || holds_secret(&query) {
            return Ok(false);
        }
        let window = now.minus(std::time::Duration::from_secs(REPHRASE_S as u64)).to_string();
        let cutoff = now.minus(std::time::Duration::from_secs(KEEP_DAYS as u64 * 86_400)).to_string();
        let entry = LogEntry { at: now.to_string(), query, results, clicked_rank, ms_to_click };
        self.log_search(&entry, &window, &cutoff)?;
        Ok(true)
    }

    /// Records one search, marks the one before it rephrased when it came at or after `prev_window` with no click
    /// and another query, and drops rows older than `cutoff` (UTC timestamps).
    pub fn log_search(&mut self, e: &LogEntry, prev_window: &str, cutoff: &str) -> Result<()> {
        let LogEntry { at, query, results, clicked_rank, ms_to_click } = e;
        self.tx(|c| {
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
        self.tx(|c| c.execute("DELETE FROM search_log", []))
    }
}
