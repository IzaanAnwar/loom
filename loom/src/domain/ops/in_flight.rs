//! Work in flight on Today: open items grouped by what they wait on (a run, a review or a release), checked against
//! the work a person can carry at once and against merged work left waiting to ship.

use std::collections::BTreeMap;

use serde::Serialize;

use super::today_board::Row;
use crate::clock::Ts;
use crate::domain::model::Stage;

/// Building plus In review a person carries before Today warns: three to four parallel threads is what people hold.
pub const LIMIT: usize = 4;
/// Days merged work may wait for a release before Today nudges.
pub const SHIP_DAYS: u32 = 2;
const DAY_MS: i64 = 24 * 60 * 60_000;

/// Rows by what they wait on: a run (building), a review (in review) or a release (merged, on QA or verified).
#[derive(Debug, Default, Serialize)]
pub struct InFlight<'a> {
    pub building: Vec<&'a Row>,
    pub in_review: Vec<&'a Row>,
    pub merged: Vec<&'a Row>,
}

impl<'a> InFlight<'a> {
    pub fn group(rows: &'a [Row]) -> Self {
        let mut groups = Self::default();
        for row in rows {
            match waits_on(row.stage) {
                Waits::Run => groups.building.push(row),
                Waits::Review => groups.in_review.push(row),
                Waits::Release => groups.merged.push(row),
            }
        }
        groups
    }

    /// Each person's Building plus In review against `limit`, and merged work waiting longer than `ship_days`.
    pub fn check(&self, me: &str, now: Ts, limit: usize, ship_days: u32) -> Flight {
        let items = self.building.iter().chain(&self.in_review).chain(&self.merged).map(|row| Item {
            stage: row.stage,
            person: row.accountable_id.as_deref(),
            since: row.stage_since.or(row.state_since),
        });
        flight(items, me, now, limit, ship_days)
    }
}

enum Waits {
    Run,
    Review,
    Release,
}

fn waits_on(stage: Stage) -> Waits {
    match stage {
        Stage::InPr => Waits::Review,
        Stage::Merged | Stage::OnQa | Stage::QaVerified => Waits::Release,
        _ => Waits::Run,
    }
}

/// What the checks read of an item in flight.
struct Item<'a> {
    stage: Stage,
    person: Option<&'a str>,
    /// When it reached its stage.
    since: Option<Ts>,
}

fn flight<'a>(items: impl IntoIterator<Item = Item<'a>>, me: &str, now: Ts, limit: usize, ship_days: u32) -> Flight {
    let mut load: BTreeMap<String, usize> = BTreeMap::new();
    let cutoff = now.unix_ms() - i64::from(ship_days) * DAY_MS;
    let mut waiting = 0;
    for item in items {
        match waits_on(item.stage) {
            Waits::Release => waiting += usize::from(item.since.is_some_and(|at| at.unix_ms() < cutoff)),
            Waits::Run | Waits::Review => {
                let person = item.person.filter(|p| !p.is_empty()).unwrap_or(me);
                *load.entry(person.to_owned()).or_default() += 1;
            }
        }
    }
    let mut over: Vec<(&String, &usize)> = load.iter().filter(|(_, n)| **n > limit).collect();
    over.sort_by_key(|(person, n)| (person.as_str() != me, std::cmp::Reverse(**n)));
    let mut warnings: Vec<Warning> = over
        .into_iter()
        .map(|(person, &count)| Warning {
            kind: WarningKind::OverLimit,
            person: Some(person.clone()),
            count,
            title: if person == me {
                format!("You have {count} in Building and In review; your limit is {limit}")
            } else {
                format!("{person} has {count} in Building and In review; the limit is {limit}")
            },
            detail: "Finish or hand off one before starting another. Merged work doesn't count.",
        })
        .collect();
    if waiting > 0 {
        let items = if waiting == 1 { "1 merged item has".to_owned() } else { format!("{waiting} merged items have") };
        let days = if ship_days == 1 { "day" } else { "days" };
        warnings.push(Warning {
            kind: WarningKind::WaitingToShip,
            person: None,
            count: waiting,
            title: format!("{items} waited more than {ship_days} {days} to ship"),
            detail: "A release to QA or prod moves them on.",
        });
    }
    Flight { limit, ship_days, load, warnings }
}

/// What Today says about the work in flight.
#[derive(Debug, PartialEq, Serialize)]
pub struct Flight {
    pub limit: usize,
    pub ship_days: u32,
    /// Building plus In review, per person.
    pub load: BTreeMap<String, usize>,
    pub warnings: Vec<Warning>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Warning {
    pub kind: WarningKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub count: usize,
    pub title: String,
    pub detail: &'static str,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    OverLimit,
    WaitingToShip,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(stage: Stage, person: &'static str, since: &str) -> Item<'static> {
        Item { stage, person: Some(person), since: Some(since.parse().unwrap()) }
    }

    /// Building plus In review counts against each person's limit; merged work never does, and once it is older than
    /// the ship window it gets its own nudge.
    #[test]
    fn flight_warns_per_person_and_nudges_old_merged_work() {
        let now: Ts = "2026-12-16T12:00:00Z".parse().unwrap();
        let (old, fresh) = ("2026-12-10T12:00:00Z", "2026-12-16T09:00:00Z");
        let items = || {
            let mut items = vec![];
            for _ in 0..3 {
                items.push(item(Stage::Building, "sam", fresh));
                items.push(item(Stage::InPr, "sam", fresh));
            }
            items.push(item(Stage::Building, "maya", fresh));
            items.push(item(Stage::Merged, "sam", old));
            items.push(item(Stage::OnQa, "sam", old));
            items.push(item(Stage::Merged, "sam", fresh));
            items
        };
        let view = flight(items(), "sam", now, 4, 2);
        let titles: Vec<&str> = view.warnings.iter().map(|w| w.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "You have 6 in Building and In review; your limit is 4",
                "2 merged items have waited more than 2 days to ship"
            ]
        );
        assert_eq!(view.load["maya"], 1);
        assert_eq!(
            flight(items(), "sam", now, 8, 1).warnings[0].title,
            "2 merged items have waited more than 1 day to ship"
        );
        assert!(flight(items(), "sam", now, 8, 30).warnings.is_empty());
    }

    /// Merged, on QA and verified items wait for a release; a PR waits for a review; the rest waits for a run.
    #[test]
    fn each_stage_waits_on_one_thing() {
        for stage in [Stage::Merged, Stage::OnQa, Stage::QaVerified] {
            assert!(matches!(waits_on(stage), Waits::Release), "{stage:?}");
        }
        assert!(matches!(waits_on(Stage::InPr), Waits::Review));
        assert!(matches!(waits_on(Stage::Building), Waits::Run));
        assert!(matches!(waits_on(Stage::Planned), Waits::Run));
    }
}
