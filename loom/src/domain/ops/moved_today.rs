//! What moved today: each item's newest step, newest first, as one line Today shows under its asks.

use std::collections::BTreeSet;

use serde::Serialize;

use super::Ctx;
use super::feed::{self, FeedFilter, FeedLine};
use super::today_board::today_start;
use crate::clock::Ts;
use crate::error::Result;
use crate::store::Reader;

/// Moved today shows at most this many lines.
const SHOWN: usize = 12;

/// One line: an item reached a stage, or its CI failed.
#[derive(Debug, PartialEq, Serialize)]
pub struct Moved {
    pub at: Ts,
    pub work: String,
    pub title: String,
    /// The mark beside the line.
    pub tone: Tone,
    pub what: String,
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    Ok,
    Merged,
    Bad,
    Stage,
    Plain,
}

pub fn read(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Moved>> {
    let start = today_start(ctx);
    let mut moved = Vec::new();
    for kind in ["stage", "ci"] {
        let filter = FeedFilter { kind: Some(kind.into()), limit: Some(200), ..Default::default() };
        moved.extend(feed::lines(r, ctx, &filter)?.iter().filter(|line| line.at >= start).filter_map(line));
    }
    Ok(latest(moved))
}

/// The newest move of each item, newest first.
fn latest(mut moved: Vec<Moved>) -> Vec<Moved> {
    moved.sort_by(|a, b| b.at.cmp(&a.at));
    let mut seen = BTreeSet::new();
    moved.retain(|line| seen.insert(line.work.clone()));
    moved.truncate(SHOWN);
    moved
}

fn line(line: &FeedLine) -> Option<Moved> {
    let work = line.works.first()?;
    let (tone, what) = match (line.kind.as_str(), line.verb.as_str()) {
        ("ci", "passed") => return None,
        ("ci", _) => (Tone::Bad, "CI failed".to_owned()),
        ("stage", to) => reached(to),
        _ => return None,
    };
    let detail = match &line.pr {
        Some(pr) => Some(format!("PR #{} · {}", pr.number, line.who)),
        None => Some(line.who.clone()).filter(|who| !who.is_empty()),
    };
    Some(Moved { at: line.at, work: work.id.clone(), title: work.title.clone(), tone, what, detail })
}

/// A stage an item reached, as Moved today says it.
fn reached(to: &str) -> (Tone, String) {
    match to {
        "building" => (Tone::Stage, "Building started".into()),
        "in_pr" => (Tone::Stage, "PR opened".into()),
        "merged" => (Tone::Merged, "Merged".into()),
        "on_qa" => (Tone::Ok, "Reached QA".into()),
        "qa_verified" => (Tone::Ok, "Verified on QA".into()),
        "in_prod" => (Tone::Ok, "Shipped to prod".into()),
        "cancelled" => (Tone::Plain, "Cancelled".into()),
        other => (Tone::Plain, format!("Moved to {}", other.replace('_', " "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(work: &str, at: i64) -> Moved {
        Moved {
            at: Ts::from_unix_ms(at),
            work: work.into(),
            title: work.into(),
            tone: Tone::Stage,
            what: "PR opened".into(),
            detail: None,
        }
    }

    #[test]
    fn each_item_shows_its_newest_move_only() {
        let lines = latest(vec![moved("A-1", 1), moved("A-2", 2), moved("A-1", 3)]);
        assert_eq!(
            lines.iter().map(|m| (m.work.as_str(), m.at.unix_ms())).collect::<Vec<_>>(),
            [("A-1", 3), ("A-2", 2)]
        );
    }

    #[test]
    fn a_stage_reads_as_what_happened() {
        assert_eq!(reached("merged"), (Tone::Merged, "Merged".to_owned()));
        assert_eq!(reached("waiting_merge"), (Tone::Plain, "Moved to waiting merge".to_owned()));
    }
}
