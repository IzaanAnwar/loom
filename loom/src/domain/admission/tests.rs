use super::*;
use crate::domain::build_cost::Basis;

const GB: u64 = 1 << 30;

fn gbs(g: f64) -> u64 {
    (g * GB as f64) as u64
}

/// A 16 GB laptop with 10 cores.
fn machine(free_memory_pct: f64, swap_gb: f64, disk_gb: f64) -> Facts {
    Facts {
        free_memory_pct: Some(free_memory_pct),
        swap_used_bytes: Some(gbs(swap_gb)),
        disk_free_bytes: Some(gbs(disk_gb)),
        disk_path: None,
        load_1m: Some(4.0),
        cpus: Some(10),
        memory_total_bytes: Some(16 * GB),
    }
}

/// The owner's limits on 19 Dec: an 8 GB disk floor, 6 GB of swap.
fn guard() -> GuardConfig {
    GuardConfig { min_disk_gb: 8.0, ..GuardConfig::default() }
}

fn cost(disk_gb: f64, memory_gb: f64) -> BuildCost {
    BuildCost {
        kind: "loom cargo test warm".into(),
        disk_peak: gbs(disk_gb),
        disk_growth: gbs(disk_gb / 3.0),
        memory_peak: gbs(memory_gb),
        basis: Basis::Measured { runs: 5 },
    }
}

fn running(disk_peak: f64, memory_peak: f64, disk_used: f64, memory_used: f64) -> Running {
    Running { cost: cost(disk_peak, memory_peak), disk_used: gbs(disk_used), memory_used: gbs(memory_used) }
}

fn failed(v: &Verdict) -> Vec<&str> {
    v.checks.iter().filter(|c| !c.ok).map(|c| c.name.as_str()).collect()
}

/// A row: what it shows, the machine, the running builds, the candidate's cost, and the checks that refuse.
type AdmitRow = (&'static str, Facts, Vec<Running>, BuildCost, Vec<&'static str>);
/// A row: what it shows, the machine, the running builds, machine waiters, a build's cost, and the extra builders.
type RoomRow = (&'static str, Facts, Vec<Running>, usize, BuildCost, Option<u32>);

/// Each row: free memory %, swap GB, free disk GB, running builds, the candidate's cost, and the checks that refuse.
#[test]
fn admission_table() {
    let g = guard();
    let rows: Vec<AdmitRow> = vec![
        ("room for the build's peak above the floor", machine(50.0, 1.0, 12.0), vec![], cost(1.5, 3.3), vec![]),
        ("disk free now is over the floor, but not after the build's peak", machine(50.0, 1.0, 9.0), vec![], cost(1.5, 3.3), vec!["disk"]),
        ("exactly the floor left after the peak is fine", machine(50.0, 1.0, 9.5), vec![], cost(1.5, 3.3), vec![]),
        ("cost unknown: today's rule, the floor on free disk now", machine(50.0, 1.0, 9.0), vec![], BuildCost::unknown("k"), vec![]),
        ("cost unknown under the floor", machine(50.0, 1.0, 7.5), vec![], BuildCost::unknown("k"), vec!["disk"]),
        ("a running build's remaining peak counts", machine(50.0, 1.0, 10.5), vec![running(2.0, 2.0, 0.5, 2.0)], cost(1.5, 1.0), vec!["disk"]),
        ("a running build past its peak needs no more", machine(50.0, 1.0, 11.0), vec![running(2.0, 2.0, 2.0, 2.0)], cost(1.5, 1.0), vec![]),
        ("free memory must cover the build's memory peak", machine(18.0, 1.0, 20.0), vec![], cost(1.0, 3.3), vec!["memory_room"]),
        ("and the running builds' remaining memory too", machine(35.0, 1.0, 20.0), vec![running(1.0, 5.0, 1.0, 2.0)], cost(1.0, 3.3), vec!["memory_room"]),
        ("swap over the owner's limit with memory low", machine(20.0, 7.5, 20.0), vec![], cost(1.0, 1.0), vec!["swap"]),
        ("swap over the limit with memory free counts only for a second run", machine(40.0, 7.5, 20.0), vec![], cost(1.0, 1.0), vec![]),
        ("a second run needs swap under the limit", machine(40.0, 7.5, 20.0), vec![running(1.0, 1.0, 1.0, 1.0)], cost(1.0, 1.0), vec!["swap"]),
    ];
    for (name, f, run, c, refused) in rows {
        let v = admit(&f, &g, &run, &c);
        assert_eq!(failed(&v), refused, "{name}: {}", v.why);
        assert_eq!(v.ok, refused.is_empty(), "{name}");
    }
}

/// A refusal names the measurements behind it, so the owner sees why a build waits (R-136).
#[test]
fn a_refusal_says_the_numbers() {
    let v = admit(&machine(50.0, 1.0, 9.0), &guard(), &[], &cost(1.5, 3.3));
    assert!(v.why.contains("free disk 9 GB less 1.5 GB for builds leaves 7.5 GB (needs 8 GB)"), "{}", v.why);
    assert!(v.why.contains("loom cargo test warm: 1.5 GB disk, 3.3 GB memory (5 runs)"), "{}", v.why);
    let v = admit(&machine(18.0, 1.0, 20.0), &guard(), &[], &cost(1.0, 3.3));
    assert!(v.why.contains("free memory 2.9 GB (builds need 3.3 GB)"), "{}", v.why);
}

/// An unread fact never refuses, as before.
#[test]
fn an_unread_fact_never_refuses() {
    let v = admit(&Facts::default(), &guard(), &[], &cost(5.0, 5.0));
    assert!(v.ok, "{}", v.why);
}

/// Each row: free memory %, swap GB, free disk GB, running builds, heavy runs waiting on the machine, the
/// per-builder cost, and how many more builders fit.
#[test]
fn builder_room_table() {
    let g = guard();
    let rows: Vec<RoomRow> = vec![
        ("no build measured yet: the owner's ceiling alone", machine(50.0, 1.0, 20.0), vec![], 0, BuildCost::unknown("k"), None),
        ("disk above the floor divided by a build's peak", machine(80.0, 1.0, 14.0), vec![], 0, cost(1.5, 1.0), Some(4)),
        ("memory is the tighter one", machine(30.0, 1.0, 40.0), vec![], 0, cost(1.0, 1.5), Some(3)),
        ("the running builds' remaining peaks come off first", machine(80.0, 1.0, 14.0), vec![running(3.0, 1.0, 0.0, 1.0)], 0, cost(1.5, 1.0), Some(2)),
        ("under the floor: none", machine(80.0, 1.0, 7.0), vec![], 0, cost(1.5, 1.0), Some(0)),
        ("swap over the limit with memory low: none", machine(20.0, 7.5, 40.0), vec![], 0, cost(1.0, 1.0), Some(0)),
        ("a heavy run already waits for the machine: none", machine(80.0, 1.0, 40.0), vec![], 1, cost(1.0, 1.0), Some(0)),
    ];
    for (name, f, run, waiters, per, extra) in rows {
        let room = builder_room(&f, &g, &run, waiters, &per);
        assert_eq!(room.as_ref().map(|r| r.extra), extra, "{name}: {room:?}");
    }
    let r = builder_room(&machine(20.0, 7.5, 40.0), &g, &[], 0, &cost(1.0, 1.0)).unwrap();
    assert!(r.why.contains("swap used 7.5 GB (limit 6 GB)"), "{}", r.why);
    let r = builder_room(&machine(80.0, 1.0, 14.0), &g, &[], 0, &cost(1.5, 1.0)).unwrap();
    assert!(r.why.starts_with("6.0 GB disk above the floor, 12.8 GB free memory"), "{}", r.why);
}
