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

/// An 8 GB disk floor and 6 GB of swap.
fn guard() -> GuardConfig {
    GuardConfig { min_disk_gb: 8.0, ..GuardConfig::default() }
}

fn cost(disk_gb: f64, memory_gb: f64) -> BuildCost {
    BuildCost {
        repo: "loom".into(),
        disk_peak: gbs(disk_gb),
        memory_peak: gbs(memory_gb),
        basis: Basis::Repo { runs: 5 },
    }
}

/// A running build whose tree holds `memory_used` GB now; its whole disk peak stays reserved until it ends.
fn running(disk_peak: f64, memory_peak: f64, memory_used: f64) -> Running {
    Running { cost: cost(disk_peak, memory_peak), memory_used: gbs(memory_used) }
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
        // Alone or not, a run never starts below the owner's floor; loom frees disk first.
        (
            "alone, over the floor now but not after its peak: it waits",
            machine(50.0, 1.0, 9.0),
            vec![],
            cost(1.5, 3.3),
            vec!["disk"],
        ),
        (
            "beside another run, the peak must fit above the floor",
            machine(50.0, 1.0, 10.0),
            vec![running(1.0, 1.0, 1.0)],
            cost(1.5, 1.0),
            vec!["disk"],
        ),
        (
            "exactly the floor left after the peaks is fine",
            machine(50.0, 1.0, 10.5),
            vec![running(1.0, 1.0, 1.0)],
            cost(1.5, 1.0),
            vec![],
        ),
        (
            "cost unknown and alone: the floor on free disk now",
            machine(50.0, 1.0, 9.0),
            vec![],
            BuildCost::unknown("k"),
            vec![],
        ),
        ("cost unknown under the floor", machine(50.0, 1.0, 7.5), vec![], BuildCost::unknown("k"), vec!["disk"]),
        (
            "cost unknown beside another run: one at a time",
            machine(50.0, 1.0, 40.0),
            vec![running(0.0, 0.0, 0.0)],
            BuildCost::unknown("k"),
            vec!["unmeasured"],
        ),
        (
            "alone under the floor: the owner's limit still holds",
            machine(50.0, 1.0, 7.5),
            vec![],
            cost(1.0, 1.0),
            vec!["disk"],
        ),
        (
            "a running build keeps its whole peak, whatever it wrote",
            machine(50.0, 1.0, 11.0),
            vec![running(2.0, 1.0, 1.0)],
            cost(1.5, 1.0),
            vec!["disk"],
        ),
        (
            "free memory must cover the build's memory peak",
            machine(18.0, 1.0, 20.0),
            vec![running(0.5, 1.0, 1.0)],
            cost(1.0, 3.3),
            vec!["memory_room"],
        ),
        (
            "and the running builds' remaining memory too",
            machine(35.0, 1.0, 20.0),
            vec![running(1.0, 5.0, 2.0)],
            cost(1.0, 3.3),
            vec!["memory_room"],
        ),
        (
            "a run admitted but not started yet counts its whole peak",
            machine(80.0, 1.0, 12.0),
            vec![running(2.0, 1.0, 0.0)],
            cost(2.5, 1.0),
            vec!["disk"],
        ),
        ("swap over the owner's limit with memory low", machine(20.0, 7.5, 20.0), vec![], cost(1.0, 1.0), vec!["swap"]),
        (
            "swap over the limit with memory free counts only for a second run",
            machine(40.0, 7.5, 20.0),
            vec![],
            cost(1.0, 1.0),
            vec![],
        ),
        (
            "a second run needs swap under the limit",
            machine(40.0, 7.5, 20.0),
            vec![running(1.0, 1.0, 1.0)],
            cost(1.0, 1.0),
            vec!["swap"],
        ),
    ];
    for (name, f, run, c, refused) in rows {
        let v = admit(&f, &g, &run, &c);
        assert_eq!(failed(&v), refused, "{name}: {}", v.why);
        assert_eq!(v.ok, refused.is_empty(), "{name}");
    }
}

/// A refusal names the measurements behind it, so the owner sees why a build waits.
#[test]
fn a_refusal_says_the_numbers() {
    let other = [running(0.0, 0.0, 0.0)];
    let v = admit(&machine(50.0, 1.0, 9.0), &guard(), &other, &cost(1.5, 3.3));
    assert!(v.why.contains("free disk 9 GB less 1.5 GB for builds leaves 7.5 GB (needs 8 GB)"), "{}", v.why);
    assert!(v.why.contains("loom: 1.5 GB disk, 3.3 GB memory (5 runs)"), "{}", v.why);
    let other = [running(0.0, 0.0, 0.0)];
    let v = admit(&machine(18.0, 1.0, 20.0), &guard(), &other, &cost(1.0, 3.3));
    assert!(v.why.contains("free memory 2.9 GB (builds need 3.3 GB)"), "{}", v.why);
}

/// A run alone on the machine whose measured cost does not fit waits like any other (the owner's floor
/// is his), and its refusal names its cost, so the wait says what would let it in.
#[test]
fn a_lone_run_that_does_not_fit_waits_and_says_its_cost() {
    let v = admit(&machine(50.0, 1.0, 9.0), &guard(), &[], &cost(4.0, 3.3));
    assert!(!v.ok, "{v:?}");
    assert!(v.why.contains("leaves 5 GB (needs 8 GB)") && v.why.contains("4.0 GB disk"), "{}", v.why);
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
        (
            "no build measured yet: the owner's ceiling alone",
            machine(50.0, 1.0, 20.0),
            vec![],
            0,
            BuildCost::unknown("k"),
            None,
        ),
        (
            "disk above the floor divided by a build's peak",
            machine(80.0, 1.0, 14.0),
            vec![],
            0,
            cost(1.5, 1.0),
            Some(4),
        ),
        ("memory is the tighter one", machine(30.0, 1.0, 40.0), vec![], 0, cost(1.0, 1.5), Some(3)),
        (
            "the running builds' remaining peaks come off first",
            machine(80.0, 1.0, 14.0),
            vec![running(3.0, 1.0, 1.0)],
            0,
            cost(1.5, 1.0),
            Some(2),
        ),
        ("under the floor: none", machine(80.0, 1.0, 7.0), vec![], 0, cost(1.5, 1.0), Some(0)),
        ("swap over the limit with memory low: none", machine(20.0, 7.5, 40.0), vec![], 0, cost(1.0, 1.0), Some(0)),
        (
            "a heavy run already waits for the machine: none",
            machine(80.0, 1.0, 40.0),
            vec![],
            1,
            cost(1.0, 1.0),
            Some(0),
        ),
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

/// Two cold runs with no measurement anywhere never both start: an unknown cost reserves nothing, so the second waits
/// for the first to end and be measured, at any free disk.
#[test]
fn two_unmeasured_runs_never_both_start() {
    let first = Running { cost: BuildCost::unknown("loom"), memory_used: 0 };
    let v = admit(&machine(50.0, 1.0, 9.0), &guard(), &[first.clone()], &BuildCost::unknown("loom"));
    assert!(!v.ok, "a second unmeasured build beside a first is admitted: {v:?}");
    assert!(v.why.contains("one at a time until one is"), "{}", v.why);
    assert!(admit(&machine(50.0, 1.0, 9.0), &guard(), &[], &BuildCost::unknown("loom")).ok, "alone it goes");
}

/// A run admitted before anything was measured reserves nothing, so a measured run waits for it too: two cold builds
/// never go at once with one of them reserved.
#[test]
fn a_measured_run_waits_for_an_unmeasured_one() {
    let first = Running { cost: BuildCost::unknown("loom"), memory_used: 0 };
    let v = admit(&machine(50.0, 1.0, 40.0), &guard(), &[first], &cost(3.0, 1.0));
    assert!(!v.ok, "a measured run starts beside one that reserves nothing: {v:?}");
    assert!(v.why.contains("with no measured cost"), "{}", v.why);
    let measured = Running { cost: cost(3.0, 1.0), memory_used: 0 };
    assert!(
        admit(&machine(50.0, 1.0, 40.0), &guard(), &[measured], &cost(3.0, 1.0)).ok,
        "beside a measured one it goes"
    );
}
