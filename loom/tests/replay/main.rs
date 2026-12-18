//! `loom replay measure`. `fixtures/replay/synthetic.jsonl` is made-up events in the shape `replay::sanitize` gives,
//! covering each measure's rules and edge cases: they are loaded into a scratch store and measured through the
//! production reader, against hand-worked numbers and the pinned report. `fixtures/replay/report.json` holds the
//! measures of loom's own log (checked against a local snapshot, never committed); here it must be whole and carry
//! the definitions the code has. `asks` and `measures` pin each measure's definition on one shape each.

mod asks;
mod cases;
#[path = "../common/mod.rs"]
mod common;
mod log;
mod m1;
mod m4;
mod m5;
mod m7;
mod m8;
mod measures;

use std::path::Path;
use std::process::{Command, Output};

use common::Env;
use log::{fixture, load, part, report_at, row};
use loom::domain::model::Event;
use loom::replay::{self, Goal, Report, Window};
use loom::store::{Db, Store};

/// The synthetic log's measures, worked out by hand from the comments in the fixture's generator (each event says
/// which rule it exercises), and the whole report pinned in `synthetic-report.json` (`LOOM_BLESS=1` rewrites it).
#[test]
fn the_synthetic_log_gives_the_hand_worked_report() {
    let events: Vec<Event> = std::fs::read_to_string(fixture("synthetic.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let mut env = Env::new("replay-synthetic");
    load(&mut env.db, &events);
    let w = Window { from: "2026-01-05T00:00:00Z".parse().unwrap(), to: "2026-01-08T00:00:00Z".parse().unwrap() };
    let mut again = Vec::new();
    env.db
        .read(|r| {
            replay::sanitized(r, w, |e| {
                again.push(e);
                Ok(())
            })
        })
        .unwrap();
    assert_eq!(again.len(), events.len(), "every fixture event is one the measures read");
    for (sanitized, written) in again.iter().zip(&events) {
        assert_eq!(sanitized, written, "the fixture is in the sanitized shape: sanitizing it changes nothing");
    }

    let r = env.db.read(|r| replay::measure(r, w)).unwrap();
    let seen = |id: &str| row(&r, id).seen;
    assert_eq!((seen("M1"), part(&r, "M1", "watch"), part(&r, "M1", "reread")), (8, 2, 5));
    assert_eq!(
        (seen("M2"), part(&r, "M2", "loom_notices_not_counted"), part(&r, "M2", "people_not_counted")),
        (2, 3, 1)
    );
    let m4 = (part(&r, "M4", "while_waiting"), part(&r, "M4", "after_answer"));
    let m4_apart = (part(&r, "M4", "unknown_delivery_not_counted"), part(&r, "M4", "refused_copies_not_counted"));
    assert_eq!((seen("M4"), m4, m4_apart), (3, (1, 2), (1, 1)));
    assert_eq!((seen("M5"), part(&r, "M5", "without_an_end")), (1, 10));
    assert_eq!((seen("M5.age"), part(&r, "M5.age", "open_at_end")), (5, 5));
    assert_eq!((seen("M6"), part(&r, "M6", "unmarked_not_counted")), (3, 1));
    let m7 = (part(&r, "M7", "owner_told"), part(&r, "M7", "owner_told_by_time"), part(&r, "M7", "escalated"));
    let m7_range = (row(&r, "M7").seen_low, seen("M7"));
    assert_eq!((m7_range, m7, part(&r, "M7", "still_waiting")), ((Some(3), 4), (1, 1, 1), 2));
    assert_eq!((seen("M8"), seen("M8.resend")), (1, 3));
    assert_eq!((seen("M9"), seen("M10")), (2, 25 + 780 + 1480 + 30 + 20));

    if std::env::var_os("LOOM_BLESS").is_some() {
        std::fs::write(fixture("synthetic-report.json"), serde_json::to_string_pretty(&r).unwrap() + "\n").unwrap();
    }
    let differences = replay::differences(&report_at("synthetic-report.json"), &r);
    assert!(differences.is_empty(), "rerun with LOOM_BLESS=1 only for a stated reason:\n{}", differences.join("\n"));
}

/// The real log's report is whole, its targets follow its goals, no rule misses its goal on it, and it carries the
/// definitions the code has: a changed definition needs the report measured again from a snapshot.
#[test]
fn the_recorded_report_is_whole_and_defined_as_the_code_defines() {
    let recorded = report_at("report.json");
    let code = report_at("synthetic-report.json");
    let ids = |r: &Report| r.measures.iter().map(|m| (m.id.clone(), m.definition.clone(), m.basis)).collect::<Vec<_>>();
    assert_eq!(ids(&recorded), ids(&code), "measure again: `loom replay measure --db <snapshot> --check ...`");
    for m in &recorded.measures {
        assert_ne!(m.met(), Some(false), "{}: its rule leaves {:?}, more than {}", m.id, m.with_rules, m.target);
        let goal = if m.goal == Goal::Thousandfold { m.seen / 1000 } else { 0 };
        assert_eq!(m.target, goal, "{}", m.id);
    }
}

#[test]
fn a_check_refuses_a_missing_a_doubled_or_a_changed_row() {
    let recorded = report_at("report.json");
    assert!(replay::differences(&recorded, &recorded).is_empty());
    let mut missing = recorded.clone();
    missing.measures.pop();
    assert_eq!(replay::differences(&missing, &recorded).len(), 1);
    let mut doubled = recorded.clone();
    doubled.measures.push(recorded.measures[0].clone());
    assert!(replay::differences(&doubled, &recorded).iter().any(|d| d.contains("twice")));
    let mut part_moved = recorded.clone();
    let first = part_moved.measures[0].parts.values_mut().next().unwrap();
    *first += 1;
    assert_eq!(replay::differences(&part_moved, &recorded).len(), 1, "a part counts");
    let empty = Report { measures: vec![], ..recorded.clone() };
    assert_eq!(replay::differences(&empty, &recorded).len(), recorded.measures.len(), "an empty report is no pass");
}

/// Runs `loom` with `LOOM_DB` set to `db` and a valid config of its own (an empty file over the built-in one).
fn loom_with(env: &Env, db: &Path, args: &[&str]) -> Output {
    let config = env.dir.join("loom.toml");
    std::fs::write(&config, "").unwrap();
    Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(args)
        .env("LOOM_DB", db)
        .env("LOOM_CONFIG", &config)
        .env_remove("LOOM_SESSION")
        .output()
        .unwrap()
}

fn files_beside(db: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    ["", "-wal", "-shm", "-journal"]
        .iter()
        .map(|s| {
            let mut p = db.as_os_str().to_owned();
            p.push(s);
            (s.to_string(), std::fs::read(&p).ok())
        })
        .collect()
}

/// A measure opens its database read-only and outside `App::open`: a write through it fails, and a configured
/// database that does not exist is not created.
#[test]
fn a_measure_never_writes_or_creates_its_database() {
    let env = Env::new("replay-readonly");
    let path = env.dir.join("loom.db");
    let mut ro = Db::open_read_only(&path).unwrap();
    assert!(ro.write(|tx| tx.set_meta("x", "y")).is_err(), "the read-only store refuses a write");
    drop(ro);
    let out = loom_with(&env, &path, &["replay", "measure", "--from", "2026-11-01"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let absent = env.dir.join("absent.db");
    let out = loom_with(&env, &absent, &["replay", "measure"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("is no file"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!absent.exists(), "no database is created");
}

/// Review S19: `--check` reads only a finalized snapshot, immutable: never the live database by any name, never a
/// WAL file or one with sidecars, and the snapshot and everything beside it stay byte for byte.
#[test]
fn a_check_reads_only_a_finalized_snapshot_and_leaves_it_as_it_was() {
    let mut env = Env::new("replay-snapshot");
    let live = env.dir.join("loom.db");
    let report = env.dir.join("report.json");
    let w = Window { from: "2026-11-01T00:00:00Z".parse().unwrap(), to: "2026-11-05T00:00:00Z".parse().unwrap() };
    std::fs::write(&report, serde_json::to_string(&env.db.read(|r| replay::measure(r, w)).unwrap()).unwrap()).unwrap();
    let check = |db: &Path| {
        loom_with(
            &env,
            &live,
            &["replay", "measure", "--db", db.to_str().unwrap(), "--check", report.to_str().unwrap()],
        )
    };

    let alias = env.dir.join("alias.db");
    std::os::unix::fs::symlink(&live, &alias).unwrap();
    let before = files_beside(&live);
    for db in [&live, &alias] {
        let out = check(db);
        assert!(!out.status.success(), "the live database is refused: {}", db.display());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("live database"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert!(before[1].1.is_some(), "the live file has its WAL beside it");
    assert_eq!(files_beside(&live), before, "the live file and its sidecars are as they were");

    let copy = env.dir.join("copy.db");
    for side in ["", "-wal", "-shm"] {
        let (from, to) = (format!("{}{side}", live.display()), format!("{}{side}", copy.display()));
        std::fs::copy(from, to).unwrap();
    }
    let copied = files_beside(&copy);
    let out = check(&copy);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("no finalized snapshot"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(files_beside(&copy), copied, "a refused copy is left as it was");

    let snapshot = env.dir.join("snapshot.db");
    loom::store::readonly::backup(&live, &snapshot).unwrap();
    let taken = files_beside(&snapshot);
    assert!(taken[1..].iter().all(|(_, f)| f.is_none()), "a finalized snapshot has no sidecars");
    let out = check(&snapshot);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(files_beside(&snapshot), taken, "the snapshot is byte for byte, and nothing was created beside it");
}
