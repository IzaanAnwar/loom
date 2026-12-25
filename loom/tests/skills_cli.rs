//! LOOM-851 proofs through the real binary: `loom skills audit` changes nothing on disk beside the database it reads,
//! closed or live, reads only the accounts the owner chose, and `archive`, `restore` and `record` move skills without
//! deleting any and record each change for the next audit.

mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use common::skill_world::World;
use common::{T0, stand_in, temp_dir};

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

/// The test config's `[skills]` section, and the one these tests choose: whose history the audit reads.
const NO_SKILLS: &str = "[skills]\nclaude = []\nprojects = []\n";
const CHOSEN_SKILLS: &str =
    "[skills]\nclaude = [\"~/.claude*\"]\ncodex = \"~/.codex\"\nprojects = [\"~/work/acme-app\"]\n";

impl Bin {
    fn new(name: &str) -> Bin {
        let dir = temp_dir(name);
        let cfg = TEST_CONFIG
            .replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]")
            .replace(NO_SKILLS, CHOSEN_SKILLS);
        assert!(cfg.contains(CHOSEN_SKILLS), "fixtures/test-loom.toml has its [skills] section");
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
            .envs(stand_in::envs(&self.dir))
            .env("HOME", &self.world.home)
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

/// Every file beside the database, with its bytes.
fn files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let entries = std::fs::read_dir(dir).unwrap().flatten();
    entries
        .map(|e| (e.file_name().to_string_lossy().to_string(), std::fs::read(e.path()).unwrap_or_default()))
        .collect()
}

#[test]
fn the_audit_changes_no_file_beside_a_closed_database_and_creates_none() {
    let bin = Bin::new("skills-cli-readonly");
    let data = bin.db().parent().unwrap().to_path_buf();
    let before = files(&data);
    assert!(!before.contains_key("loom.db-wal"), "closed: no log beside it");
    let db = bin.db().display().to_string();
    let report = bin.ok(&["skills", "audit", "--db", &db]);
    assert!(report["skills"].as_array().is_some_and(|s| s.len() >= 7), "{report}");
    assert_eq!(files(&data), before, "the audit created or changed a file beside the database");
    let missing = bin.dir.join("none.db").display().to_string();
    let (code, _) = bin.run(&["skills", "audit", "--db", &missing]);
    assert_eq!(code, 2);
    assert!(!bin.dir.join("none.db").exists(), "the audit created a database");
}

#[test]
fn the_audit_changes_no_file_beside_a_live_database() {
    let bin = Bin::new("skills-cli-live");
    let data = bin.db().parent().unwrap().to_path_buf();
    // A loom holding the database open, as `loom serve` does: its log, with a write not yet copied into the database,
    // and its shared-memory index sit beside it. A reader would mark its place in that index.
    use loom::store::Store;
    let mut live = loom::store::Db::open(&bin.db()).unwrap();
    live.write(|tx| tx.set_meta("audit.live", "x")).unwrap();
    let before = files(&data);
    assert!(before.contains_key("loom.db-wal") && before.contains_key("loom.db-shm"), "{:?}", before.keys());
    let db = bin.db().display().to_string();
    bin.ok(&["skills", "audit", "--db", &db]);
    assert_eq!(files(&data), before, "the audit wrote into the live database's files");
    drop(live);
}

#[cfg(unix)]
#[test]
fn a_link_to_a_live_database_is_read_through_its_log() {
    use loom::store::Store;
    let bin = Bin::new("skills-cli-link");
    let mut live = loom::store::Db::open(&bin.db()).unwrap();
    live.write(|tx| tx.set_meta("audit.live", "x")).unwrap();
    // A change recorded while the loom holds the database open sits in its log, not yet in the file.
    bin.ok(&["skills", "record", "quiet-tool", "--change", "keep", "--why", "still wanted"]);
    let link = bin.dir.join("link.db");
    std::os::unix::fs::symlink(bin.db(), &link).unwrap();
    let report = bin.ok(&["skills", "audit", "--db", &link.display().to_string()]);
    let changes = report["changes"].as_array().map(Vec::len);
    assert_eq!(changes, Some(1), "the audit read the file as unchanging and missed its log: {}", report["changes"]);
    drop(live);
}

/// Review S3: the name given is checked as given: a journal beside a link's own name (left by a writer that opened
/// the database through the link) refuses the audit, though the link's target has none.
#[cfg(unix)]
#[test]
fn a_journal_beside_the_link_given_refuses_the_audit() {
    let bin = Bin::new("skills-cli-link-journal");
    let link = bin.dir.join("link.db");
    std::os::unix::fs::symlink(bin.db(), &link).unwrap();
    std::fs::write(bin.dir.join("link.db-journal"), b"").unwrap();
    let (code, v) = bin.run(&["skills", "audit", "--db", &link.display().to_string()]);
    assert_eq!(code, 2, "{v}");
    assert!(v.to_string().contains("is a link with a -journal file beside it"), "{v}");
}

#[test]
fn only_the_chosen_accounts_are_read() {
    let bin = Bin::new("skills-cli-accounts");
    let db = bin.db().display().to_string();
    let second = bin.world.second_account().display().to_string();
    let no_codex = bin.dir.join("no-codex").display().to_string();
    let report = bin.ok(&["skills", "audit", "--db", &db, "--claude-dir", &second, "--codex-dir", &no_codex]);
    assert_eq!(report["read"]["from"], serde_json::json!(["~/.claude-second"]));
    assert_eq!(report["read"]["prompts"], 0, "the first account's prompts are not read: {}", report["read"]);
    // Chosen nowhere, nothing is read as the owner's: no account folder is assumed.
    let cfg = bin.dir.join("loom.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    std::fs::write(&cfg, text.replace(CHOSEN_SKILLS, NO_SKILLS)).unwrap();
    let report = bin.ok(&["skills", "audit", "--db", &db]);
    assert_eq!((report["read"]["from"].clone(), report["read"]["prompts"].clone()), (serde_json::json!([]), 0.into()));
}

#[cfg(unix)] // archive moves folders through directory handles, which loom has on Unix only
#[test]
fn archive_moves_the_planned_skill_restore_brings_it_back_and_both_are_recorded() {
    let bin = Bin::new("skills-cli-archive");
    let skills = bin.world.claude_dir().join("skills");
    let body = std::fs::read(skills.join("quiet-tool/SKILL.md")).unwrap();
    let plan = bin.ok(&["skills", "archive", "quiet-tool", "--why", "no prompt reaches it", "--dry-run"]);
    assert_eq!(plan["moved"].as_array().map(Vec::len), Some(2), "the second account's copy moves too: {plan}");
    assert!(skills.join("quiet-tool/SKILL.md").is_file(), "a dry run moves nothing");
    let (code, _) = bin.run(&["skills", "archive", "quiet-tool", "--why", "no prompt reaches it"]);
    assert_eq!(code, 2, "an archive moves only a plan a dry run showed");
    let hash = plan["hash"].as_str().unwrap();
    let out = bin.ok(&["skills", "archive", "quiet-tool", "--why", "no prompt reaches it", "--expect", hash]);
    assert_eq!(out["key"], "quiet-tool");
    let entry = bin.world.claude_dir().join("skills-archive/quiet-tool");
    let second = bin.world.second_account();
    assert!(!skills.join("quiet-tool").exists() && !second.join("skills/quiet-tool").exists());
    assert!(second.join("skills-archive/quiet-tool/record.json").is_file());
    assert_eq!(
        std::fs::read(entry.join("skills/quiet-tool/SKILL.md")).unwrap(),
        body,
        "the skill file is kept as it was"
    );
    let note = std::fs::read_to_string(entry.join("ARCHIVED.md")).unwrap();
    assert!(note.contains("no prompt reaches it") && note.contains("loom skills restore quiet-tool"), "{note}");
    let listed = bin.ok(&["skills", "archived"]);
    assert_eq!(listed["archived"].as_array().map(Vec::len), Some(2), "one entry in each account: {listed}");

    let (code, _) = bin.run(&["skills", "archive", "acme:beta-polish", "--why", "x", "--dry-run"]);
    assert_eq!(code, 3, "a plugin's skill is changed at its source");
    assert!(bin.world.home.join("plugin-cache/acme/1.0.0/skills/beta-polish/SKILL.md").is_file());

    bin.ok(&["skills", "restore", "quiet-tool", "--why", "wanted after all"]);
    assert_eq!(std::fs::read(skills.join("quiet-tool/SKILL.md")).unwrap(), body);
    assert!(!entry.exists(), "the archive entry goes once restored");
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
fn an_install_added_after_the_dry_run_stops_the_archive() {
    let bin = Bin::new("skills-cli-plan-changed");
    let plan = bin.ok(&["skills", "archive", "beta-polish", "--why", "unused", "--dry-run"]);
    let hash = plan["hash"].as_str().unwrap().to_string();
    let added = bin.world.second_account().join("skills/beta-polish");
    std::fs::create_dir_all(&added).unwrap();
    std::fs::write(added.join("SKILL.md"), "---\nname: beta-polish\ndescription: d\n---\n").unwrap();
    let (code, _) = bin.run(&["skills", "archive", "beta-polish", "--why", "unused", "--expect", &hash]);
    assert_eq!(code, 3, "the reviewed plan did not include the new install");
    assert!(added.join("SKILL.md").is_file() && bin.world.claude_dir().join("skills/beta-polish/SKILL.md").is_file());
}

#[test]
fn the_untouched_store_refuses_a_write() {
    use loom::store::Store;
    let bin = Bin::new("skills-cli-refuses");
    let mut db = loom::store::Db::open_untouched(&bin.db()).unwrap();
    assert!(db.write(|tx| tx.set_meta("audit.probe", "x")).is_err());
}
