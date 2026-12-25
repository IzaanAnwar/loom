//! Opening and sharing one database from many processes at once.

mod common;

use std::process::{Command, Stdio};

use common::{T0, stand_in, temp_dir};

#[test]
fn processes_opening_a_new_database_at_once_never_see_locked() {
    let dir = temp_dir("store-open-race");
    for round in 0..15 {
        let db = dir.join(format!("r{round}/loom.db"));
        let children: Vec<_> = (0..8)
            .map(|_| {
                Command::new(env!("CARGO_BIN_EXE_loom"))
                    .args(["--json", "lock", "list"])
                    .env("LOOM_DB", &db)
                    .env("LOOM_NOW", T0)
                    .env_remove("LOOM_SESSION")
                    .env_remove("LOOM_AGENT")
                    .env_remove("LOOM_RUN")
                    .env_remove("LOOM_ACTOR")
                    .env_remove("CLAUDE_CODE_SESSION_ID")
                    .env_remove("CLAUDECODE")
                    .env_remove("CODEX_THREAD_ID")
                    .envs(stand_in::envs(&dir))
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for c in children {
            let out = c.wait_with_output().unwrap();
            assert!(out.status.success(), "round {round}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)] // Unix permission bits
#[test]
fn the_data_dir_and_database_are_private() {
    use loom::store::{Db, Store};
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("store-perms");
    let data = dir.join("share/acme");
    let path = data.join("loom.db");
    let mut db = Db::open(&path).unwrap();
    db.write(|tx| tx.set_meta("probe", "1")).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&data), 0o700);
    assert_eq!(mode(&dir.join("share")), 0o700);
    for f in ["loom.db", "loom.db-wal", "loom.db-shm"] {
        assert_eq!(mode(&data.join(f)), 0o600, "{f}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn many_writers_at_once_all_land_with_distinct_ids() {
    let dir = temp_dir("store-write-race");
    let db = dir.join("loom.db");
    let loom = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args).env("LOOM_DB", &db).env("LOOM_NOW", T0).env("LOOM_SESSION", "s-race");
        stand_in::apply(&mut c, &dir);
        c
    };
    for round in 0..3 {
        let children: Vec<_> = (0..10)
            .map(|i| {
                loom(&["--json", "work", "new", &format!("item {round}-{i}"), "--repo", "r", "--type", "chore"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for c in children {
            let out = c.wait_with_output().unwrap();
            assert!(out.status.success(), "round {round}: {}", String::from_utf8_lossy(&out.stderr));
        }
    }
    let out = loom(&["--json", "work", "list", "--all", "--limit", "100"]).output().unwrap();
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut ids: Vec<&str> = list.as_array().unwrap().iter().map(|w| w["id"].as_str().unwrap()).collect();
    assert_eq!(ids.len(), 30);
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 30, "every writer got its own id");
    let _ = std::fs::remove_dir_all(dir);
}
