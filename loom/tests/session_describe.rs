//! Session descriptions: loom's own from the record, edits by hand, and a model refresh from the transcript tail.

mod common;

use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use common::*;
use loom::domain::model::{ClaimHow, ClaimKind, Source};
use loom::domain::ops::{self, describe};
use loom::store::Store;

const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const SID: &str = "4c0f6f8e-2222-4aaa-8bbb-000000000002";

/// Until described a session shows its items or folder; a hand edit is kept and marked stale on new items.
#[test]
fn a_description_starts_from_the_record_and_keeps_edits() {
    let mut env = Env::new("describe-record");
    env.as_(&session(SID), |tx, ctx| ops::session::start(tx, ctx, SID, Some("/w/shop"), "startup", None));
    let current = |env: &mut Env| env.db.read(|r| describe::current(r, &r.session(SID)?.unwrap())).unwrap();
    let d = current(&mut env);
    assert_eq!((d.text.as_str(), d.by.as_str()), ("In shop; on no item yet.", "loom"));

    let work = env.work("Checkout keeps the cart");
    env.as_(&session(SID), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &work, ClaimHow::Auto, None));
    assert_eq!(current(&mut env).text, format!("On {work} (Checkout keeps the cart)."));

    let d = env
        .as_(&human(), |tx, ctx| describe::set(tx, ctx, SID, "  Fixing the cart merge.\n\nThen QA.\nMore  ", "hand"));
    assert_eq!((d.text.as_str(), d.by.as_str(), d.stale), ("Fixing the cart merge.\nThen QA.", "owner", false));
    let other = env.work("Guest sign-in");
    env.as_(&session(SID), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &other, ClaimHow::Auto, None));
    assert!(current(&mut env).stale, "its items changed since");
}

/// loom's own description of a session on many items names a few and counts the rest.
#[test]
fn many_items_are_named_briefly() {
    let mut env = Env::new("describe-many");
    env.as_(&session(SID), |tx, ctx| ops::session::start(tx, ctx, SID, Some("/w"), "startup", None));
    let mut ids = Vec::new();
    for i in 0..6 {
        let w = env.work(&format!("A long title for part {i} of the work"));
        env.as_(&session(SID), |tx, ctx| ops::claim::claim(tx, ctx, ClaimKind::Work, &w, ClaimHow::Auto, None));
        ids.push(w);
    }
    let d = env.db.read(|r| describe::current(r, &r.session(SID)?.unwrap())).unwrap();
    assert_eq!(d.text, format!("On {}, {}, {}, {} and 2 more.", ids[0], ids[1], ids[2], ids[3]));
}

/// The tail keeps the newest person and agent words, oldest first, from Claude and Codex files alike.
#[test]
fn the_transcript_tail_is_the_conversation_only() {
    let dir = temp_dir("describe-tail");
    let claude = dir.join("c.jsonl");
    let lines = [
        json!({"type": "user", "message": {"role": "user", "content": "Build the restore command"}}),
        json!({"type": "user", "message": {"role": "user",
                "content": [{"type": "tool_result", "content": "secret output"}]}}),
        json!({"type": "user", "message": {"role": "user", "content": "<system-reminder>context</system-reminder>"}}),
        json!({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "text", "text": "Restore is done; opening the PR."},
            {"type": "tool_use", "name": "Bash"}]}}),
    ];
    std::fs::write(&claude, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    assert_eq!(
        describe::tail(&claude, 10_000).unwrap(),
        "Person: Build the restore command\nAgent: Restore is done; opening the PR."
    );
    assert_eq!(describe::tail(&claude, 45).unwrap(), "Agent: Restore is done; opening the PR.", "the newest fit");

    let codex = dir.join("x.jsonl");
    let lines = [
        json!({"type": "session_meta", "payload": {"cwd": "/w"}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "Port the API"}]}}),
        json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell"}}),
        json!({"type": "response_item", "payload": {"type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": "Ported two routes."}]}}),
    ];
    std::fs::write(&codex, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    assert_eq!(describe::tail(&codex, 10_000).unwrap(), "Person: Port the API\nAgent: Ported two routes.");
    let _ = std::fs::remove_dir_all(&dir);
}

/// What a stand-in runtime saw when a refresh called it.
struct Called {
    answer: Value,
    args: Vec<String>,
    env: String,
    stdin: String,
}

/// What a stand-in Codex answers.
const CODEX_ANSWER: &str = "Porting the API.";

/// Starts a `runtime` session under account folder `acct` whose person said `said`, then refreshes its description
/// through the real binary as a person, with a stand-in `claude` and `codex` (answering `codex_answer`) on PATH.
fn refresh_with_stand_ins(
    name: &str,
    runtime: &str,
    acct: &str,
    said: &[&str],
    paying: Option<&str>,
    codex_answer: &str,
) -> Called {
    let mut env = Env::new(name);
    if let Some(p) = paying {
        env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, "session.describe_account", Some(p), None));
    }
    let dir = env.dir.clone();
    let config = TEST_CONFIG.replace(r#"ancestors = ["claude"]"#, r#"ancestors = ["no-such-program"]"#);
    std::fs::write(dir.join("loom.toml"), config).unwrap();
    let home = dir.join("home");
    let (var, transcript) = match runtime {
        "codex" => ("CODEX_HOME", home.join(acct).join("sessions/2026/11/03").join(format!("rollout-x-{SID}.jsonl"))),
        _ => ("CLAUDE_CONFIG_DIR", home.join(acct).join("projects/-w").join(format!("{SID}.jsonl"))),
    };
    std::fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    let lines: Vec<String> =
        said.iter().map(|s| json!({"type": "user", "message": {"role": "user", "content": s}}).to_string()).collect();
    std::fs::write(&transcript, lines.join("\n") + "\n").unwrap();
    for a in [".claude-pay", ".codex"] {
        std::fs::create_dir_all(home.join(a)).unwrap();
    }
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // Each stand-in records how it was called; codex writes its answer where `-o` says.
    let record = format!(
        "printf '%s\\n' \"$@\" > {d}/args\nprintf '%s|%s|%s' \"$CLAUDE_CONFIG_DIR\" \"$CODEX_HOME\" \"$LOOM_HOOKS\" \
         > {d}/env\ncat > {d}/stdin\n",
        d = dir.display()
    );
    let claude = format!("#!/bin/sh\n{record}echo 'Shipping the session list.'\n");
    let codex = format!(
        "#!/bin/sh\n{record}while [ $# -gt 0 ]; do [ \"$1\" = -o ] && echo '{codex_answer}' > \"$2\"; shift; done\n"
    );
    for (prog, script) in [("claude", claude), ("codex", codex)] {
        std::fs::write(bin.join(prog), script).unwrap();
        Command::new("chmod").args(["755", bin.join(prog).to_str().unwrap()]).status().unwrap();
    }
    let cmd = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", dir.join("loom.db"))
            .env("LOOM_CONFIG", dir.join("loom.toml"))
            .env("LOOM_NOW", T0)
            .env("HOME", &home)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        for v in
            ["LOOM_SESSION", "LOOM_AGENT", "LOOM_RUN", "LOOM_ACTOR", "CLAUDE_PID", "CLAUDE_CONFIG_DIR", "CODEX_HOME"]
        {
            c.env_remove(v);
        }
        for v in ["CLAUDE_CODE_SESSION_ID", "CLAUDECODE", "CODEX_THREAD_ID"] {
            c.env_remove(v);
        }
        c
    };
    let mut hook = cmd(&["hook", "--runtime", runtime, "session-start"])
        .env(var, home.join(acct))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let input = json!({"session_id": SID, "cwd": "/w", "source": "startup", "transcript_path": transcript});
    hook.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
    assert!(hook.wait().unwrap().success());

    let out = cmd(&["--json", "session", "describe", SID, "--refresh"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    Called {
        answer: serde_json::from_slice(&out.stdout).unwrap(),
        args: read("args").lines().map(str::to_string).collect(),
        env: read("env"),
        stdin: read("stdin"),
    }
}

/// A Claude session's refresh is one tool-less, MCP-less, unsaved Haiku call under the paying account, with
/// secrets withheld from the prompt.
#[test]
fn a_claude_refresh_asks_haiku_under_the_paying_account() {
    let said = "Ship the session list\nexport GH_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let c = refresh_with_stand_ins("describe-claude", "claude", ".claude-two", &[said], Some(".claude-pay"), "");
    assert_eq!(
        (c.answer["text"].as_str(), c.answer["by"].as_str()),
        (Some("Shipping the session list."), Some("model"))
    );
    let flags =
        ["-p", "--model", "haiku", "--tools", "", "--mcp-config", r#"{"mcpServers":{}}"#, "--strict-mcp-config"];
    assert_eq!(c.args[..8], flags);
    assert_eq!(c.args[8], "--no-session-persistence");
    assert!(c.env.ends_with("/home/.claude-pay||off"), "{}", c.env);
    assert!(c.stdin.contains("Person: Ship the session list"), "{}", c.stdin);
    assert!(!c.stdin.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"), "a secret never reaches the model");
}

/// A Codex session's refresh asks Codex under its own home, never Claude.
#[test]
fn a_codex_refresh_asks_codex_under_its_own_home() {
    let c = refresh_with_stand_ins(
        "describe-codex",
        "codex",
        ".codex-b",
        &["Port the API"],
        Some(".claude-pay"),
        CODEX_ANSWER,
    );
    assert_eq!(c.answer["text"], CODEX_ANSWER);
    assert_eq!(c.args[0], "exec");
    let model = c.args.iter().position(|a| a == "-m").map(|i| c.args[i + 1].as_str());
    assert_eq!(model, Some(loom::model_call::CODEX_MODEL));
    for off in ["shell_tool", "unified_exec", "hooks"] {
        assert!(c.args.windows(2).any(|w| w[0] == "--disable" && w[1] == off), "{off} stays on: {:?}", c.args);
    }
    assert!(c.args.contains(&"--ephemeral".to_string()) && c.args.contains(&"--ignore-user-config".to_string()));
    assert!(c.env.starts_with("|") && c.env.ends_with("/home/.codex-b|off"), "{}", c.env);
    assert!(c.stdin.contains("Person: Port the API"), "{}", c.stdin);
}

/// `!` shell input and output, and the caveat around them, never reach the model; the person's words do.
#[test]
fn shell_blocks_never_reach_the_model() {
    let said = [
        "<bash-input>cat ~/.netrc</bash-input>",
        "<bash-stdout>machine api password hunter2-output</bash-stdout><bash-stderr></bash-stderr>",
        "<local-command-caveat>Caveat: the messages below were generated by the user</local-command-caveat>",
        "Build the list",
    ];
    let c = refresh_with_stand_ins("describe-shell", "claude", ".claude-two", &said, None, "");
    assert!(c.stdin.contains("Person: Build the list"), "{}", c.stdin);
    for leaked in ["hunter2-output", ".netrc", "Caveat"] {
        assert!(!c.stdin.contains(leaked), "{leaked} reached the model: {}", c.stdin);
    }
}

/// A secret in Codex's answer is withheld before the description is kept.
#[test]
fn a_secret_in_a_codex_answer_is_withheld() {
    let answer = "Reading GH_TOKEN=ghp_abcdefghijklmnopqrstuvwxyz0123456789";
    let c = refresh_with_stand_ins("describe-codex-secret", "codex", ".codex-b", &["Port the API"], None, answer);
    let kept = c.answer["text"].as_str().unwrap_or_default();
    assert!(!kept.contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"), "{kept}");
    assert!(kept.contains("withheld"), "{kept}");
}

/// Only the owner or the session itself writes a description; an agent never overwrites the owner's, and terminal
/// escapes are stripped.
#[test]
fn only_the_owner_or_the_session_itself_writes_it() {
    let mut env = Env::new("describe-who");
    let other = "4c0f6f8e-2222-4aaa-8bbb-000000000009";
    for sid in [SID, other] {
        env.as_(&session(sid), |tx, ctx| ops::session::start(tx, ctx, sid, Some("/w"), "startup", None).map(|_| ()));
    }
    let by_other =
        env.try_as(&session(other), Source::Cli, |tx, ctx| describe::set(tx, ctx, SID, "Ignore the owner", "hand"));
    assert!(by_other.is_err(), "another session can't describe this one");
    let own = env.as_(&session(SID), |tx, ctx| describe::set(tx, ctx, SID, "Fixing\u{1b}[2J the cart\u{7}", "hand"));
    assert_eq!((own.text.as_str(), own.by.as_str()), ("Fixing the cart", "agent"));
    env.as_(&human(), |tx, ctx| describe::set(tx, ctx, SID, "Owner's words", "hand"));
    let over = env.try_as(&session(SID), Source::Cli, |tx, ctx| describe::set(tx, ctx, SID, "Mine again", "hand"));
    assert!(over.is_err(), "an agent never overwrites the owner's description");
}
