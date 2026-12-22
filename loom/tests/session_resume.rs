//! Resuming and restoring sessions: the command for each conversation and which sessions a restore reopens.

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use common::*;
use loom::domain::event::ty;
use loom::domain::ops::{self, resume};
use loom::store::Store;

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const CLAUDE_ID: &str = "4c0f6f8e-1111-4aaa-8bbb-000000000001";
const CODEX_ID: &str = "01a2984b-fe98-7d13-aa2d-f4f19b37821b";

/// The real binary on a scratch database and home folder.
struct Bin {
    dir: PathBuf,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bin {
    fn new(name: &str) -> Bin {
        let dir = temp_dir(name);
        std::fs::write(dir.join("loom.toml"), TEST_CONFIG).unwrap();
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        std::fs::create_dir_all(dir.join("home")).unwrap();
        Bin { dir }
    }

    fn home(&self) -> PathBuf {
        self.dir.join("home")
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
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env_remove("CLAUDE_PID")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID");
        c
    }

    /// Fires a SessionStart hook as `runtime` would, under the account folder `env` names.
    fn start(&self, runtime: &str, sid: &str, cwd: &str, env: Option<(&str, PathBuf)>, transcript: Option<&Path>) {
        let mut c = self.cmd(&["hook", "--runtime", runtime, "session-start"]);
        if let Some((var, dir)) = env {
            c.env(var, dir);
        }
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let input = json!({"session_id": sid, "cwd": cwd, "hook_event_name": "SessionStart", "source": "startup",
                           "transcript_path": transcript});
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
    }

    /// Runs hook `name` with `input`; returns what it prints.
    fn hook(&self, name: &str, input: Value) -> String {
        let mut c = self.cmd(&["hook", name]);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "hook {name} failed");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Runs `args` as session `sid`; returns its stdout.
    fn as_session(&self, sid: &str, args: &[&str]) -> String {
        let out = self.cmd(args).env("LOOM_SESSION", sid).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn name(&self, sid: &str, name: &str) {
        let out = self.cmd(&["session", "name", name, "--session", sid]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    fn print(&self, spec: &str) -> Value {
        let out = self.cmd(&["--json", "session", "resume", spec, "--print"]).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

/// The words a POSIX shell reads from `line`, without running it.
fn words(line: &str) -> Vec<String> {
    let script = format!("set -- {}; for w in \"$@\"; do printf '%s\\n' \"$w\"; done", line.replace(" && ", " "));
    let out = Command::new("sh").args(["-c", &script]).env("HOME", "/h").output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
}

#[test]
fn a_claude_session_resumes_under_its_account_in_its_folder() {
    let b = Bin::new("resume-claude");
    let acct = b.home().join(".claude-work");
    let transcript = acct.join("projects/-w-app").join(format!("{CLAUDE_ID}.jsonl"));
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    std::fs::write(&transcript, "{}\n").unwrap();
    b.start("claude", CLAUDE_ID, "/w/app", Some(("CLAUDE_CONFIG_DIR", acct)), Some(&transcript));
    b.name(CLAUDE_ID, "Haru");

    let x = b.print("Haru");
    assert_eq!(x["runtime"], "claude");
    assert_eq!(x["account"], ".claude-work");
    assert_eq!(x["cwd"], "/w/app");
    assert_eq!(x["command"], format!("cd /w/app && CLAUDE_CONFIG_DIR=~/.claude-work claude --resume {CLAUDE_ID}"));
    assert_eq!(b.print(&CLAUDE_ID[..8])["session_id"], CLAUDE_ID, "an id prefix finds it too");
}

#[test]
fn a_codex_session_resumes_with_codex_under_its_home() {
    let b = Bin::new("resume-codex");
    std::fs::create_dir_all(b.home().join(".codex")).unwrap();
    std::fs::create_dir_all(b.home().join(".codex-b")).unwrap();
    b.start("codex", CODEX_ID, "/w/codex", None, None);
    b.name(CODEX_ID, "Codex app");
    let x = b.print("Codex app");
    assert_eq!(x["runtime"], "codex");
    assert_eq!(x["account"], ".codex");
    assert_eq!(x["command"], format!("cd /w/codex && codex resume {CODEX_ID}"), "the default home sets nothing");

    let other = "01a2984b-fe98-7d13-aa2d-f4f19b37821c";
    b.start("codex", other, "/w/codex", Some(("CODEX_HOME", b.home().join(".codex-b"))), None);
    let x = b.print(other);
    assert_eq!(x["command"], format!("cd /w/codex && CODEX_HOME=~/.codex-b codex resume {other}"));
}

/// Folders and accounts with quotes, spaces and `$( )` stay single inert shell words.
#[test]
fn names_and_folders_with_quotes_stay_one_word() {
    let b = Bin::new("resume-quotes");
    let acct = b.home().join(".claude it's $(id)");
    std::fs::create_dir_all(&acct).unwrap();
    let cwd = "/w/it's a \"dir\" $(touch pwned)";
    b.start("claude", CLAUDE_ID, cwd, Some(("CLAUDE_CONFIG_DIR", acct)), None);
    b.name(CLAUDE_ID, "Kai the second");
    let x = b.print("kai the second");
    let line = x["command"].as_str().unwrap();
    assert_eq!(
        words(line),
        vec![
            "cd".to_string(),
            cwd.to_string(),
            "CLAUDE_CONFIG_DIR=~/.claude it's $(id)".to_string(),
            "claude".into(),
            "--resume".into(),
            CLAUDE_ID.into()
        ],
        "{line}"
    );
    // Run without the `cd`, the variable expands to the account folder and nothing else runs.
    let (_, run) = line.split_once(" && ").unwrap();
    let run = run.replace(&format!("claude --resume {CLAUDE_ID}"), "printenv CLAUDE_CONFIG_DIR");
    let out = Command::new("sh").args(["-c", &run]).env("HOME", "/h").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "/h/.claude it's $(id)", "{run}");
}

/// A session recorded without account or folder takes both from its conversation file.
#[test]
fn an_old_session_takes_its_account_and_folder_from_its_file() {
    let mut env = Env::new("resume-backfill");
    let home = env.dir.join("home");
    let t = home.join(".claude-two/projects/-w-old").join(format!("{CLAUDE_ID}.jsonl"));
    std::fs::create_dir_all(t.parent().unwrap()).unwrap();
    std::fs::write(&t, "{\"type\":\"summary\"}\n{\"type\":\"user\",\"cwd\":\"/w/old\"}\n").unwrap();
    let day = T0[..10].replace('-', "/");
    let rollout = home.join(".codex/sessions").join(day).join(format!("rollout-2026-11-03T10-00-00-{CODEX_ID}.jsonl"));
    std::fs::create_dir_all(rollout.parent().unwrap()).unwrap();
    let meta = r#"{"type":"session_meta","payload":{"id":"x","cwd":"/w/cx","originator":"Codex Desktop"}}"#;
    std::fs::write(&rollout, format!("{meta}\n")).unwrap();
    for sid in [CLAUDE_ID, CODEX_ID] {
        env.as_(&session(sid), |tx, ctx| ops::session::start(tx, ctx, sid, None, "startup", None));
    }
    let live = Default::default();
    let probe = resume::Probe { home: &home, booted_at: None, runs: &|_, _| false, live: &live };
    let now = env.now();
    let (claude, codex) = env
        .db
        .read(|r| Ok((resume::find(r, now, CLAUDE_ID, &probe)?, resume::find(r, now, CODEX_ID, &probe)?)))
        .unwrap();
    assert_eq!(
        (claude.runtime.as_str(), claude.account.as_deref(), claude.cwd.as_deref()),
        ("claude", Some(".claude-two"), Some("/w/old"))
    );
    assert_eq!(
        claude.command.as_deref(),
        Some(format!("cd /w/old && CLAUDE_CONFIG_DIR=~/.claude-two claude --resume {CLAUDE_ID}").as_str())
    );
    assert_eq!(
        (codex.runtime.as_str(), codex.account.as_deref(), codex.cwd.as_deref()),
        ("codex", Some(".codex"), Some("/w/cx"))
    );
    // The Codex app keeps its own conversations: resumable by hand, never reopened by a restore.
    assert_eq!(codex.opened_by.as_deref(), Some("Codex Desktop"));
    let later = now.plus(std::time::Duration::from_secs(86_400));
    assert!(resume::restore_reason(&codex, false, later).unwrap_err().contains("Codex Desktop"));
    // With no runtime on record and no file on disk, it can't be resumed.
    let lost = "01a2984b-fe98-7d13-aa2d-f4f19b37821f";
    env.as_(&session(lost), |tx, ctx| ops::session::start(tx, ctx, lost, Some("/w"), "startup", None));
    let x = env.db.read(|r| resume::find(r, now, lost, &probe)).unwrap();
    assert!(x.command.is_none() && x.missing.is_some(), "{x:?}");
    // The account found is kept for the session.
    let kept = env.as_(&human(), |tx, _| resume::backfill(tx, &[claude.clone(), codex.clone()]));
    assert_eq!(kept, 2);
    let acct = env.db.read(|r| Ok(r.session(CLAUDE_ID)?.unwrap().account)).unwrap();
    assert_eq!(acct.as_deref(), Some(".claude-two"));
}

/// Restore reopens sessions cut off together, never running, left, short-lived or much older ones.
#[test]
fn restore_reopens_the_sessions_cut_off_together() {
    let mut env = Env::new("resume-restore");
    let home = env.dir.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let start = |env: &mut Env, sid: &str, pid: Option<i64>| {
        env.as_(&session(sid), |tx, ctx| {
            ops::session::start(tx, ctx, sid, Some("/w"), "startup", None)?;
            tx.set_session_account(sid, ".claude")?;
            let data = match pid {
                Some(p) => json!({"pid": p, "comm": "claude", "host": "h", "runtime": "claude"}),
                None => json!({"host": "h", "runtime": "claude"}),
            };
            ops::emit(tx, ctx, ctx.event(ty::SESSION_PROCESS).session(Some(sid)).data(data))?;
            Ok(())
        });
    };
    let seen = |env: &mut Env, sid: &str| env.as_(&human(), |tx, ctx| tx.touch_session(sid, ctx.now));
    let end =
        |env: &mut Env, sid: &str, why: &str| env.as_(&human(), |tx, ctx| ops::session::end(tx, ctx, sid, why, None));

    // Two days back: one cut off long before the others.
    start(&mut env, "stale", Some(11));
    env.advance(60);
    seen(&mut env, "stale");
    env.advance(48 * 60);
    for sid in ["kai", "kaze", "running", "exited", "picker", "gone"] {
        start(
            &mut env,
            sid,
            Some(match sid {
                "running" => 99,
                _ => 12,
            }),
        );
    }
    start(&mut env, "noproc", None);
    env.advance(1);
    end(&mut env, "picker", "resume");
    env.advance(2 * 60);
    for sid in ["kai", "kaze", "running", "exited", "gone", "noproc"] {
        seen(&mut env, sid);
    }
    end(&mut env, "exited", "prompt_input_exit");
    end(&mut env, "gone", "process gone");
    env.advance(1);
    seen(&mut env, "kai");
    // The machine went down; it is back an hour later.
    env.advance(60);
    let live = Default::default();
    let probe =
        resume::Probe { home: &home, booted_at: None, runs: &|pid, comm| pid == 99 && comm == "claude", live: &live };
    let now = env.now();
    let within = std::time::Duration::from_secs(24 * 3600);
    let all = env.db.read(|r| resume::list(r, now, within, &probe)).unwrap();
    let set: Vec<&str> = all.iter().filter(|x| x.restore).map(|x| x.session_id.as_str()).collect();
    assert_eq!(set, vec!["kai", "gone", "kaze", "noproc"], "most recently seen first: {all:#?}");
    let why = |sid: &str| all.iter().find(|x| x.session_id == sid).unwrap().why.clone();
    assert!(why("running").contains("running now"), "{}", why("running"));
    assert!(why("exited").contains("left on purpose"), "{}", why("exited"));
    assert!(why("picker").contains("left on purpose"), "{}", why("picker"));
    assert!(why("stale").contains("before the latest"), "{}", why("stale"));

    // A pid recorded before the machine booted is someone else's now.
    let booted = resume::Probe { booted_at: Some(now.minus(std::time::Duration::from_secs(600))), ..probe };
    let all = env.db.read(|r| resume::list(r, now, within, &booted)).unwrap();
    assert!(all.iter().find(|x| x.session_id == "running").unwrap().restore, "its old pid is not it");

    // Opening a running session is refused; the command still prints.
    let running = env.db.read(|r| resume::find(r, now, "running", &probe)).unwrap();
    assert!(resume::openable(&running).is_err());
    assert!(running.command.is_some());
    // A session seen in the last minutes with no process on record may still be running.
    seen(&mut env, "noproc");
    let now = env.now();
    let all = env.db.read(|r| resume::list(r, now, within, &probe)).unwrap();
    assert!(!all.iter().find(|x| x.session_id == "noproc").unwrap().restore);
}

/// A resumed session is not woken by what queued while it was closed; its person's first prompt shows it as background.
#[test]
fn a_resumed_session_waits_for_its_person_before_loom_mail() {
    let b = Bin::new("resume-quiet");
    let (kai, back) = ("4c0f6f8e-3333-4aaa-8bbb-000000000003", CLAUDE_ID);
    b.start("claude", kai, "/w", None, None);
    b.start("claude", back, "/w", None, None);
    b.hook("session-end", json!({"session_id": back, "hook_event_name": "SessionEnd", "reason": "other"}));
    b.as_session(kai, &["room", "say", "--to", "all", "look at the PR"]);

    let brief = b.hook(
        "session-start",
        json!({"session_id": back, "cwd": "/w", "hook_event_name": "SessionStart", "source": "resume"}),
    );
    assert!(brief.contains("this session was resumed"), "{brief}");
    let inbox = b.as_session(back, &["--json", "inbox", "--session", back]);
    assert_eq!(serde_json::from_str::<Value>(&inbox).unwrap(), json!([]), "nothing wakes it");

    let prompt = |text: &str| {
        b.hook("context", json!({"session_id": back, "hook_event_name": "UserPromptSubmit", "prompt": text}))
    };
    let wake = prompt("1 loom message(s) arrived: `loom room read`");
    assert!(wake.contains("\"block\""), "a wake-up prompt is turned away: {wake}");
    let first = prompt("where were we?");
    assert!(first.contains("queued while this session was closed") && first.contains("look at the PR"), "{first}");

    b.as_session(kai, &["room", "say", "--to", back, "one more thing"]);
    let inbox = b.as_session(back, &["--json", "inbox", "--session", back]);
    assert!(inbox.contains("one more thing"), "after its person's prompt loom reaches it again: {inbox}");
}
