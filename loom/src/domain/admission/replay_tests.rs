//! A replay of 19 Dec (fixture, not the live database): when each waiting build would have started under the old rule
//! (free disk now over the floor) and under measured admission, both at the same floor (the owner's 8 GB; C7 of review
//! r1: the first version ran the old rule at 10 GB and credited the lower floor to the new rule), and what held each
//! one meanwhile. Every cost in the fixture is reconstructed from the day's report, none measured (R-136).

use serde::Deserialize;

use super::*;
use crate::domain::build_cost::{Sample, estimate};

const GB: f64 = (1u64 << 30) as f64;

#[derive(Deserialize)]
struct Day {
    memory_total_gb: f64,
    floor_gb: f64,
    max_swap_gb: f64,
    swap_counts_below_free_pct: f64,
    heavy_holders: usize,
    reclaimable_gb: f64,
    history: Vec<Measured>,
    builds: Vec<Build>,
    samples: Vec<Tick>,
}

#[derive(Deserialize)]
struct Measured {
    kind: String,
    disk_peak_gb: f64,
    disk_growth_gb: f64,
    memory_peak_gb: f64,
    overlapped: bool,
}

#[derive(Deserialize)]
struct Build {
    name: String,
    kind: String,
    requested: String,
    minutes: u32,
}

#[derive(Deserialize)]
struct Tick {
    at: String,
    free_memory_pct: f64,
    swap_gb: f64,
    disk_gb: f64,
}

fn day() -> Day {
    serde_json::from_str(include_str!("../../../fixtures/capacity/2026-12-19.json")).unwrap()
}

fn minute(hhmm: &str) -> u32 {
    let (h, m) = hhmm.split_once(':').unwrap();
    h.parse::<u32>().unwrap() * 60 + m.parse::<u32>().unwrap()
}

fn hhmm(m: u32) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

#[derive(Clone, Copy, PartialEq)]
enum Rule {
    /// Before CER-919: free disk now over the floor, then a free heavy slot.
    Old,
    /// Measured admission, without reclaim.
    Measured,
    /// Measured admission, freeing what loom can prove unused when a build does not fit.
    MeasuredWithReclaim,
}

#[derive(Debug, PartialEq)]
struct Outcome {
    name: String,
    start: Option<String>,
    /// The checks that held the build, in the order they first did.
    held_by: Vec<String>,
    /// The last refusal, with its numbers.
    last_why: String,
}

fn replay(rule: Rule) -> Vec<Outcome> {
    let d = day();
    let g = GuardConfig {
        min_disk_gb: d.floor_gb,
        max_swap_gb: d.max_swap_gb,
        swap_counts_below_free_pct: d.swap_counts_below_free_pct,
        ..GuardConfig::default()
    };
    let history: Vec<Sample> = d
        .history
        .iter()
        .map(|h| Sample {
            kind: h.kind.clone(),
            disk_peak: (h.disk_peak_gb * GB) as u64,
            disk_growth: (h.disk_growth_gb * GB) as u64,
            memory_peak: (h.memory_peak_gb * GB) as u64,
            overlapped: h.overlapped,
            at: None,
            volume: false,
        })
        .collect();
    let now_ts: crate::clock::Ts = "2026-12-19T12:00:00Z".parse().unwrap();
    let estimate = |h: &[Sample], kind: &str| estimate(h, kind, now_ts);
    let mut starts: Vec<Option<u32>> = vec![None; d.builds.len()];
    let mut outcomes: Vec<Outcome> = d
        .builds
        .iter()
        .map(|b| Outcome { name: b.name.clone(), start: None, held_by: vec![], last_why: String::new() })
        .collect();
    let mut reclaimed = 0.0;
    for tick in &d.samples {
        let now = minute(&tick.at);
        for (i, b) in d.builds.iter().enumerate() {
            if starts[i].is_some() || minute(&b.requested) > now {
                continue;
            }
            let running: Vec<Running> = d
                .builds
                .iter()
                .zip(&starts)
                .filter(|(r, s)| s.is_some_and(|s| now < s + r.minutes))
                .map(|(r, _)| Running {
                    cost: estimate(&history, &r.kind),
                    disk_free_start: 0,
                    target: None,
                    target_start: 0,
                    target_size: 0,
                    memory_used: 0,
                })
                .collect();
            let facts = |disk_gb: f64| Facts {
                free_memory_pct: Some(tick.free_memory_pct),
                swap_used_bytes: Some((tick.swap_gb * GB) as u64),
                disk_free_bytes: Some((disk_gb * GB) as u64),
                disk_path: None,
                load_1m: Some(4.0),
                cpus: Some(10),
                memory_total_bytes: Some((d.memory_total_gb * GB) as u64),
            };
            let decide = |disk_gb: f64| match rule {
                Rule::Old => crate::domain::health::admit(&facts(disk_gb), &g, running.len() as u32),
                _ => admit(&facts(disk_gb), &g, &running, &estimate(&history, &b.kind)),
            };
            let mut v = decide(tick.disk_gb + reclaimed);
            let short_of_disk = v.checks.iter().any(|c| c.name == "disk" && !c.ok);
            if !v.ok && short_of_disk && rule == Rule::MeasuredWithReclaim && reclaimed == 0.0 {
                reclaimed = d.reclaimable_gb;
                v = decide(tick.disk_gb + reclaimed);
            }
            let slot_free = running.len() < d.heavy_holders;
            if v.ok && slot_free {
                starts[i] = Some(now);
                outcomes[i].start = Some(tick.at.clone());
                continue;
            }
            let o = &mut outcomes[i];
            for c in v.checks.iter().filter(|c| !c.ok) {
                if !o.held_by.contains(&c.name) {
                    o.held_by.push(c.name.clone());
                }
            }
            if v.ok && !o.held_by.iter().any(|h| h == "slot") {
                o.held_by.push("slot".into());
            }
            o.last_why = if v.ok { "both heavy slots busy".into() } else { v.why };
        }
    }
    outcomes
}

fn starts(o: &[Outcome]) -> Vec<Option<&str>> {
    o.iter().map(|o| o.start.as_deref()).collect()
}

fn held(o: &[Outcome]) -> Vec<Vec<&str>> {
    o.iter().map(|o| o.held_by.iter().map(String::as_str).collect()).collect()
}

/// The old rule at the owner's 8 GB floor: swap (7-8 GB with free memory under 30%) holds every build until 07:30,
/// then the disk floor and the joining rule start them one at a time; a free heavy slot changed nothing.
#[test]
fn the_old_rule_held_every_build_for_hours() {
    let o = replay(Rule::Old);
    assert_eq!(starts(&o), vec![Some("07:30"), Some("08:30"), Some("08:50"), Some("09:10"), Some("09:30")], "{o:#?}");
    assert_eq!(held(&o)[0], vec!["swap"], "{o:#?}");
    assert!(o[1..].iter().all(|o| o.held_by.contains(&"disk".to_string())), "{o:#?}");
}

/// C7 (review r1), C16 (review r2), R-136: at the same floor, measured admission without reclaim starts every build
/// later than the old rule, and the cold one not by 10:00. That is the floor kept: the old rule started a build when
/// free disk was over the floor now (07:30, 9 GB), and its 1.2 GB peak then took the disk under it; measured admission
/// waits until the peak fits above the floor (08:50), alone on the machine or not, and the cold build's 4 GB peak never
/// fits that morning. Its refusals name the numbers. Admission never runs without reclaim in loom: the next test is the
/// rule as it runs. Running builds are charged their whole peak here (the day recorded no target folder sizes), the
/// upper bound of the new rule.
#[test]
fn measured_admission_alone_keeps_the_floor_and_starts_later() {
    let (old, o) = (replay(Rule::Old), replay(Rule::Measured));
    let later = vec![Some("08:50"), Some("09:10"), Some("09:30"), Some("09:50"), None];
    assert_eq!(starts(&o), later, "{o:#?}");
    for (old, new) in starts(&old).iter().zip(starts(&o)) {
        assert!(new.is_none_or(|n| Some(n) >= *old), "never sooner than the old rule: {old:?} {new:?}");
    }
    assert!(held(&o)[0].contains(&"swap") && held(&o)[0].contains(&"disk"), "{o:#?}");
    assert!(o[1].held_by.contains(&"memory_room".to_string()), "a second run's memory peak too: {o:#?}");
    let cold = &o[4];
    assert!(cold.last_why.contains("loom cargo test cold: 4.0 GB disk"), "the cold build says its cost: {cold:#?}");
}

/// The rule as loom runs it: when a build does not fit, loom frees what it can prove unused (3 GB, reconstructed) first.
/// The first build starts at 07:30, the first moment swap stops holding it, as under the old rule; the rest start 40
/// minutes sooner than the old rule, one at a time, the cold one included, each with its peak above the floor.
/// Reclaiming disk frees no memory, so the swap-bound part of the wait stays.
#[test]
fn reclaim_removes_the_disk_wait_and_not_the_swap_wait() {
    let o = replay(Rule::MeasuredWithReclaim);
    let wanted = vec![Some("07:30"), Some("07:50"), Some("08:10"), Some("08:30"), Some("08:50")];
    assert_eq!(starts(&o), wanted, "{o:#?}");
    assert_eq!(held(&o)[0], vec!["swap"], "only swap held the first build: {o:#?}");
}

/// The three rules side by side, each build's wait from its request (`cargo test replay -- --nocapture`).
#[test]
fn the_day_side_by_side() {
    let d = day();
    let rules = [replay(Rule::Old), replay(Rule::Measured), replay(Rule::MeasuredWithReclaim)];
    let wait = |b: &Build, o: &Outcome| match &o.start {
        Some(s) => format!("{s} (+{} min)", minute(s) - minute(&b.requested)),
        None => format!("not by {}", hhmm(minute(&d.samples.last().unwrap().at))),
    };
    println!("floor {} GB for every rule; every cost is reconstructed, none measured", d.floor_gb);
    println!("{:<22} {:<9} {:<20} {:<20} {:<20}", "build", "asked", "old rule", "measured", "with reclaim");
    for (i, b) in d.builds.iter().enumerate() {
        let cells: Vec<String> = rules.iter().map(|r| wait(b, &r[i])).collect();
        println!("{:<22} {:<9} {:<20} {:<20} {:<20}", b.name, b.requested, cells[0], cells[1], cells[2]);
        println!("{:<32} held by: {}", "", rules[1][i].held_by.join(", "));
    }
    assert_eq!(rules[0].len(), d.builds.len());
}
