//! `search_log`: the owner's board searches, for Insights (zero results, rephrasing, clicks below rank 3). Queries
//! only, never results; 30 days; never indexed or exported; the owner can clear it.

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

/// One board search.
#[derive(Clone, Debug, Default)]
pub struct LogEntry {
    pub at: String,
    pub query: String,
    pub results: i64,
    pub clicked_rank: Option<i64>,
    pub ms_to_click: Option<i64>,
}

impl SearchDb {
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
