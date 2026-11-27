//! CER-574: `loom rollup`, the tables the board reads instead of the log (`schema.sql` v22): rebuild them from the
//! log, check that a rebuild gives the rows kept as events arrived, and move old tool-call commands to the archive.

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::error::{Error, Result};
use crate::store::Tx;

#[derive(Debug, Subcommand)]
pub enum RollupCmd {
    /// Recompute every rollup from the event log.
    Rebuild,
    /// Rebuild in a throwaway step and compare with the rows kept as events arrived; exit 3 when they differ.
    Check,
    /// Move the commands and data of tool calls older than this to the archive table; their rows, times, runs and
    /// outcomes stay, and a run's timeline still shows the command.
    Archive {
        #[arg(long, default_value = "30d")]
        older_than: String,
        /// At most this many per call.
        #[arg(long, default_value_t = 50_000)]
        limit: usize,
    },
}

pub fn run(app: &mut App, cmd: RollupCmd) -> Result<Out> {
    match cmd {
        RollupCmd::Rebuild => {
            let events = app.write(Source::Cli, |tx, _| tx.rebuild_rollups())?;
            Out::new(&json!({ "events": events }), format!("Rebuilt the rollups from {events} events."))
        }
        RollupCmd::Check => {
            let diff = app.write(Source::Cli, |tx, _| check(tx))?;
            let report =
                json!({ "same": diff.is_empty(), "differences": diff.len(), "sample": &diff[..diff.len().min(10)] });
            if diff.is_empty() {
                return Out::new(&report, "The rollups match a rebuild from the log.".to_string());
            }
            Err(Error::refused(format!(
                "{} rollup rows differ from a rebuild (`loom rollup rebuild` fixes them): {}",
                diff.len(),
                diff.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
            ))
            .with_details(report))
        }
        RollupCmd::Archive { older_than, limit } => {
            let age = crate::clock::parse_duration(&older_than)?;
            let moved = app.write(Source::Cli, |tx, ctx| tx.archive_tool_calls(ctx.now.minus(age), limit))?;
            Out::new(&json!({ "archived": moved }), format!("Archived {moved} tool calls older than {older_than}."))
        }
    }
}

/// The rows a rebuild would change: each line kept now that a rebuild lacks (`-`), and each it adds (`+`). The
/// rebuild is undone, so the check changes nothing.
pub fn check(tx: &mut dyn Tx) -> Result<Vec<String>> {
    let kept = tx.rollup_dump()?;
    tx.savepoint("rollup_check")?;
    let rebuilt = tx.rebuild_rollups().and_then(|_| tx.rollup_dump());
    tx.rollback_to("rollup_check")?;
    tx.release_savepoint("rollup_check")?;
    let rebuilt = rebuilt?;
    let a: std::collections::BTreeSet<&String> = kept.iter().collect();
    let b: std::collections::BTreeSet<&String> = rebuilt.iter().collect();
    let mut out: Vec<String> = a.difference(&b).map(|r| format!("-{r}")).collect();
    out.extend(b.difference(&a).map(|r| format!("+{r}")));
    Ok(out)
}

/// `loom perf`: the route timings the running server last wrote (once a minute), slowest p95 first.
pub fn perf(app: &mut App) -> Result<Out> {
    let raw = app.read(|r, _| r.meta(crate::server::perf::META_KEY))?;
    let Some(raw) = raw else {
        return Out::new(
            &json!({ "routes": [] }),
            "No route timings yet: `loom serve` writes them a minute after it answers its first request.".to_string(),
        );
    };
    let snap: crate::server::perf::Snapshot =
        serde_json::from_str(&raw).map_err(|e| Error::internal(format!("perf.routes: {e}")))?;
    let mut lines = vec![format!("{:<44} {:>7} {:>8} {:>8} {:>8}", "route", "count", "p50 ms", "p95 ms", "max ms")];
    for t in &snap.routes {
        lines.push(format!("{:<44} {:>7} {:>8.1} {:>8.1} {:>8.1}", t.route, t.count, t.p50_ms, t.p95_ms, t.max_ms));
    }
    if let Some(at) = snap.at {
        lines.push(format!("measured by loom serve, written {at}"));
    }
    Out::new(&snap, lines.join("\n"))
}
