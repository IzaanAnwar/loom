//! CER-486: the secrets vault and `loom share`, through the real binary. The vault uses its file store here
//! (`LOOM_SECRET_STORE=file`), so no test touches the Keychain.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

use common::{T0, temp_dir};
use loom::store::{Db, EventQuery, Store};

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const VALUE: &str = "s3cr3t-Value-7781";

struct Vault {
    dir: PathBuf,
}

impl Drop for Vault {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Vault {
    fn new(name: &str) -> Vault {
        let v = Vault { dir: temp_dir(name) };
        let cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
        std::fs::write(v.dir.join("loom.toml"), cfg).unwrap();
        drop(Db::open(&v.dir.join("data/loom.db")).unwrap());
        v
    }

    fn cmd(&self, args: &[&str], agent: Option<&str>) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", self.dir.join("data/loom.db"))
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("LOOM_NOW", T0)
            .env("LOOM_SECRET_STORE", "file")
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE");
        if let Some(s) = agent {
            c.env("LOOM_SESSION", s).env("LOOM_ACTOR", "agent:main");
        }
        c
    }

    fn run(&self, args: &[&str], agent: Option<&str>, stdin: &str) -> Output {
        let mut child =
            self.cmd(args, agent).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }

    fn start_session(&self, id: &str) {
        let input = json!({"session_id": id, "cwd": "/w", "source": "startup", "hook_event_name": "SessionStart"});
        let out = self.run(&["hook", "session-start"], None, &input.to_string());
        assert!(out.status.success());
    }
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

/// The owner puts a value, grants it to one session, and that session runs a command with it; the value never
/// shows in any output, event or message, an ungranted session is refused, and no agent can grant.
#[test]
fn a_granted_session_uses_a_secret_it_never_sees() {
    let v = Vault::new("vault-use");
    v.start_session("s-1");
    v.start_session("s-2");
    let put = v.run(&["secret", "put", "API_KEY"], None, &format!("{VALUE}\n"));
    assert!(put.status.success(), "{}", text(&put));
    let agent_put = v.run(&["secret", "put", "OTHER_KEY"], Some("s-1"), "x-value-1234");
    assert!(!agent_put.status.success(), "only the owner puts");

    let echo = ["secret", "exec", "API_KEY", "--", "sh", "-c", "echo key=$API_KEY; echo err=$API_KEY >&2"];
    let refused = v.run(&echo, Some("s-1"), "");
    assert!(!refused.status.success() && text(&refused).contains("may not use API_KEY"), "{}", text(&refused));
    let self_grant = v.run(&["secret", "grant", "API_KEY", "--to", "s-1"], Some("s-1"), "");
    assert!(
        !self_grant.status.success() && text(&self_grant).contains("only the owner grants"),
        "{}",
        text(&self_grant)
    );

    assert!(v.run(&["secret", "grant", "API_KEY", "--to", "s-1"], None, "").status.success());
    let used = v.run(&echo, Some("s-1"), "");
    assert!(used.status.success(), "{}", text(&used));
    assert_eq!(
        String::from_utf8_lossy(&used.stdout).trim(),
        "key=***",
        "the command had it, the output never shows it"
    );
    assert!(String::from_utf8_lossy(&used.stderr).contains("err=***"));
    assert!(!v.run(&echo, Some("s-2"), "").status.success(), "a grant is per session");

    assert!(v.run(&["secret", "revoke", "API_KEY", "--from", "s-1"], None, "").status.success());
    assert!(!v.run(&echo, Some("s-1"), "").status.success(), "revoked");
    let list = v.run(&["--json", "secret", "list"], None, "");
    let list: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(list[0]["name"], "API_KEY");

    let mut db = Db::open(&v.dir.join("data/loom.db")).unwrap();
    let events = db.read(|r| r.events(&EventQuery::default())).unwrap();
    assert!(events.iter().any(|e| e.kind == "secret.used"), "each use is recorded");
    let all = serde_json::to_string(&events).unwrap();
    assert!(!all.contains(VALUE), "no event holds the value");
}

/// `loom share` keeps a report in loom (outside any scratchpad) and tells the member, with how to copy it out.
#[test]
fn a_shared_report_is_kept_and_named_to_its_reader() {
    let v = Vault::new("vault-share");
    v.start_session("s-1");
    let report = v.dir.join("report.md");
    std::fs::write(&report, "# Findings\nall green\n").unwrap();
    let out = v.run(&["--json", "share", report.to_str().unwrap(), "--to", "s-1", "--note", "QA run"], None, "");
    assert!(out.status.success(), "{}", text(&out));
    let got: Value = serde_json::from_slice(&out.stdout).unwrap();
    let id = got["artefact"]["id"].as_str().unwrap().to_string();
    std::fs::remove_file(&report).unwrap();
    let copy = v.dir.join("copy.md");
    let back = v.run(&["room", "artefact", &id, "--out", copy.to_str().unwrap()], Some("s-1"), "");
    assert!(back.status.success(), "{}", text(&back));
    assert_eq!(
        std::fs::read_to_string(&copy).unwrap().trim_end(),
        "# Findings\nall green",
        "it outlived the original file"
    );
}
