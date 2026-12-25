//! WI-5 proofs: `import linear`, `import gh-issues` and `import owner-needs` on fixtures, each run twice.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use common::stand_in;
use loom::cli::import::ImportReport;
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

const NOW: &str = "2026-11-03T12:00:00.000Z";
const FAKE_AGENT: &str = "loom-test-claude";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/import").join(name)
}

struct Db {
    dir: PathBuf,
}

impl Db {
    fn new(name: &str) -> Db {
        let dir = std::env::temp_dir().join(format!("loom-import-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let config = TEST_CONFIG.replace("ancestors = [\"claude\"]", &format!("ancestors = [\"{FAKE_AGENT}\"]"));
        std::fs::write(dir.join("loom.toml"), config).unwrap();
        Db { dir }
    }

    fn loom(&self, args: &[&str], env: &[(&str, String)]) -> (i32, Value) {
        self.loom_via(Path::new(env!("CARGO_BIN_EXE_loom")), args, env)
    }

    /// `program` is the loom binary, or a link to it named like an agent process.
    fn loom_via(&self, program: &Path, args: &[&str], env: &[(&str, String)]) -> (i32, Value) {
        let mut cmd = Command::new(program);
        cmd.arg("--json")
            .args(args)
            .env("LOOM_DB", self.dir.join("loom.db"))
            .env("LOOM_NOW", NOW)
            .env("LOOM_CONFIG", self.dir.join("loom.toml"));
        for k in [
            "LOOM_SESSION",
            "LOOM_AGENT",
            "LOOM_RUN",
            "LOOM_ACTOR",
            "CLAUDE_CODE_SESSION_ID",
            "CLAUDECODE",
            "CODEX_THREAD_ID",
        ] {
            cmd.env_remove(k);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        stand_in::apply(&mut cmd, &self.dir);
        let out = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let json = serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
            panic!("loom {args:?}: {e}\nstdout: {stdout}\nstderr: {}", String::from_utf8_lossy(&out.stderr))
        });
        (out.status.code().unwrap(), json)
    }

    fn ok(&self, args: &[&str]) -> Value {
        self.ok_env(args, &[])
    }

    fn ok_env(&self, args: &[&str], env: &[(&str, String)]) -> Value {
        let (code, json) = self.loom(args, env);
        assert_eq!(code, 0, "loom {args:?}: {json}");
        json
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn report(v: Value) -> ImportReport {
    serde_json::from_value(v).unwrap()
}

#[test]
fn report_fixture_round_trips() {
    let want: Value = serde_json::from_str(&std::fs::read_to_string(fixture("report.json")).unwrap()).unwrap();
    let typed: ImportReport = serde_json::from_value(want.clone()).unwrap();
    assert_eq!(serde_json::to_value(&typed).unwrap(), want);
}

#[test]
fn linear_import_is_idempotent_and_keeps_ids_states_and_history() {
    let db = Db::new("linear");
    let file = fixture("linear.jsonl");
    let file = file.to_str().unwrap();

    let first = db.ok(&["import", "linear", "--file", file]);
    let want: Value = serde_json::from_str(&std::fs::read_to_string(fixture("report.json")).unwrap()).unwrap();
    assert_eq!(first, want);

    let again = report(db.ok(&["import", "linear", "--file", file]));
    assert!(again.created.is_empty(), "{again:?}");
    assert_eq!(again.comments, 0);
    let mut unchanged = again.unchanged.clone();
    unchanged.sort();
    assert_eq!(unchanged, ["ITEM-109", "ITEM-88", "ITEM-94", "ITEM-95", "ITEM-96"]);

    let list = db.ok(&["work", "list", "--all"]);
    assert_eq!(list.as_array().unwrap().len(), 5);

    let show = |id: &str| db.ok(&["work", "show", id]);
    let w96 = show("ITEM-96");
    // Linear's "in review" is typed status, not a loom fact: the item stays planned and says it needs a look.
    assert_eq!(w96["work"]["state"], "todo");
    assert_eq!(w96["work"]["stage"], "planned");
    assert_eq!(w96["work"]["stage_cause"]["imported"], "in_review");
    assert_eq!(w96["work"]["priority"], "urgent");
    assert_eq!(w96["work"]["repo"], "acme-cert-manager");
    assert_eq!(w96["work"]["areas"], serde_json::json!(["payments"]));
    assert_eq!(w96["work"]["accountable_id"], "cy");
    assert_eq!(w96["work"]["parent_id"], Value::Null);
    assert_eq!(w96["work"]["ext_source"], "linear");
    assert_eq!(w96["work"]["ext_ref"], "ITEM-96");
    assert_eq!(w96["work"]["created_at"], "2026-10-30T18:07:37.000Z");
    assert_eq!(w96["work"]["blocked"], true);
    assert!(w96["work"]["block_note"].as_str().unwrap().contains("Blocked label"));
    let blockers: Vec<&str> = w96["blocked_by"].as_array().unwrap().iter().map(|w| w["id"].as_str().unwrap()).collect();
    assert_eq!(blockers, ["ITEM-94"]);
    assert_eq!(w96["comments"][0]["actor_id"], "cy");

    let w88 = show("ITEM-88");
    assert_eq!(
        (&w88["work"]["state"], &w88["work"]["stage_cause"]["imported"]),
        (&"todo".into(), &"in_progress".into())
    );
    assert_eq!(w88["work"]["accountable_id"], "owner");
    let comments = w88["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 2);
    assert_eq!(comments[0]["created_at"], "2026-11-01T09:00:00.000Z");
    assert!(comments[0]["body_md"].as_str().unwrap().starts_with("> verified on QA\n\n"));
    assert_eq!(comments[1]["actor_id"], "service:github");
    let children: Vec<&str> = w88["children"].as_array().unwrap().iter().map(|w| w["id"].as_str().unwrap()).collect();
    assert_eq!(children, ["ITEM-95"]);

    assert_eq!(show("ITEM-94")["work"]["state"], "backlog");
    assert_eq!(show("ITEM-95")["work"]["state"], "todo");
    let w109 = show("ITEM-109");
    assert_eq!((&w109["work"]["type"], &w109["work"]["priority"]), (&"feature".into(), &"none".into()));
    assert_eq!(db.loom(&["work", "show", "ITEM-40"], &[]).0, 2);

    let next = db.ok(&["work", "new", "After the import", "--repo", "acme-engineering", "--type", "chore"]);
    assert_eq!(next["work"]["id"], "ITEM-110");
}

#[test]
fn owner_needs_come_in_with_their_answers_once() {
    let db = Db::new("owner-needs");
    let file = fixture("owner-needs.json");
    let file = file.to_str().unwrap();

    let first = report(db.ok(&["import", "owner-needs", "--file", file]));
    assert_eq!(first.created.len(), 3, "{first:?}");
    assert!(first.warnings.is_empty(), "merges ask nobody: a gate comes in as a plain decision: {first:?}");
    let again = report(db.ok(&["import", "owner-needs", "--file", file]));
    assert!(again.created.is_empty());
    assert_eq!(again.unchanged, first.created);

    let all = db.ok(&["decide", "list", "--all"]);
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), 3);
    let restart = all.iter().find(|d| d["what"].as_str().unwrap().starts_with("Restart Claude tabs")).unwrap();
    assert_eq!(restart["state"], "done");
    assert_eq!(restart["answer"], "lets finish work then it woudl be easier to restart");
    assert_eq!(restart["opened_at"], "2026-11-02T17:35:21.000Z");
    assert_eq!(restart["answered_at"], "2026-11-02T20:03:53.000Z");
    assert_eq!(restart["kind"], "command");
    let freeze = all.iter().find(|d| d["what"] == "Pick the Linear freeze date").unwrap();
    assert_eq!(
        (&freeze["kind"], &freeze["state"], &freeze["gate_for"]),
        (&"decision".into(), &"open".into(), &serde_json::Value::Null)
    );
    assert_eq!(freeze["options"], serde_json::json!(["Today", "Tomorrow"]));
    let note = all.iter().find(|d| d["kind"] == "note").unwrap();
    assert_eq!(note["ask"], "https://github.com/acme/acme-app/pull/600");
    for d in all {
        assert!(!d["answer"].as_str().unwrap_or("").to_lowercase().contains("password"));
    }
}

#[test]
fn owner_needs_scan_finds_worktree_queues() {
    let db = Db::new("owner-needs-scan");
    let tree = db.dir.join("worktrees");
    let queue = tree.join("wt-a/.claude/owner-needs.json");
    std::fs::create_dir_all(queue.parent().unwrap()).unwrap();
    std::fs::copy(fixture("owner-needs.json"), &queue).unwrap();
    std::fs::create_dir_all(tree.join("wt-b")).unwrap();
    let got = report(db.ok(&["import", "owner-needs", "--scan", tree.to_str().unwrap()]));
    assert_eq!(got.created.len(), 3);
    assert_eq!(db.loom(&["import", "owner-needs"], &[]).0, 2);
}

// It names a fake agent by a symlink to loom: Unix only.
#[cfg(unix)]
#[test]
fn the_migration_refuses_an_agent_caller() {
    let db = Db::new("agent");
    let linear = fixture("linear.jsonl").display().to_string();
    let queue = fixture("owner-needs.json").display().to_string();
    let imports: [&[&str]; 2] =
        [&["import", "linear", "--file", &linear], &["import", "owner-needs", "--file", &queue]];
    for signal in ["CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "LOOM_SESSION"] {
        for args in imports {
            let (code, out) = db.loom(args, &[(signal, "s1".to_string())]);
            assert_eq!(code, 3, "{signal} {args:?}: {out}");
            assert!(out["error"]["message"].as_str().unwrap().contains("from a terminal"), "{out}");
        }
    }
    let fake = db.dir.join(FAKE_AGENT);
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_loom"), &fake).unwrap();
    let loom = env!("CARGO_BIN_EXE_loom");
    for args in imports {
        let mut wrapped = vec!["lock", "run", "qa", "--", loom, "--json"];
        wrapped.extend_from_slice(args);
        let (code, out) = db.loom_via(&fake, &wrapped, &[]);
        assert_eq!(code, 3, "under an agent process {args:?}: {out}");
    }
    assert_eq!(db.ok(&["work", "list", "--all"]), serde_json::json!([]));
    assert_eq!(db.ok(&["decide", "list", "--all"]), serde_json::json!([]));
}

#[test]
fn under_full_access_an_agent_imports_and_the_history_says_so() {
    let db = Db::new("agent-granted");
    let grant = db.ok(&["grant", "full-access"]);
    let agent = [("CLAUDECODE", "1".to_string())];
    let linear = fixture("linear.jsonl").display().to_string();
    let queue = fixture("owner-needs.json").display().to_string();
    let first = report(db.ok_env(&["import", "linear", "--file", &linear], &agent));
    assert_eq!(first.created.len(), 5, "{first:?}");
    report(db.ok_env(&["import", "owner-needs", "--file", &queue], &agent));

    let stamped = |e: &Value| (e["data"]["on_behalf_of"].clone(), e["data"]["grant"].clone());
    let want = (Value::from("owner"), grant["id"].clone());
    let w88 = db.ok(&["work", "show", "ITEM-88"]);
    let events = w88["events"].as_array().unwrap();
    let moved = events.iter().find(|e| e["type"] == "work.moved").unwrap();
    assert_eq!(moved["actor_id"], "agent:main", "the importer is the agent");
    assert_eq!(stamped(moved), want);
    let created = events.iter().find(|e| e["type"] == "work.created").unwrap();
    assert_eq!(stamped(created), want);
    let comment = db.ok(&["work", "show", "ITEM-96"])["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["type"] == "work.commented")
        .cloned()
        .unwrap();
    assert_eq!(comment["actor_id"], "cy", "history keeps its author");
    assert!(comment["data"].get("grant").is_none(), "{comment}");

    let all = db.ok(&["decide", "list", "--all"]);
    let restart = all.as_array().unwrap().iter().find(|d| d["state"] == "done").unwrap();
    assert_eq!((&restart["answered_by"], &restart["answered_grant"]), (&"agent:main".into(), &grant["id"]));
}

#[test]
fn linear_import_wants_a_fresh_database() {
    let db = Db::new("linear-fresh");
    db.ok(&["work", "new", "A native item", "--repo", "acme-engineering", "--type", "chore"]);
    let file = db.dir.join("one.jsonl");
    let line = r#"{"issue": {"id": "ITEM-1", "title": "From Linear", "status": "Todo", "createdAt": "2026-10-01T00:00:00Z"}, "comments": []}"#;
    std::fs::write(&file, format!("{line}\n")).unwrap();
    let (code, out) = db.loom(&["import", "linear", "--file", file.to_str().unwrap()], &[]);
    assert_eq!(code, 3, "{out}");
    assert!(out["error"]["message"].as_str().unwrap().contains("fresh LOOM_DB"), "{out}");
    assert_eq!(db.ok(&["work", "show", "ITEM-1"])["work"]["title"], "A native item");
}

/// The environment for `loom import gh-issues` against a fake `gh` that lists the issues in `issues`, shows the
/// closed ones from `fixtures/import/gh-view` and logs every call to `gh.log`. A shell script: Unix only.
#[cfg(unix)]
fn fake_gh(db: &Db, issues: &Path) -> Vec<(&'static str, String)> {
    let bin = db.dir.join("bin");
    let gh = bin.join("gh");
    if !gh.exists() {
        std::fs::create_dir_all(&bin).unwrap();
        let script = "#!/bin/sh\necho \"$@\" >> \"$LOOM_TEST_GH_LOG\"\ncase \"$2\" in\n  list) cat \"$LOOM_TEST_GH_JSON\" ;;\n  view) cat \"$LOOM_TEST_GH_VIEWS/$3.json\" ;;\nesac\n";
        std::fs::write(&gh, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    vec![
        ("PATH", format!("{}:{}", bin.display(), stand_in::path(&db.dir))),
        ("LOOM_TEST_GH_JSON", issues.display().to_string()),
        ("LOOM_TEST_GH_VIEWS", fixture("gh-view").display().to_string()),
        ("LOOM_TEST_GH_LOG", db.dir.join("gh.log").display().to_string()),
        ("CLAUDECODE", "1".to_string()),
    ]
}

#[cfg(unix)]
#[test]
fn gh_issues_sync_is_read_only_and_follows_closes_and_reopens() {
    let db = Db::new("gh");
    let log = db.dir.join("gh.log");
    let env = |file: &str| fake_gh(&db, &fixture(file));
    let args = ["import", "gh-issues", "--repo", "acme/acme-landing"];
    let show = |id: &str| db.ok(&["work", "show", id]);

    let first = report(db.ok_env(&args, &env("gh-open-1.json")));
    assert_eq!(first.created, ["ITEM-1", "ITEM-2"]);
    let w1 = show("ITEM-1");
    assert_eq!(w1["work"]["ext_ref"], "acme/acme-landing#12");
    assert_eq!(w1["work"]["repo"], "acme-landing");
    assert_eq!(w1["work"]["type"], "bug");
    assert_eq!(w1["work"]["created_by"], "service:gh");
    assert_eq!(w1["work"]["accountable_id"], "owner");
    assert_eq!(show("ITEM-2")["work"]["accountable_id"], "cyotherlogin");

    let closed = report(db.ok_env(&args, &env("gh-open-2.json")));
    assert!(closed.created.is_empty());
    assert_eq!(closed.changed, ["ITEM-1"]);
    assert_eq!(closed.unchanged, ["ITEM-2"]);
    assert_eq!(show("ITEM-1")["work"]["state"], "cancelled");

    let flipped = report(db.ok_env(&args, &env("gh-open-3.json")));
    assert_eq!(flipped.changed, ["ITEM-1", "ITEM-2"], "#12 reopened, #14 completed: {flipped:?}");
    assert_eq!(show("ITEM-1")["work"]["state"], "todo");
    let w2 = show("ITEM-2");
    assert_eq!((&w2["work"]["state"], &w2["work"]["overridden"]), (&"done".into(), &false.into()));
    let close = w2["events"].as_array().unwrap().iter().find(|e| e["type"] == "issue.closed").unwrap();
    assert_eq!((&close["actor_id"], &close["source"]), (&"service:gh".into(), &"sync".into()));

    let again = report(db.ok_env(&args, &env("gh-open-3.json")));
    assert!(again.created.is_empty() && again.changed.is_empty(), "{again:?}");
    assert_eq!(again.unchanged, ["ITEM-1"]);

    db.ok(&["work", "cancel", "ITEM-1", "--reason", "the owner drops it"]);
    for _ in 0..2 {
        let kept = report(db.ok_env(&args, &env("gh-open-3.json")));
        assert!(kept.changed.is_empty(), "an owner cancel on an open issue stays: {kept:?}");
        assert_eq!(kept.unchanged, ["ITEM-1"]);
        assert_eq!(show("ITEM-1")["work"]["state"], "cancelled");
    }

    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.lines().all(|l| l.starts_with("issue list ") || l.starts_with("issue view ")), "only reads: {calls}");
    assert!(calls.contains("issue list -R acme/acme-landing --state open"), "{calls}");
    assert_eq!(calls.matches("issue view ").count(), 2, "one look-up per closed item: {calls}");
    assert_eq!(db.loom(&["import", "gh-issues", "--repo", "acme-landing"], &env("gh-open-1.json")).0, 2);
}

/// An issue assigned under any login of a configured person is that person's, the same as sync's PR authors: even when
/// an earlier import made an actor for the login before it was configured, and for a teammate's alias too. A primary
/// login the owner replaced is no longer his.
#[cfg(unix)]
#[test]
fn gh_issues_assignees_resolve_through_the_people_config() {
    let db = Db::new("gh-people");
    let issue = |n: u32, login: &str| {
        format!(
            r#"{{"number": {n}, "title": "Issue {n}", "body": "", "labels": [], "assignees": [{{"login": "{login}"}}], "createdAt": "2026-10-20T08:00:00Z", "state": "OPEN", "stateReason": null}}"#
        )
    };
    let import = |issues: &[String]| {
        let list = db.dir.join("issues.json");
        std::fs::write(&list, format!("[{}]", issues.join(","))).unwrap();
        report(db.ok_env(&["import", "gh-issues", "--repo", "acme/acme-landing"], &fake_gh(&db, &list)))
    };
    let accountable = |id: &str| db.ok(&["work", "show", id])["work"]["accountable_id"].clone();
    let config = db.dir.join("loom.toml");
    let configured = std::fs::read_to_string(&config).unwrap();
    assert!(configured.contains(r#"aliases = ["OwnerAlias"]"#), "the owner's first alias is OwnerAlias");

    std::fs::write(&config, configured.replace(r#"aliases = ["OwnerAlias"]"#, "aliases = []")).unwrap();
    assert_eq!(import(&[issue(20, "OwnerAlias")]).created, ["ITEM-1"]);
    assert_eq!(accountable("ITEM-1"), "owneralias", "before the alias is configured it is a stranger's login");

    let cy = r#"{ id = "cy", name = "Cy", gh_login = "cy-gh" }"#;
    assert!(configured.contains(cy));
    let with_aliases =
        configured.replace(cy, r#"{ id = "cy", name = "Cy", gh_login = "cy-gh", aliases = ["CyOtherLogin"] }"#);
    std::fs::write(&config, &with_aliases).unwrap();
    let mut issues = vec![issue(20, "OwnerAlias"), issue(21, "OwnerAlias"), issue(22, "CyOtherLogin")];
    let later = import(&issues);
    assert_eq!(later.created, ["ITEM-2", "ITEM-3"]);
    assert_eq!(accountable("ITEM-2"), "owner", "the owner's alias is the owner, whatever actor the login had before");
    assert_eq!(accountable("ITEM-3"), "cy", "a teammate's alias is the teammate");

    issues.push(issue(23, "owner-login"));
    assert_eq!(import(&issues).created, ["ITEM-4"]);
    assert_eq!(accountable("ITEM-4"), "owner");
    let primary = r#"gh_login = "owner-login""#;
    assert_eq!(with_aliases.matches(primary).count(), 1, "the owner's primary login");
    std::fs::write(&config, with_aliases.replace(primary, r#"gh_login = "owner-new""#)).unwrap();
    issues.push(issue(24, "owner-new"));
    assert_eq!(import(&issues).created, ["ITEM-5"]);
    assert_eq!(accountable("ITEM-5"), "owner", "the owner's new primary login is the owner");
    issues.push(issue(25, "owner-login"));
    assert_eq!(import(&issues).created, ["ITEM-6"]);
    assert_eq!(accountable("ITEM-6"), "owner-login", "a primary login the owner gave up is no longer the owner");
}
