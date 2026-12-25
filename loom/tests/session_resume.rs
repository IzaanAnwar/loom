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

/// A conversation id made from a short label, so tests read by name.
fn uid(label: &str) -> String {
    let n = label.bytes().fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(b as u64)) % 0xffff_ffff_ffff;
    format!("4c0f6f8e-0000-4aaa-8bbb-{n:012x}")
}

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
        stand_in::apply(&mut c, &self.dir);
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

    /// Runs hook `name` as `runtime` fires it.
    fn hook_as(&self, runtime: &str, name: &str, input: Value) -> String {
        let mut c = self.cmd(&["hook", "--runtime", runtime, name]);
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
    b.name(CLAUDE_ID, "Alpha");

    let x = b.print("Alpha");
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
    b.name(CLAUDE_ID, "Second one");
    let x = b.print("second one");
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
    assert!(resume::restore_reason(&codex, later).unwrap_err().contains("Codex Desktop"));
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
#[cfg(unix)] // a resume line is a POSIX shell line, for a Unix folder
#[test]
fn restore_reopens_the_sessions_cut_off_together() {
    let mut env = Env::new("resume-restore");
    let home = env.dir.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let work = env.dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let dir = work.to_str().unwrap().to_string();
    let start = |env: &mut Env, sid: &str, pid: Option<i64>| {
        env.as_(&session(sid), |tx, ctx| {
            ops::session::start(tx, ctx, sid, Some(&dir), "startup", None)?;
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
    start(&mut env, &uid("stale"), Some(11));
    env.advance(60);
    seen(&mut env, &uid("stale"));
    env.advance(48 * 60);
    for name in ["alpha", "beta", "running", "exited", "picker", "gone"] {
        start(&mut env, &uid(name), Some(if name == "running" { 99 } else { 12 }));
    }
    start(&mut env, &uid("noproc"), None);
    env.advance(1);
    end(&mut env, &uid("picker"), "resume");
    env.advance(2 * 60);
    for name in ["alpha", "beta", "running", "exited", "gone", "noproc"] {
        seen(&mut env, &uid(name));
        env.advance(1);
    }
    end(&mut env, &uid("exited"), "prompt_input_exit");
    end(&mut env, &uid("gone"), "process gone");
    env.advance(1);
    seen(&mut env, &uid("alpha"));
    // The machine went down; it is back an hour later.
    env.advance(60);
    let live = Default::default();
    let probe =
        resume::Probe { home: &home, booted_at: None, runs: &|pid, comm| pid == 99 && comm == "claude", live: &live };
    let now = env.now();
    let within = std::time::Duration::from_secs(24 * 3600);
    let all = env.db.read(|r| resume::list(r, now, within, &probe)).unwrap();
    let set: Vec<String> = all.iter().filter(|x| x.restore).map(|x| x.session_id.clone()).collect();
    assert_eq!(set, ["alpha", "noproc", "gone", "beta"].map(uid), "most recently seen first: {all:#?}");
    let why = |name: &str| all.iter().find(|x| x.session_id == uid(name)).unwrap().why.clone();
    assert!(why("running").contains("running now"), "{}", why("running"));
    assert!(why("exited").contains("left on purpose"), "{}", why("exited"));
    assert!(why("picker").contains("left on purpose"), "{}", why("picker"));
    assert!(why("stale").contains("before the latest"), "{}", why("stale"));

    // A pid recorded before the machine booted is someone else's now.
    let booted = resume::Probe { booted_at: Some(now.minus(std::time::Duration::from_secs(600))), ..probe };
    let all = env.db.read(|r| resume::list(r, now, within, &booted)).unwrap();
    assert!(all.iter().find(|x| x.session_id == uid("running")).unwrap().restore, "its old pid is not it");

    // Opening a running session is refused; the command still prints.
    let running = env.db.read(|r| resume::find(r, now, &uid("running"), &probe)).unwrap();
    assert!(resume::openable(&running, now).is_err());
    assert!(running.command.is_some());
    // A session seen in the last minutes with no process on record may still be running.
    seen(&mut env, &uid("noproc"));
    let now = env.now();
    let all = env.db.read(|r| resume::list(r, now, within, &probe)).unwrap();
    assert!(!all.iter().find(|x| x.session_id == uid("noproc")).unwrap().restore);
}

/// A session reopened after it was killed (no end recorded) is not woken by what queued; its person's first
/// prompt, even one starting "loom: ", shows that as background.
#[test]
fn a_resumed_session_waits_for_its_person_before_loom_mail() {
    for runtime in ["claude", "codex"] {
        let b = Bin::new(&format!("resume-quiet-{runtime}"));
        let (peer, back) = (uid("peer"), uid("back"));
        b.start(runtime, &peer, "/w", None, None);
        b.start(runtime, &back, "/w", None, None);
        b.as_session(&peer, &["room", "say", "--to", "all", "look at the PR"]);

        let start = json!({"session_id": back, "cwd": "/w", "hook_event_name": "SessionStart", "source": "resume"});
        let brief = b.hook_as(runtime, "session-start", start);
        assert!(brief.contains("this session was resumed"), "{runtime}: {brief}");
        assert!(!brief.contains("wake you when idle"), "{runtime}: {brief}");
        let inbox = b.as_session(&back, &["--json", "inbox", "--session", &back]);
        assert_eq!(serde_json::from_str::<Value>(&inbox).unwrap(), json!([]), "{runtime}: nothing wakes it");

        let prompt =
            json!({"session_id": back, "hook_event_name": "UserPromptSubmit", "prompt": "loom: where were we?"});
        let first = b.hook_as(runtime, "context", prompt);
        assert!(first.contains("queued while this session was closed"), "{runtime}: {first}");
        assert!(first.contains("look at the PR"), "{runtime}: {first}");

        b.as_session(&peer, &["room", "say", "--to", &back, "one more thing"]);
        let inbox = b.as_session(&back, &["--json", "inbox", "--session", &back]);
        assert!(inbox.contains("one more thing"), "{runtime}: after its person's prompt loom reaches it: {inbox}");
    }
}

/// The real binary as a person at a terminal, on `env`'s database, with a stand-in `osascript` that logs each tab
/// and fails to open one in a folder named `broken`, and a stand-in `open`; both log every call they get.
#[cfg(target_os = "macos")]
struct Person<'a> {
    env: &'a Env,
    home: PathBuf,
}

#[cfg(target_os = "macos")]
impl Person<'_> {
    fn new(env: &Env) -> Person<'_> {
        let home = env.dir.join("home");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let config = TEST_CONFIG.replace(r#"ancestors = ["claude"]"#, r#"ancestors = ["no-such-program"]"#);
        std::fs::write(env.dir.join("loom.toml"), config).unwrap();
        let bin = env.dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (tabs, calls) = (env.dir.join("tabs"), env.dir.join("calls"));
        let log = format!("printf '%s\\n' \"$0\" >> {}\n", calls.display());
        let osascript = format!(
            "#!/bin/sh\n{log}case \"$4\" in */broken) exit 1;; esac\nprintf '%s\\n' \"$5\" >> {}\n",
            tabs.display()
        );
        for (name, script) in [("osascript", osascript), ("open", format!("#!/bin/sh\n{log}"))] {
            std::fs::write(bin.join(name), script).unwrap();
            Command::new("chmod").args(["755", bin.join(name).to_str().unwrap()]).status().unwrap();
        }
        Person { env, home }
    }

    fn run(&self, session: Option<&str>, args: &[&str]) -> std::process::Output {
        let bin = format!("{}:/usr/bin:/bin", self.env.dir.join("bin").display());
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", self.env.dir.join("loom.db"))
            .env("LOOM_CONFIG", self.env.dir.join("loom.toml"))
            .env("LOOM_NOW", self.env.now().to_string())
            .env("HOME", &self.home)
            .env("PATH", stand_in::path_with(&self.env.dir, bin))
            .env_remove("TERM_PROGRAM");
        for var in ["LOOM_SESSION", "LOOM_AGENT", "LOOM_RUN", "LOOM_ACTOR", "CLAUDE_CONFIG_DIR", "CODEX_HOME"] {
            c.env_remove(var);
        }
        for var in ["CLAUDE_PID", "CLAUDE_CODE_SESSION_ID", "CLAUDECODE", "CODEX_THREAD_ID"] {
            c.env_remove(var);
        }
        if let Some(s) = session {
            c.env("LOOM_SESSION", s);
        }
        stand_in::apply(&mut c, &self.env.dir);
        c.output().unwrap()
    }

    /// The tabs opened so far, one typed line each.
    fn tabs(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.env.dir.join("tabs")).unwrap_or_default();
        log.lines().map(str::to_string).collect()
    }

    /// Every opener call so far, tab or not.
    fn calls(&self) -> usize {
        std::fs::read_to_string(self.env.dir.join("calls")).unwrap_or_default().lines().count()
    }
}

/// Starts session `label` in `cwd` under the default account, seen `lived` minutes after it started.
fn cut_off(env: &mut Env, label: &str, cwd: &Path, lived: u64) -> String {
    let sid = uid(label);
    let dir = cwd.to_str().unwrap().to_string();
    env.as_(&session(&sid), |tx, ctx| {
        ops::session::start(tx, ctx, &sid, Some(&dir), "startup", None)?;
        tx.set_session_account(&sid, ".claude")?;
        let data = json!({"host": "h", "runtime": "claude"});
        ops::emit(tx, ctx, ctx.event(ty::SESSION_PROCESS).session(Some(&sid)).data(data))?;
        Ok(())
    });
    env.advance(lived);
    env.as_(&human(), |tx, ctx| tx.touch_session(&sid, ctx.now));
    sid
}

/// Only a person opens sessions, one tab per conversation: a second resume or restore while it opens is refused, and
/// a tab that fails runs no other opener and leaves the line to paste.
/// Terminal tabs open on macOS only; elsewhere loom prints the command instead.
#[cfg(target_os = "macos")]
#[test]
fn only_a_person_opens_a_session_and_only_once() {
    let mut env = Env::new("resume-open");
    let work = env.dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let one = cut_off(&mut env, "one", &work, 30);
    let two = cut_off(&mut env, "two", &work, 30);
    let gone_dir = env.dir.join("removed");
    std::fs::create_dir_all(&gone_dir).unwrap();
    let three = cut_off(&mut env, "three", &gone_dir, 30);
    std::fs::remove_dir_all(&gone_dir).unwrap();
    let broken = env.dir.join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    let four = cut_off(&mut env, "four", &broken, 30);
    env.advance(60);
    let p = Person::new(&env);

    let agent = p.run(Some(&two), &["session", "resume", &one, "--terminal", "terminal"]);
    assert!(!agent.status.success(), "an agent can't open a session");
    assert!(String::from_utf8_lossy(&agent.stderr).contains("only a person"));
    assert!(p.run(Some(&two), &["session", "restore", "--terminal", "terminal"]).status.code() != Some(0));
    assert!(p.tabs().is_empty());
    let printed = p.run(Some(&two), &["session", "resume", &one, "--print"]);
    assert!(printed.status.success(), "an agent may still print the command");

    let first = p.run(None, &["session", "resume", &one, "--terminal", "terminal"]);
    assert!(first.status.success(), "{first:?}");
    let again = p.run(None, &["session", "resume", &one, "--terminal", "terminal"]);
    assert!(String::from_utf8_lossy(&again.stderr).contains("opening now"), "{again:?}");
    assert_eq!(p.tabs().len(), 1);

    // A restore skips the one opening and the one whose folder is gone, goes on past a tab that fails, and keeps
    // what it opened in its answer.
    let restore = p.run(None, &["--json", "session", "restore", "--terminal", "terminal"]);
    assert_eq!(restore.status.code(), Some(2), "{restore:?}");
    let done: Value = serde_json::from_slice(&restore.stdout).unwrap();
    assert_eq!(done["opened"][0]["session_id"], two.as_str(), "{done}");
    assert_eq!(done["failed"][0]["session_id"], four.as_str(), "{done}");
    assert!(done["failed"][0]["paste"].as_str().unwrap().ends_with(&four), "the person gets the line: {done}");
    let tabs = p.tabs();
    assert_eq!(tabs.len(), 2);
    assert_eq!(p.calls(), 3, "the failed tab ran one opener and nothing after it");
    assert!(tabs[1].ends_with(&two) && !tabs.iter().any(|t| t.ends_with(&three)), "{tabs:?}");

    // The tab that failed released its hold; nothing that opened is offered again.
    let again = p.run(None, &["--json", "session", "restore", "--dry-run"]);
    let all: Value = serde_json::from_slice(&again.stdout).unwrap();
    let by = |sid: &str| all.as_array().unwrap().iter().find(|x| x["session_id"] == sid).unwrap().clone();
    assert!(by(&four)["restore"] == true && by(&four)["reopened_at"].is_null(), "{all}");
    assert!(by(&three)["why"].as_str().unwrap().contains("folder"), "{all}");
    for sid in [&one, &two, &three] {
        assert_eq!(by(sid)["restore"], false, "{all}");
    }

    // A resume whose tab fails prints the line to paste, runs nothing else, and can be tried again.
    for _ in 0..2 {
        let failed = p.run(None, &["session", "resume", &four, "--terminal", "terminal"]);
        let said = String::from_utf8_lossy(&failed.stdout);
        assert_eq!(failed.status.code(), Some(2), "{failed:?}");
        assert!(said.contains("Paste this in your terminal: ") && said.trim_end().ends_with(&four), "{said}");
    }
    assert_eq!(p.calls(), 5, "one opener per click");
}

/// A folder that is an option or holds control characters, a bad account or a malformed id is never a command.
#[test]
fn unsafe_folders_and_ids_never_become_a_command() {
    let mut env = Env::new("resume-unsafe");
    let home = env.dir.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let cases = [
        (uid("plain"), "/w", ".claude", None),
        (uid("option"), "-eproperty p : (do shell script \"touch /tmp/x\")", ".claude", Some("folder")),
        (uid("control"), "/w\u{3}touch PWNED\n", ".claude", Some("folder")),
        (uid("account"), "/w", ".claude\u{3}\n", Some("control characters")),
        ("not-a-conversation-id".to_string(), "/w", ".claude", Some("not a conversation id")),
    ];
    for (sid, cwd, account, _) in &cases {
        env.as_(&session(sid), |tx, ctx| {
            ops::session::start(tx, ctx, sid, Some(cwd), "startup", None)?;
            tx.set_session_account(sid, account)?;
            let data = json!({"host": "h", "runtime": "claude"});
            ops::emit(tx, ctx, ctx.event(ty::SESSION_PROCESS).session(Some(sid)).data(data))?;
            Ok(())
        });
    }
    let live = Default::default();
    let probe = resume::Probe { home: &home, booted_at: None, runs: &|_, _| false, live: &live };
    let now = env.now();
    for (sid, _, _, refused) in &cases {
        let x = env.db.read(|r| resume::find(r, now, sid, &probe)).unwrap();
        match refused {
            None => assert!(x.command.is_some(), "{x:?}"),
            Some(what) => assert!(x.command.is_none() && x.missing.as_deref().unwrap().contains(what), "{x:?}"),
        }
    }
}

/// Restore leaves sessions put to rest; an account read from disk is the newest copy's and says where it came from.
#[test]
fn rest_and_the_newest_conversation_file_are_honoured() {
    let mut env = Env::new("resume-rest");
    let home = env.dir.join("home");
    let resting = cut_off(&mut env, "resting", Path::new("/w"), 30);
    env.as_(&human(), |tx, ctx| tx.set_session_rest(&resting, Some(ctx.now), Some("owner")));
    let copied = uid("copied");
    for acct in [".claude-old", ".claude-new"] {
        let t = home.join(acct).join("projects/-w").join(format!("{copied}.jsonl"));
        std::fs::create_dir_all(t.parent().unwrap()).unwrap();
        std::fs::write(&t, "{\"cwd\":\"/w\"}\n").unwrap();
        Command::new("touch")
            .args(["-t", if acct == ".claude-old" { "202601010000" } else { "202602010000" }])
            .arg(&t)
            .status()
            .unwrap();
    }
    env.as_(&session(&copied), |tx, ctx| ops::session::start(tx, ctx, &copied, None, "startup", None).map(|_| ()));
    env.advance(60);
    let live = Default::default();
    let probe = resume::Probe { home: &home, booted_at: None, runs: &|_, _| false, live: &live };
    let now = env.now();
    let x = env.db.read(|r| resume::find(r, now, &resting, &probe)).unwrap();
    assert_eq!(resume::restore_reason(&x, now).unwrap_err(), "put to rest by the owner");
    let x = env.db.read(|r| resume::find(r, now, &copied, &probe)).unwrap();
    assert_eq!(x.account.as_deref(), Some(".claude-new"));
    assert!(x.account_from.as_deref().is_some_and(|f| f.contains(".claude-new")), "{x:?}");
}

/// A live session keeps the account it started under; a resume records the one it runs under now.
#[test]
fn a_live_session_keeps_its_account_until_resumed() {
    let b = Bin::new("resume-account");
    let (one, two) = (b.home().join(".claude-one"), b.home().join(".claude-two"));
    for acct in [&one, &two] {
        std::fs::create_dir_all(acct).unwrap();
    }
    let sid = uid("live");
    b.start("claude", &sid, "/w", Some(("CLAUDE_CONFIG_DIR", one)), None);
    let again = |source: &str| {
        let input = json!({"session_id": sid, "cwd": "/w", "hook_event_name": "SessionStart", "source": source});
        let mut c = b.cmd(&["hook", "session-start"]);
        c.env("CLAUDE_CONFIG_DIR", &two);
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        assert!(child.wait().unwrap().success());
        b.print(&sid)["account"].as_str().unwrap().to_string()
    };
    assert_eq!(again("compact"), ".claude-one");
    assert_eq!(again("resume"), ".claude-two");
}

/// Claude Code's registry gives a session's start only from the file of the process it runs in now: a file an
/// earlier process left behind, read before or after it, never replaces it.
#[test]
fn a_sessions_start_comes_from_its_live_process_file() {
    let home = std::env::temp_dir().join(format!("loom-registry-starts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let sessions = home.join(".claude").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let sid = uid("registry");
    let write = |pid: i64, at: i64| {
        let body = json!({"pid": pid, "sessionId": sid, "startedAt": at});
        std::fs::write(sessions.join(format!("{pid}.json")), body.to_string()).unwrap();
    };
    let start = |live: i64| {
        let live = std::collections::BTreeMap::from([(sid.clone(), live)]);
        resume::registry_starts(&home, &live).get(&sid).map(|t| t.unix_ms())
    };
    // The live process's file is written first and the stale one after, sorting before it and then after it.
    write(500, 5_000);
    write(100, 1_000);
    assert_eq!(start(500), Some(5_000), "a stale file sorting first");
    std::fs::remove_file(sessions.join("100.json")).unwrap();
    write(900, 9_000);
    assert_eq!(start(500), Some(5_000), "a stale file sorting last");
    assert_eq!(start(700), None, "no file for the live process: no start");
    let _ = std::fs::remove_dir_all(&home);
}
