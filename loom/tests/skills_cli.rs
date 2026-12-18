//! CER-851 proofs through the real binary: `loom skills audit` never writes the database it reads, and `archive`,
//! `restore` and `record` move skills without deleting any and record each change for the next audit.

mod common;

use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

use common::skill_world::World;
use common::{T0, temp_dir};

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

struct Bin {
    dir: PathBuf,
    world: World,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bin {
    fn new(name: &str) -> Bin {
        let dir = temp_dir(name);
        let cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
        std::fs::write(dir.join("loom.toml"), cfg).unwrap();
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        let world = World::new(&dir);
        Bin { dir, world }
    }

    fn db(&self) -> PathBuf {
        self.dir.join("data/loom.db")
    }

    fn run(&self, args: &[&str]) -> (i32, Value) {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = Command::new(env!("CARGO_BIN_EXE_loom"))
            .args(&all)
            .env("HOME", &self.world.home)
            .env("LOOM_DB", self.db())
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("LOOM_NOW", T0)
            .env_remove("CODEX_HOME")
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID")
            .output()
            .unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (out.status.code().unwrap(), v)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (code, v) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {v}");
        v
    }
}

#[test]
fn the_audit_leaves_the_database_byte_for_byte_and_creates_none() {
    let bin = Bin::new("skills-cli-readonly");
    let before = std::fs::read(bin.db()).unwrap();
    let db = bin.db().display().to_string();
    let report = bin.ok(&["skills", "audit", "--db", &db]);
    assert!(report["skills"].as_array().is_some_and(|s| s.len() >= 7), "{report}");
    // SQLite's WAL index files may appear beside it, as for any reader; the database itself is untouched.
    assert!(std::fs::read(bin.db()).unwrap() == before, "the audit changed the database");
    let missing = bin.dir.join("none.db").display().to_string();
    let (code, _) = bin.run(&["skills", "audit", "--db", &missing]);
    assert_eq!(code, 2);
    assert!(!bin.dir.join("none.db").exists(), "the audit created a database");
}

#[test]
fn archive_moves_a_skill_with_a_note_restore_brings_it_back_and_both_are_recorded() {
    let bin = Bin::new("skills-cli-archive");
    let skills = bin.world.claude_dir().join("skills");
    let body = std::fs::read(skills.join("quiet-tool/SKILL.md")).unwrap();
    let out = bin.ok(&["skills", "archive", "quiet-tool", "--why", "no prompt reaches it"]);
    assert_eq!(out["moved"].as_array().map(Vec::len), Some(2), "the second account's copy moves too: {out}");
    let archived = bin.world.claude_dir().join("skills-archive/quiet-tool");
    let second = bin.world.second_account();
    assert!(!skills.join("quiet-tool").exists() && !second.join("skills/quiet-tool").exists());
    assert!(second.join("skills-archive/quiet-tool/ARCHIVED.md").is_file());
    assert_eq!(std::fs::read(archived.join("SKILL.md")).unwrap(), body, "the skill file is kept as it was");
    let note = std::fs::read_to_string(archived.join("ARCHIVED.md")).unwrap();
    assert!(note.contains("no prompt reaches it") && note.contains("loom skills restore quiet-tool"), "{note}");

    let (code, _) = bin.run(&["skills", "archive", "acme:beta-polish", "--why", "x"]);
    assert_eq!(code, 3, "a plugin's skill is changed at its source");
    assert!(bin.world.home.join("plugin-cache/acme/1.0.0/skills/beta-polish/SKILL.md").is_file());

    bin.ok(&["skills", "restore", "quiet-tool", "--why", "wanted after all"]);
    assert_eq!(std::fs::read(skills.join("quiet-tool/SKILL.md")).unwrap(), body);
    assert!(!skills.join("quiet-tool/ARCHIVED.md").exists() && !archived.exists());
    assert!(second.join("skills/quiet-tool/SKILL.md").is_file(), "both copies come back");

    bin.ok(&["skills", "record", "beta-polish", "--change", "update", "--why", "rules fixed", "--file", "SKILL.md"]);
    let report = bin.ok(&["skills", "audit"]);
    let changes: Vec<(String, String)> = report["changes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["skill"].as_str().unwrap().to_string(), c["change"].as_str().unwrap().to_string()))
        .collect();
    let want = [("quiet-tool", "archive"), ("quiet-tool", "restore"), ("beta-polish", "update")];
    assert_eq!(changes, want.map(|(a, b)| (a.to_string(), b.to_string())));
}

#[test]
fn the_read_only_store_refuses_a_write() {
    use loom::store::Store;
    let bin = Bin::new("skills-cli-refuses");
    let mut db = loom::store::Db::open_read_only(&bin.db()).unwrap();
    assert!(db.write(|tx| tx.set_meta("audit.probe", "x")).is_err());
}
