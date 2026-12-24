//! `loom setting add` and `loom setting rm`: a list setting changes one entry at a time, from the command line.

mod common;

use std::process::Output;

use common::{Env, T0, session, stand_in, temp_dir};
use loom::domain::model::Source;
use loom::domain::ops::settings::{self, Edit};
use loom::error::ErrorCode;
use loom::store::{Db, Store};
use serde_json::{Value, json};

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

/// A database, a config and a host that the loom binary runs against, as the owner at his terminal.
struct Cli {
    dir: std::path::PathBuf,
}

impl Drop for Cli {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Cli {
    /// The tests run under a real agent; the config names a fake agent process so the caller is the owner.
    fn new(name: &str) -> Cli {
        let cli = Cli { dir: temp_dir(name) };
        let config = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
        std::fs::write(cli.dir.join("loom.toml"), config).unwrap();
        let roomy = json!({"free_memory_pct": 60.0, "swap_used_bytes": 0, "disk_free_bytes": 100u64 << 30});
        std::fs::write(cli.dir.join("host-facts.json"), roomy.to_string()).unwrap();
        cli
    }

    fn run(&self, args: &[&str]) -> Output {
        std::process::Command::new(env!("CARGO_BIN_EXE_loom"))
            .args(args)
            .env("LOOM_DB", self.dir.join("loom.db"))
            .env("LOOM_NOW", T0)
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("LOOM_HOST_FACTS", self.dir.join("host-facts.json"))
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID")
            .envs(stand_in::envs(&self.dir))
            .output()
            .unwrap()
    }

    /// The setting `args` leaves, as `--json` prints it.
    fn ok(&self, args: &[&str]) -> Value {
        let out = self.run(&[&["--json"], args].concat());
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// A synced PR of `repo`, so loom knows GitHub's id for it.
    fn synced_pr(&self, repo: &str, id: i64) {
        let mut pr: loom::domain::model::Pr = serde_json::from_value(json!({
            "url": format!("https://github.com/{repo}/pull/1"), "repo": repo, "number": 1, "author_id": null,
            "branch": null, "base": "main", "work_id": null, "title": null, "state": "closed", "review": "none",
            "awaiting": "none", "review_rounds": 0, "ci": "success", "checks": [], "head_sha": null,
            "merge_sha": null, "opened_at": null, "merged_at": null, "synced_at": "2026-11-03T10:00:00.000Z",
            "detail": {}
        }))
        .unwrap();
        pr.detail.repo_id = Some(id);
        Db::open(&self.dir.join("loom.db")).unwrap().write(|tx| tx.upsert_pr(&pr)).unwrap();
    }
}

/// `setting add` and `setting rm` change a repo grant entry by entry, each repo with its GitHub id.
#[test]
fn a_repo_grant_changes_entry_by_entry() {
    let cli = Cli::new("setting-list-repos");
    cli.synced_pr("acme/acme-app", 101);
    cli.synced_pr("acme/acme-domains", 102);
    let v = cli.ok(&["setting", "add", "merge.agent_repos", "app", "domains"]);
    assert_eq!(v["value"], "acme/acme-app@101,acme/acme-domains@102");
    let v = cli.ok(&["setting", "rm", "merge.agent_repos", "domains"]);
    assert_eq!(v["value"], "acme/acme-app@101");
    assert_eq!(cli.run(&["setting", "rm", "merge.agent_repos", "domains"]).status.code(), Some(2), "not in it");
}

/// A plain list takes entries the same way; a setting that is no list refuses them.
#[test]
fn a_plain_list_changes_entry_by_entry() {
    let cli = Cli::new("setting-list-plain");
    let v = cli.ok(&["setting", "add", "cockpit.distinct_words", "uat"]);
    assert_eq!(v["value"], "qa,prod,production,staging,preprod,dev,uat");
    let v = cli.ok(&["setting", "rm", "cockpit.distinct_words", "qa", "dev"]);
    assert_eq!(v["value"], "prod,production,staging,preprod,uat");
    assert_eq!(cli.run(&["setting", "rm", "cockpit.distinct_words", "nope"]).status.code(), Some(2));
    let v = cli.ok(&["setting", "add", "cockpit.distinct_words", "prod@x"]);
    assert_eq!(v["value"], "prod,production,staging,preprod,uat,prod@x", "a plain entry is known whole");
    assert_eq!(cli.run(&["setting", "add", "room.page", "3"]).status.code(), Some(2), "not a list");
}

/// Entries go only into a list: adding one to another setting is refused as such, before any check of who asks.
#[test]
fn an_entry_for_a_setting_that_is_no_list_is_refused_first() {
    let mut env = Env::new("setting-list-not-a-list");
    env.start_session("s1");
    let added =
        env.try_as(&session("s1"), Source::Cli, |tx, ctx| settings::change(tx, ctx, "room.page", Edit::Add("3"), None));
    let err = added.unwrap_err();
    assert_eq!(err.code, ErrorCode::Usage, "{}", err.message);
}
