//! What moved: each item's newest step (a stage it reached, or its CI failing), newest first. Today shows the day's
//! moves under its asks; Work shows the moves since the owner last looked (`moved_since`). Both read them here.

use std::collections::BTreeSet;

use serde::Serialize;

use super::Ctx;
use super::feed::{self, FeedLine};
use super::timeline::Tone;
use super::today_board::today_start;
use crate::clock::Ts;
use crate::error::Result;
use crate::store::{FeedQuery, Reader};

/// Moved today shows at most this many lines.
const SHOWN: usize = 12;
/// The feed lines a move is read from: stage changes and CI results.
const KINDS: [&str; 2] = ["stage", "ci"];
/// The lines of those kinds that are no move: a passing CI run.
const NOT_MOVES: [(&str, &str); 1] = [("ci", "passed")];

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

/// Today's moves, newest first.
pub fn read(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Moved>> {
    let start = today_start(ctx);
    let mut moves = moved(&newest_lines(r, ctx, start, None)?, start);
    moves.truncate(SHOWN);
    Ok(moves)
}

/// Each item's newest move line at or after `since`, in one read: of `items` when named, else of every item.
pub(super) fn newest_lines(r: &dyn Reader, ctx: &Ctx, since: Ts, items: Option<&[String]>) -> Result<Vec<FeedLine>> {
    if items.is_some_and(<[String]>::is_empty) {
        return Ok(Vec::new());
    }
    let query = FeedQuery {
        since: Some(since),
        kinds: KINDS.map(String::from).to_vec(),
        except: NOT_MOVES.map(|(kind, verb)| (kind.to_owned(), verb.to_owned())).to_vec(),
        work_ids: items.map(<[String]>::to_vec).unwrap_or_default(),
        newest_per_work: true,
        ..Default::default()
    };
    feed::query_lines(r, ctx, &query)
}

/// The newest move of each item at or after `start`, newest first.
pub(super) fn moved(lines: &[FeedLine], start: Ts) -> Vec<Moved> {
    let mut moves: Vec<Moved> = lines.iter().filter(|line| line.at >= start).flat_map(line).collect();
    moves.sort_by(|a, b| b.at.cmp(&a.at));
    let mut seen = BTreeSet::new();
    moves.retain(|line| seen.insert(line.work.clone()));
    moves
}

/// The line's move, once for each item on it: a CI failure on a PR moves every item the PR is for.
fn line(line: &FeedLine) -> Vec<Moved> {
    let (kind, verb) = (line.kind.as_str(), line.verb.as_str());
    if NOT_MOVES.contains(&(kind, verb)) {
        return Vec::new();
    }
    let (tone, what) = match (kind, verb) {
        ("ci", _) => (Tone::Bad, "CI failed".to_owned()),
        ("stage", to) => reached(to),
        _ => return Vec::new(),
    };
    let detail = match (&line.pr, line.who.as_str()) {
        (Some(pr), "") => Some(format!("PR #{}", pr.number)),
        (Some(pr), who) => Some(format!("PR #{} · {who}", pr.number)),
        (None, "") => None,
        (None, who) => Some(who.to_owned()),
    };
    line.works
        .iter()
        .map(|work| Moved {
            at: line.at,
            work: work.id.clone(),
            title: work.title.clone(),
            tone,
            what: what.clone(),
            detail: detail.clone(),
        })
        .collect()
}

/// A stage an item reached, as a move says it.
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
    use crate::domain::model::{PrState, Stage, WorkRef, WorkState};
    use crate::domain::ops::feed::FeedPr;
    use crate::domain::ops::today_board::day_start;

    fn feed_line(work: &str, kind: &str, verb: &str, at: Ts) -> FeedLine {
        feed_line_on(&[work], kind, verb, at)
    }

    fn feed_line_on(works: &[&str], kind: &str, verb: &str, at: Ts) -> FeedLine {
        FeedLine {
            id: format!("{kind}:{}:{}", works.join(","), at.unix_ms()),
            at,
            seq: 1,
            upd_seq: 1,
            kind: kind.into(),
            verb: verb.into(),
            from: None,
            text: String::new(),
            outcome: None,
            repo: None,
            branch: None,
            pr: None,
            works: works
                .iter()
                .map(|work| WorkRef {
                    id: (*work).into(),
                    title: (*work).into(),
                    state: WorkState::InProgress,
                    stage: Stage::Building,
                })
                .collect(),
            person: None,
            who: "Kaze".into(),
            session_id: None,
            run_id: None,
            url: None,
        }
    }

    fn ts(s: &str) -> Ts {
        s.parse().unwrap()
    }

    /// In UTC+5:30 the day starts at 18:30Z the evening before: a move a millisecond before midnight is yesterday's, a
    /// move at midnight is today's.
    #[test]
    fn the_day_starts_at_local_midnight() {
        let (_, start) = day_start(ts("2026-12-07T20:00:00Z"), |_| 330);
        assert_eq!(start, ts("2026-12-07T18:30:00Z"));
        let before = Ts::from_unix_ms(start.unix_ms() - 1);
        let lines = [feed_line("A-1", "stage", "in_pr", before), feed_line("A-2", "stage", "merged", start)];
        let moves = moved(&lines, start);
        assert_eq!(moves.iter().map(|m| m.work.as_str()).collect::<Vec<_>>(), ["A-2"]);
    }

    /// Each item shows its newest move only, newest first; a passing CI run is no move, a failing one is, for every
    /// item on its PR; a feed with nothing in it moves nothing.
    #[test]
    fn each_item_shows_its_newest_move() {
        let start = ts("2026-12-07T00:00:00Z");
        let cases: [(&str, Vec<FeedLine>, Vec<(&str, &str)>); 5] = [
            ("empty", vec![], vec![]),
            ("CI passed", vec![feed_line("A-1", "ci", "passed", ts("2026-12-07T09:00:00Z"))], vec![]),
            (
                "CI failed",
                vec![feed_line("A-1", "ci", "failed", ts("2026-12-07T09:00:00Z"))],
                vec![("A-1", "CI failed")],
            ),
            (
                "CI failed on a PR for two items",
                vec![feed_line_on(&["A-1", "A-2"], "ci", "failed", ts("2026-12-07T09:00:00Z"))],
                vec![("A-1", "CI failed"), ("A-2", "CI failed")],
            ),
            (
                "newest per item",
                vec![
                    feed_line("A-1", "stage", "building", ts("2026-12-07T08:00:00Z")),
                    feed_line("A-2", "stage", "in_pr", ts("2026-12-07T09:00:00Z")),
                    feed_line("A-1", "stage", "in_pr", ts("2026-12-07T10:00:00Z")),
                    feed_line("A-1", "ci", "passed", ts("2026-12-07T11:00:00Z")),
                ],
                vec![("A-1", "PR opened"), ("A-2", "PR opened")],
            ),
        ];
        for (case, lines, want) in cases {
            let got: Vec<(String, String)> = moved(&lines, start).into_iter().map(|m| (m.work, m.what)).collect();
            let want: Vec<(String, String)> = want.into_iter().map(|(w, s)| (w.to_owned(), s.to_owned())).collect();
            assert_eq!(got, want, "{case}");
        }
    }

    /// A move names its PR and who made it, each only when known.
    #[test]
    fn a_move_names_its_pr_and_who_made_it() {
        let pr =
            FeedPr { url: "https://github.com/acme/app/pull/12".into(), number: 12, title: None, state: PrState::Open };
        let at = ts("2026-12-07T09:00:00Z");
        let with = |pr: Option<FeedPr>, who: &str| {
            line(&FeedLine { pr, who: who.into(), ..feed_line("A-1", "stage", "in_pr", at) }).remove(0).detail
        };
        assert_eq!(with(Some(pr.clone()), "Kaze").as_deref(), Some("PR #12 · Kaze"));
        assert_eq!(with(Some(pr), "").as_deref(), Some("PR #12"));
        assert_eq!(with(None, "Kaze").as_deref(), Some("Kaze"));
        assert_eq!(with(None, ""), None);
    }

    #[test]
    fn a_stage_reads_as_what_happened() {
        assert_eq!(reached("merged"), (Tone::Merged, "Merged".to_owned()));
        assert_eq!(reached("waiting_merge"), (Tone::Plain, "Moved to waiting merge".to_owned()));
    }
}
