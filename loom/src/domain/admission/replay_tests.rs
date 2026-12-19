//! A replay of 19 Dec (fixture, not the live database): when each waiting build would have started under the old rule
//! (free disk now over a 10 GB floor) and under measured admission, and what held each one meanwhile.

use serde::Deserialize;

use super::*;
use crate::domain::build_cost::{Sample, estimate};

const GB: f64 = (1u64 << 30) as f64;

#[derive(Deserialize)]
struct Day {
    memory_total_gb: f64,
    old_floor_gb: f64,
    new_floor_gb: f64,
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
    let floor = if rule == Rule::Old { d.old_floor_gb } else { d.new_floor_gb };
    let g = GuardConfig {
        min_disk_gb: floor,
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
        })
        .collect();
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
                .map(|(r, _)| Running { cost: estimate(&history, &r.kind), disk_used: 0, memory_used: 0 })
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

/// The old rule held every build on the 10 GB floor until the disk crossed it at the very end of the day's window,
/// and on swap before that; a free heavy slot changed nothing.
#[test]
fn the_old_rule_held_every_build_for_hours() {
    let o = replay(Rule::Old);
    assert_eq!(starts(&o), vec![Some("10:00"), None, None, None, None], "{o:#?}");
    assert!(o.iter().all(|o| o.held_by.contains(&"disk".to_string())), "{o:#?}");
    assert!(o[0].held_by.contains(&"swap".to_string()), "morning swap with memory low: {o:#?}");
}

/// Measured admission: until 07:30 free memory is under the owner's 30%, so swap (7-8 GB, limit 6) holds every
/// build, and the replay says swap. Then the disk holds them: free disk less a warm run's measured 1.2 GB peak stays
/// under the 8 GB floor until 08:50. From then one build at a time starts (a second needs swap under 6 GB), each as
/// the one before ends. The cold build's measured 4 GB peak never fits, and its refusal names the numbers.
#[test]
fn measured_admission_starts_builds_when_their_cost_fits() {
    let o = replay(Rule::Measured);
    assert_eq!(starts(&o), vec![Some("08:50"), Some("09:10"), Some("09:30"), Some("09:50"), None], "{o:#?}");
    assert_eq!(held(&o)[0], vec!["swap", "disk"], "swap first, then the disk: {o:#?}");
    assert!(o[1].held_by.contains(&"memory_room".to_string()), "a second run's memory peak too: {o:#?}");
    let cold = &o[4];
    assert!(cold.last_why.contains("loom cargo test cold: 4.0 GB disk"), "the cold build says its cost: {cold:#?}");
    assert!(cold.last_why.contains("for builds leaves"), "and the disk left after it: {cold:#?}");
}

/// Freeing what loom can prove unused (3 GB) when a build does not fit removes the disk wait: the first build starts
/// at 07:30, the first moment swap stops holding it, and the rest follow one at a time. Reclaiming disk frees no
/// memory, so the swap-bound part of the wait stays.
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
    println!("{:<22} {:<9} {:<20} {:<20} {:<20}", "build", "asked", "old rule", "measured", "with reclaim");
    for (i, b) in d.builds.iter().enumerate() {
        let cells: Vec<String> = rules.iter().map(|r| wait(b, &r[i])).collect();
        println!("{:<22} {:<9} {:<20} {:<20} {:<20}", b.name, b.requested, cells[0], cells[1], cells[2]);
        println!("{:<32} held by: {}", "", rules[1][i].held_by.join(", "));
    }
    assert_eq!(rules[0].len(), d.builds.len());
}
