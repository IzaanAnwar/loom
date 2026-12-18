//! Work in flight on Today: open items grouped by what they wait on (a run, a review or a release), checked against
//! the work a person can carry at once and against merged work left waiting to ship.

use std::collections::BTreeMap;

use serde::Serialize;

use super::today_board::Row;
use crate::clock::{DAY_MS, Ts};
use crate::domain::model::Stage;

/// Building plus In review a person carries before Today warns: three to four parallel threads is what people hold.
pub const LIMIT: usize = 4;
/// Days merged work may wait for a release before Today nudges.
pub const SHIP_DAYS: u32 = 2;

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
                Some(Waits::Run) => groups.building.push(row),
                Some(Waits::Review) => groups.in_review.push(row),
                Some(Waits::Release) => groups.merged.push(row),
                None => {}
            }
        }
        groups
    }

    /// Each person's Building plus In review against `limit`, and merged work waiting longer than `ship_days`.
    pub fn check(&self, me: &str, now: Ts, limit: usize, ship_days: u32) -> Flight {
        let carried = self.building.iter().chain(&self.in_review).map(|row| row.accountable_id.as_deref());
        let merged = self.merged.iter().map(|row| row.stage_since.or(row.state_since));
        flight(carried, merged, me, now, limit, ship_days)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waits {
    Run,
    Review,
    Release,
}

/// What an item in flight waits on; nothing for one not started or already shipped.
fn waits_on(stage: Stage) -> Option<Waits> {
    match stage {
        Stage::Building => Some(Waits::Run),
        Stage::InPr => Some(Waits::Review),
        Stage::Merged | Stage::OnQa | Stage::QaVerified => Some(Waits::Release),
        Stage::Planned | Stage::InProd | Stage::Cancelled => None,
    }
}

/// `carried` names the person on each Building or In review item (an item with nobody on it is `me`'s); `merged`
/// says when each merged item reached its stage.
fn flight<'a>(
    carried: impl IntoIterator<Item = Option<&'a str>>,
    merged: impl IntoIterator<Item = Option<Ts>>,
    me: &str,
    now: Ts,
    limit: usize,
    ship_days: u32,
) -> Flight {
    let mut load: BTreeMap<String, usize> = BTreeMap::new();
    for person in carried {
        let person = person.filter(|p| !p.is_empty()).unwrap_or(me);
        *load.entry(person.to_owned()).or_default() += 1;
    }
    let cutoff = now.unix_ms() - i64::from(ship_days) * DAY_MS;
    let waiting = merged.into_iter().filter(|since| since.is_some_and(|at| at.unix_ms() < cutoff)).count();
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

    /// Building plus In review counts against each person's limit; merged work never does, and once it is older than
    /// the ship window it gets its own nudge.
    #[test]
    fn flight_warns_per_person_and_nudges_old_merged_work() {
        let now: Ts = "2026-12-16T12:00:00Z".parse().unwrap();
        let (old, fresh) = ("2026-12-10T12:00:00Z".parse().ok(), "2026-12-16T09:00:00Z".parse().ok());
        let carried = || [Some("sam"); 6].into_iter().chain([Some("maya")]);
        let merged = [old, old, fresh];
        let view = flight(carried(), merged, "sam", now, 4, 2);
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
            flight(carried(), merged, "sam", now, 8, 1).warnings[0].title,
            "2 merged items have waited more than 1 day to ship"
        );
        assert!(flight(carried(), merged, "sam", now, 8, 30).warnings.is_empty());
    }

    /// An item nobody is accountable for is the reader's to carry: it counts against my limit.
    #[test]
    fn an_unassigned_item_counts_against_me() {
        let now: Ts = "2026-12-16T12:00:00Z".parse().unwrap();
        let view = flight([None, Some(""), Some("sam")], [], "sam", now, 2, 2);
        assert_eq!(view.load, BTreeMap::from([("sam".to_owned(), 3)]));
        assert_eq!(view.warnings[0].title, "You have 3 in Building and In review; your limit is 2");
    }

    /// Building waits on a run, a PR on a review, merged, on QA and verified items on a release; a planned, shipped or
    /// cancelled item is not in flight.
    #[test]
    fn each_stage_waits_on_one_thing_or_nothing() {
        let table = [
            (Stage::Planned, None),
            (Stage::Building, Some(Waits::Run)),
            (Stage::InPr, Some(Waits::Review)),
            (Stage::Merged, Some(Waits::Release)),
            (Stage::OnQa, Some(Waits::Release)),
            (Stage::QaVerified, Some(Waits::Release)),
            (Stage::InProd, None),
            (Stage::Cancelled, None),
        ];
        assert_eq!(table.len(), Stage::ALL.len(), "every stage is decided");
        for (stage, waits) in table {
            assert_eq!(waits_on(stage), waits, "{stage:?}");
        }
    }
}
