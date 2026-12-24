//! LOOM-561 proofs through the real binary: `loom doctor` names the session's settings folder, the plugin version
//! there, each hook's last run and how the binary was found, with a fix for each problem; and the commands agents
//! guessed at on 26 Nov (`loom release show`, `work link --reason`).

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use common::{T0, stand_in, temp_dir};
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const PLUGIN_JSON: &str = include_str!("../../.claude-plugin/plugin.json");

struct Bin {
    dir: PathBuf,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn built() -> String {
    serde_json::from_str::<Value>(PLUGIN_JSON).unwrap()["version"].as_str().unwrap().to_string()
}

impl Bin {
    fn new(name: &str) -> Bin {
        let dir = temp_dir(name);
        let cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
        std::fs::write(dir.join("loom.toml"), cfg).unwrap();
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        Bin { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }

    /// A settings folder under the fake home with the plugin installed at `version`.
    fn folder(&self, name: &str, version: &str) -> PathBuf {
        let d = self.home().join(name);
        std::fs::create_dir_all(d.join("plugins")).unwrap();
        let installed = json!({"plugins": {"loom@loom": [{"version": version}]}});
        std::fs::write(d.join("plugins/installed_plugins.json"), installed.to_string()).unwrap();
        d
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", self.dir.join("data/loom.db"))
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("LOOM_NOW", T0)
            .env("HOME", self.home())
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("LOOM_FOUND_VIA")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID");
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn hook(&self, name: &str, folder: &PathBuf, via: &str) {
        let mut child = self
            .cmd(&["hook", name])
            .env("CLAUDE_CONFIG_DIR", folder)
            .env("LOOM_FOUND_VIA", via)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let input = json!({"session_id": "s-doc-1", "cwd": self.dir, "hook_event_name": "x", "source": "startup",
                           "transcript_path": "/nope.jsonl", "tool_name": "Read", "tool_use_id": "t",
                           "tool_input": {"file_path": "/x"}, "tool_response": {}});
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
    }

    fn doctor(&self, folder: &PathBuf, path: &str) -> (i32, Value) {
        let mut c = self.cmd(&["--json", "doctor"]);
        c.env("CLAUDE_CONFIG_DIR", folder).env("PATH", stand_in::path_with(&self.dir, path));
        let out = c.output().unwrap();
        (out.status.code().unwrap_or(-1), serde_json::from_slice(&out.stdout).unwrap_or(Value::Null))
    }
}

fn problems(v: &Value) -> Vec<String> {
    v["problems"].as_array().unwrap().iter().map(|p| p.as_str().unwrap().to_string()).collect()
}

/// A hook that never ran and a binary missing from PATH are both named, each with its fix; a folder whose hooks
/// all run, with loom on PATH, is ok.
#[test]
fn doctor_names_the_folder_the_plugin_each_hook_and_how_loom_is_found() {
    let b = Bin::new("doctor-setup");
    let folder = b.folder(".claude-acme", &built());
    b.hook("session-start", &folder, "fallback");
    b.hook("post-tool", &folder, "fallback");

    let (code, v) = b.doctor(&folder, "/usr/bin:/bin");
    assert_eq!(code, 3, "problems exit 3: {v}");
    let setup = &v["setup"];
    assert_eq!(setup["folder"], ".claude-acme");
    assert_eq!(setup["folder_from"], "from CLAUDE_CONFIG_DIR");
    assert_eq!(setup["plugin"], built());
    let hooks = setup["hooks"].as_array().unwrap();
    let last = |name: &str| hooks.iter().find(|h| h["hook"] == name).map(|h| h["last"].clone()).unwrap();
    assert_eq!(last("session-start"), json!(format!("{}", T0.replace('Z', ".000Z"))));
    assert_eq!(last("pre-bash"), Value::Null, "never ran");
    let p = problems(&v);
    assert!(p.iter().any(|x| x.contains("hook pre-bash has not run") && x.contains("loom plugin update")), "{p:?}");
    assert!(p.iter().any(|x| x.contains("`loom` is not on this PATH") && x.contains(".local/bin")), "{p:?}");
    assert!(p.iter().any(|x| x.contains("only at the fallback") && x.contains("LOOM_BIN")), "{p:?}");

    // Every core hook ran, found on PATH, and loom is on this PATH: nothing to fix.
    let bin_dir = b.dir.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_loom"), bin_dir.join("loom")).unwrap();
    #[cfg(not(unix))]
    std::fs::copy(env!("CARGO_BIN_EXE_loom"), bin_dir.join("loom.exe")).unwrap();
    for h in ["session-start", "context", "pre-bash", "pre-read", "post-tool", "stop"] {
        b.hook(h, &folder, "path");
    }
    let path = std::env::join_paths([bin_dir.clone(), "/usr/bin".into(), "/bin".into()]).unwrap();
    let path = path.to_str().unwrap().to_string();
    let (code, v) = b.doctor(&folder, &path);
    assert!(problems(&v).is_empty(), "{:?}", problems(&v));
    assert_eq!(code, 0);

    // A folder with no plugin says how to install it there.
    let bare = b.home().join(".claude-other");
    std::fs::create_dir_all(&bare).unwrap();
    let (_, v) = b.doctor(&bare, &path);
    assert!(problems(&v).iter().any(|x| x.contains("no loom plugin in") && x.contains("loom plugin update")), "{v}");
    // An older plugin is named with its fix.
    let old = b.folder(".claude-old", "0.0.1");
    let (_, v) = b.doctor(&old, &path);
    assert!(problems(&v).iter().any(|x| x.contains("runs plugin 0.0.1, older than")), "{v}");
}

/// 26 Nov: agents guessed `loom release show` and `work link --reason`; both work now.
#[test]
fn release_show_and_work_link_reason() {
    use loom::store::Store;
    let b = Bin::new("doctor-commands");
    let ok = |args: &[&str]| -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = b.cmd(&all).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let work = ok(&["work", "new", "Invoices export", "--type", "feature", "--repo", "acme-app"]);
    let id = work["work"]["id"].as_str().or(work["id"].as_str()).expect("the new item's id").to_string();
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    db.write(|tx| {
        let rel = loom::domain::model::Release {
            id: "REL-1".into(),
            tags: [("app".to_string(), "rel-v0.1.2".to_string())].into_iter().collect(),
            recorded_at: T0.parse().unwrap(),
            verified_at: None,
            work_ids: vec![id.clone()],
            merged_into: None,
            rollback: Default::default(),
        };
        tx.insert_release(&rel, 1)?;
        let pr = loom::domain::model::Pr {
            url: "https://github.com/acme/acme-app/pull/7".into(),
            repo: "acme/acme-app".into(),
            number: 7,
            author_id: None,
            branch: Some("feat".into()),
            base: Some("main".into()),
            work_id: None,
            also_work: vec![],
            title: Some("x".into()),
            state: loom::domain::model::PrState::Open,
            review: loom::domain::model::PrReview::None,
            awaiting: loom::domain::model::PrAwaiting::None,
            review_rounds: 0,
            ci: loom::domain::model::CiState::None,
            checks: json!([]),
            head_sha: Some("a".repeat(40)),
            merge_sha: None,
            opened_at: None,
            merged_at: None,
            synced_at: T0.parse().unwrap(),
            detail: Default::default(),
        };
        tx.upsert_pr(&pr)
    })
    .unwrap();
    drop(db);
    for target in ["REL-1", "rel-v0.1.2", "app"] {
        let shown = ok(&["release", "show", target]);
        assert_eq!(shown["release"]["id"], "REL-1", "{target}");
        assert_eq!(shown["items"][0]["id"], id.as_str());
        assert_eq!(shown["items"][0]["title"], "Invoices export");
    }
    let missing = b.cmd(&["release", "show", "REL-9"]).output().unwrap();
    assert_eq!(missing.status.code(), Some(2));

    let linked =
        ok(&["work", "link", &id, "https://github.com/acme/acme-app/pull/7", "--reason", "the export lands here"]);
    assert_eq!(linked["work_id"], id.as_str());
    let mut db = loom::store::Db::open(&b.dir.join("data/loom.db")).unwrap();
    let q = loom::store::EventQuery { work_id: Some(id.clone()), ..Default::default() };
    let events = db.read(|r| r.events(&q)).unwrap();
    let why = events.iter().find_map(|e| e.data.get("reason").and_then(Value::as_str).map(str::to_string));
    assert_eq!(why.as_deref(), Some("the export lands here"));
}

/// The board's timing command. A small synthetic history seeds, every board read answers 200 on it, and
/// the bench refuses the database the config names.
#[test]
fn bench_seeds_a_synthetic_history_and_times_every_board_read() {
    let b = Bin::new("doctor-bench");
    let db = b.dir.join("bench").join("bench.db");
    std::fs::create_dir_all(db.parent().unwrap()).unwrap();
    let out = b.cmd(&["--json", "bench", "seed", "--db", db.to_str().unwrap(), "--events", "3000"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let seeded: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(seeded["events"].as_u64().unwrap() >= 2000, "{seeded}");
    assert!(seeded["items"].as_u64().unwrap() >= 5, "{seeded}");
    let again = b.cmd(&["bench", "seed", "--db", db.to_str().unwrap()]).output().unwrap();
    assert_eq!(again.status.code(), Some(3), "an existing file is never seeded over");

    let out = b
        .cmd(&["--json", "bench", "board", "--db", db.to_str().unwrap(), "--runs", "1", "--budget-ms", "60000"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let routes = report["routes"].as_array().unwrap();
    assert!(routes.len() >= 40, "{report}");
    assert!(routes.iter().all(|r| r["status"] == 200), "{report}");

    let real = b.dir.join("data/loom.db");
    let refused = b.cmd(&["bench", "board", "--db", real.to_str().unwrap()]).output().unwrap();
    assert_eq!(refused.status.code(), Some(3), "never the configured database");

    // Any database `bench seed` did not make is refused before it is opened, so a copy of a real
    // history is never timed (or migrated by opening it).
    let copy = b.dir.join("bench").join("copy.db");
    std::fs::copy(&real, &copy).unwrap();
    let before = std::fs::read(&copy).unwrap();
    for cmd in ["board", "pages"] {
        let refused = b.cmd(&["bench", cmd, "--db", copy.to_str().unwrap(), "--runs", "1"]).output().unwrap();
        assert_eq!(refused.status.code(), Some(3), "{cmd}: {}", String::from_utf8_lossy(&refused.stderr));
        assert!(String::from_utf8_lossy(&refused.stderr).contains("not made by `loom bench seed`"));
    }
    assert_eq!(std::fs::read(&copy).unwrap(), before, "the refused file is left as it was");
}

/// Not a check: measures what an agent's `loom db query` pays for its filtered temp copy of `event` on a database the
/// size of a busy one. Run by hand on a `loom bench seed` database with a release binary:
/// `BENCH_LOOM_BIN=<release loom> BENCH_DB=<seeded file> cargo test --test doctor -- --ignored --nocapture agent_db_query`.
#[test]
#[ignore]
fn agent_db_query_temp_copy_cost() {
    let (Ok(bin), Ok(db)) = (std::env::var("BENCH_LOOM_BIN"), std::env::var("BENCH_DB")) else {
        eprintln!("set BENCH_LOOM_BIN and BENCH_DB");
        return;
    };
    let b = Bin::new("doctor-dbquery");
    let run = |session: Option<&str>| {
        let mut c = Command::new(&bin);
        c.args(["--json", "db", "query", "select count(*) as n from event"])
            .env("LOOM_DB", &db)
            .env("LOOM_CONFIG", b.dir.join("loom.toml"))
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID")
            .env_remove("CLAUDE_CODE_SESSION_ID");
        stand_in::apply(&mut c, &b.dir);
        if let Some(s) = session {
            c.env("CLAUDE_CODE_SESSION_ID", s);
        }
        let t = std::time::Instant::now();
        let out = c.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        (t.elapsed().as_secs_f64(), String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    for (label, session) in [("owner (no copy)", None), ("agent (temp copy)", Some("bench-session"))] {
        let mut times: Vec<f64> = (0..5).map(|_| run(session).0).collect();
        times.sort_by(f64::total_cmp);
        println!("{label}: median {:.3} s, max {:.3} s, rows {}", times[2], times[4], run(session).1);
    }
}

/// A plugin update in a home where the old plugin is already switched off and Codex knows the marketplace under
/// another source: both end up current, whatever version Codex has. A move that fails leaves Codex on its old source.
#[cfg(unix)]
#[test]
fn a_plugin_update_moves_codex_to_the_new_source_and_accepts_an_old_plugin_already_off() {
    use std::os::unix::fs::PermissionsExt as _;
    let cases = [
        ("older", "0.0.1", "", true),
        ("newer", "99.0.0", "", true),
        ("unreachable", "0.0.1", "marketplace add /srv/new", false),
        ("not-installed", "99.0.0", "add loom@loom ", false),
    ];
    for (name, version, refused, moves) in cases {
        let b = Bin::new(&format!("plugin-update-{name}"));
        let cfg = std::fs::read_to_string(b.dir.join("loom.toml")).unwrap();
        let legacy = cfg.replace(r#"legacy = ["acme-engineering@acme-internal"]"#, r#"legacy = ["old@old"]"#);
        std::fs::write(b.dir.join("loom.toml"), legacy).unwrap();
        let claude = b.folder(".claude", "0.0.1");
        let installed = json!({"plugins": {"loom@loom": [{"version": "0.0.1"}], "old@old": [{"version": "0.0.1"}]}});
        std::fs::write(claude.join("plugins/installed_plugins.json"), installed.to_string()).unwrap();
        let markets = json!({"loom": {"source": {"source": "directory", "path": "/srv/new"}}});
        std::fs::write(claude.join("plugins/known_marketplaces.json"), markets.to_string()).unwrap();
        std::fs::write(claude.join("settings.json"), json!({"enabledPlugins": {"old@old": false}}).to_string()).unwrap();
        let codex = b.home().join(".codex");
        let cached = codex.join(format!("plugins/cache/loom/loom/{version}/.codex-plugin"));
        std::fs::create_dir_all(&cached).unwrap();
        std::fs::write(cached.join("plugin.json"), "{}").unwrap();
        let source = |path: &str| format!("[marketplaces.loom]\nsource = \"{path}\"\n");
        std::fs::write(codex.join("config.toml"), source("/srv/old")).unwrap();

        // Both refuse what the real ones refuse: switching off a plugin that is off, adding a name from another source.
        let fake_codex = format!(
            "c=\"$CODEX_HOME/config.toml\"\n[ \"$2 $3 $4\" != '{refused}' ] || exit 1\ncase \"$2 $3\" in\n  \
             'marketplace add') [ ! -e \"$c\" ] || grep -q \"\\\"$4\\\"\" \"$c\" || exit 1\n    \
             printf '[marketplaces.loom]\\nsource = \"%s\"\\n' \"$4\" >\"$c\";;\n  \
             'marketplace remove') rm \"$c\";;\nesac"
        );
        let bin = b.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        for (tool, body) in [("claude", "[ \"$2\" != disable ]"), ("codex", fake_codex.as_str())] {
            std::fs::write(bin.join(tool), format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(bin.join(tool), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = stand_in::path_with(&b.dir, format!("{}:/usr/bin:/bin", bin.display()));
        let out = b.cmd(&["plugin", "update"]).env("PATH", path).env_remove("CODEX_HOME").output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        let (report, now) = if moves { ("updated; in Codex", "/srv/new") } else { ("update failed", "/srv/old") };
        assert!(said.contains("loom@loom installed") && said.contains(report), "{name}: {said}");
        assert_eq!(std::fs::read_to_string(codex.join("config.toml")).unwrap(), source(now), "{name}");
    }
}
