//! LOOM-152 proofs through the real binary: hooks record observed mistakes on their own, `mistake add` records one
//! tool call from its transcript or a person's or agent's note, and the reads count observed and human records only.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use common::{T0, stand_in, temp_dir};
/// Every value set, for a made-up company (the built-in defaults are neutral).
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");

struct Bin {
    dir: PathBuf,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const SID: &str = "s-mistake-0001";

impl Bin {
    fn new(name: &str, auto: bool) -> Bin {
        let dir = temp_dir(name);
        let mut cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
        if !auto {
            cfg = cfg.replace("[mistakes]\nauto = true", "[mistakes]\nauto = false");
        }
        std::fs::write(dir.join("loom.toml"), cfg).unwrap();
        // Hooks never create the database; the session that runs them has one.
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        Bin { dir }
    }

    fn cmd(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_loom"));
        c.args(args)
            .env("LOOM_DB", self.dir.join("data/loom.db"))
            .env("LOOM_CONFIG", self.dir.join("loom.toml"))
            .env("LOOM_NOW", T0)
            .env_remove("LOOM_SESSION")
            .env_remove("LOOM_AGENT")
            .env_remove("LOOM_RUN")
            .env_remove("LOOM_ACTOR")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDECODE")
            .env_remove("CODEX_THREAD_ID");
        for (k, v) in env {
            c.env(k, v);
        }
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn json(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, Value) {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.cmd(&all, env).output().unwrap();
        let v = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!("{args:?}: {e}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
        });
        (out.status.code().unwrap(), v)
    }

    fn ok(&self, args: &[&str], env: &[(&str, &str)]) -> Value {
        let (code, v) = self.json(args, env);
        assert_eq!(code, 0, "{args:?}: {v}");
        v
    }

    fn hook(&self, name: &str, input: Value) -> Value {
        let mut child = self.cmd(&["hook", name], &[]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap() }
    }

    fn failure(&self, tool: &str, id: &str, error: &str) {
        self.hook(
            "post-tool",
            json!({"session_id": SID, "hook_event_name": "PostToolUseFailure", "tool_name": tool, "tool_use_id": id,
                   "tool_input": {"command": "make check"}, "error": error}),
        );
    }

    fn success(&self, tool: &str) {
        self.hook(
            "post-tool",
            json!({"session_id": SID, "hook_event_name": "PostToolUse", "tool_name": tool, "tool_use_id": "ok",
                   "tool_input": {"command": "true"}, "tool_response": {"stdout": ""}}),
        );
    }

    fn all(&self) -> Vec<Value> {
        self.ok(&["mistake", "list", "--claims", "--guards"], &[]).as_array().unwrap().clone()
    }
}

#[test]
fn a_loom_guard_block_is_recorded_once_as_observed_with_what_was_loaded() {
    let b = Bin::new("mistake-guard", true);
    b.hook(
        "session-start",
        json!({"session_id": SID, "cwd": "/tmp", "source": "startup", "transcript_path": "/nope.jsonl"}),
    );
    b.hook(
        "instructions-loaded",
        json!({"session_id": SID, "file_path": "/r/app/CLAUDE.md", "memory_type": "Project", "load_reason": "session_start"}),
    );
    b.hook(
        "post-tool",
        json!({"session_id": SID, "hook_event_name": "PostToolUse", "tool_name": "Skill", "tool_use_id": "sk",
               "tool_input": {"skill": "acme-engineering:loom-work"}, "tool_response": {}}),
    );
    let pre = json!({"session_id": SID, "cwd": "/tmp", "hook_event_name": "PreToolUse", "tool_name": "Bash",
                     "tool_use_id": "toolu_guard", "tool_input": {"command": "export LOOM_ACTOR=owner; loom work list"}});
    let out = b.hook("pre-bash", pre.clone());
    assert_eq!(out.pointer("/hookSpecificOutput/permissionDecision"), Some(&json!("deny")), "{out}");
    b.hook("pre-bash", pre);
    b.failure("Bash", "toolu_guard", "PreToolUse:Bash hook error: blocked");

    let all = b.all();
    assert_eq!(all.len(), 1, "one record per tool call: {all:?}");
    let m = &all[0];
    assert_eq!((m["kind"].as_str(), m["provenance"].as_str()), (Some("tool_error"), Some("observed")));
    assert_eq!((m["signal"].as_str(), m["detected_by"].as_str()), (Some("loom_guard"), Some("hook")));
    assert_eq!(m["transcript_ref"], "toolu_guard");
    assert!(m["tool_input"].as_str().unwrap().contains("LOOM_ACTOR=***"), "{m}");
    assert!(m["error_text"].as_str().unwrap().contains("LOOM_"), "{m}");
    let loaded: Vec<&str> = m["loaded"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(loaded, vec!["instructions:/r/app/CLAUDE.md", "skill:acme-engineering:loom-work"]);

    assert_eq!(b.ok(&["mistake", "list"], &[]), json!([]), "a guard hit is no mistake");
    let stats = b.ok(&["mistake", "stats", "--guards"], &[]);
    assert_eq!((stats["prevented"].as_u64(), stats["guards"][0]["hits"].as_u64()), (Some(1), Some(1)));
    let source: Vec<&str> = stats["by_source"].as_array().unwrap().iter().filter_map(|c| c["key"].as_str()).collect();
    assert_eq!(source, vec!["claude_md", "hook", "skill"]);
    assert_eq!(b.ok(&["mistake", "list", "--guards", "--source", "agents_md"], &[]), json!([]));
    assert_eq!(b.ok(&["mistake", "list", "--guards", "--loaded", "loom-work"], &[]).as_array().unwrap().len(), 1);
}

#[test]
fn the_same_tool_failing_three_times_in_a_row_is_recorded_once_and_a_success_resets_it() {
    let b = Bin::new("mistake-repeat", true);
    b.failure("Bash", "f1", "Exit code 1\nfailed");
    b.failure("Bash", "f2", "Exit code 1\nfailed");
    b.success("Read");
    b.failure("Bash", "f3", "Exit code 1\nfailed");
    b.failure("Bash", "f4", "Exit code 1\nfailed");
    assert!(b.all().is_empty(), "a success in between resets the count");
    b.failure("Bash", "f5", "Exit code 2\nexport TOKEN=ghp_abcdefghijklmnopqrstuvwxyz012345\nstill failing");
    b.failure("Bash", "f6", "Exit code 1\nfailed");
    let all = b.all();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!((all[0]["signal"].as_str(), all[0]["exit_code"].as_i64()), (Some("repeated_failure"), Some(2)));
    let err = all[0]["error_text"].as_str().unwrap();
    assert!(!err.contains("ghp_") && err.contains("[withheld: looks like"), "{err}");

    b.failure("Bash", "d1", "The user doesn't want to proceed with this tool use. The tool use was rejected");
    b.hook(
        "permission-denied",
        json!({"session_id": SID, "tool_name": "Bash", "tool_use_id": "p1", "tool_input": {"command": "rm -rf /"},
               "reason": "auto mode classifier: destructive"}),
    );
    let signals: Vec<String> = b.all().iter().map(|m| m["signal"].as_str().unwrap().to_string()).collect();
    assert_eq!(signals, vec!["permission_denied", "user_denied", "repeated_failure"]);
}

#[test]
fn auto_capture_switches_off() {
    let b = Bin::new("mistake-off", false);
    for id in ["a", "b", "c"] {
        b.failure("Bash", id, "Exit code 1");
    }
    b.hook(
        "pre-bash",
        json!({"session_id": SID, "hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_use_id": "g",
               "tool_input": {"command": "export LOOM_ACTOR=owner; true"}}),
    );
    assert!(b.all().is_empty());
}

#[test]
fn a_flagged_call_is_recorded_from_its_transcript_and_notes_carry_their_writer() {
    let b = Bin::new("mistake-flag", true);
    let transcript = b.dir.join("t.jsonl");
    let lines = [
        json!({"type": "assistant", "sessionId": SID, "cwd": "/r/acme-app", "gitBranch": "patch-release",
               "timestamp": "2026-11-05T15:01:15.467Z",
               "message": {"usage": {"input_tokens": 3, "cache_read_input_tokens": 160_000}, "content": [
                 {"type": "thinking", "thinking": "never stored"},
                 {"type": "tool_use", "id": "toolu_gate", "name": "Bash",
                  "input": {"command": "gh run view 42046749025 --log-failed"}}]}}),
        json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_gate",
               "content": "FAIL page.test.tsx\n  ReferenceError: React is not defined"}]}}),
    ];
    std::fs::write(&transcript, lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n")).unwrap();
    let t = transcript.display().to_string();
    let m = b.ok(
        &[
            "mistake",
            "add",
            "--kind",
            "process_skip",
            "--tool-use",
            "toolu_gate",
            "--transcript",
            &t,
            "--match",
            "React is not defined",
            "--detected-by",
            "ci",
            "--impact",
            "https://github.com/x/y/actions/runs/1",
            "-m",
            "jest, tsc and lint passed locally",
        ],
        &[],
    );
    assert_eq!((m["provenance"].as_str(), m["signal"].as_str()), (Some("observed"), Some("flagged")));
    assert_eq!(m["at"], "2026-11-05T15:01:15.467Z");
    assert_eq!((m["context_tokens"].as_i64(), m["git_branch"].as_str()), (Some(160_003), Some("patch-release")));
    assert!(m["error_text"].as_str().unwrap().contains("React is not defined"));
    assert_eq!(m["transcript_ref"], "toolu_gate line 1");
    assert_eq!(m["notes"][0]["provenance"], "human");
    assert!(!m.to_string().contains("never stored"), "no model text");

    let id = m["id"].as_str().unwrap();
    let noted = b.ok(&["mistake", "note", id, "-m", "the gate was skipped"], &[("LOOM_SESSION", SID)]);
    assert_eq!(noted["notes"][1]["provenance"], "agent_claim");
    let out = b.cmd(&["mistake", "show", id], &[]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("Notes (human):") && text.contains("Agent's claim (unverified):"), "{text}");

    let (code, err) = b.json(&["mistake", "note", id, "--fix", "if I had read the skill"], &[]);
    assert_eq!(code, 2, "{err}");
    let (code, _) = b.json(&["mistake", "add", "--kind", "other", "-m", "password: Hunter2xyz9"], &[]);
    assert_eq!(code, 3, "a credential is refused");
    let (code, _) = b.json(&["mistake", "add", "--kind", "other"], &[]);
    assert_eq!(code, 2, "a record with no observed call needs a note");
    let (code, _) = b.json(&["mistake", "add", "--kind", "other", "--tool-use", "toolu_none", "--transcript", &t], &[]);
    assert_eq!(code, 2, "an unknown call");
}

#[test]
fn agents_claims_stay_out_of_the_default_reads() {
    let b = Bin::new("mistake-claims", true);
    // A wrong claim said in text needs no tool call, but a link that shows it.
    let (code, err) =
        b.json(&["mistake", "add", "--kind", "hallucination", "-m", "I reported a deploy"], &[("LOOM_SESSION", SID)]);
    assert_eq!(code, 2);
    assert!(err.to_string().contains("--impact <link that shows it>"), "{err}");
    let claim = b.ok(
        &[
            "mistake",
            "add",
            "--kind",
            "hallucination",
            "-m",
            "I reported a deploy that never ran",
            "--impact",
            "M-179010",
            "--detected-by",
            "agent",
        ],
        &[("LOOM_SESSION", SID)],
    );
    assert_eq!(claim["provenance"], "agent_claim");
    assert_eq!((claim["impact_ref"].as_str(), claim["detected_by"].as_str()), (Some("M-179010"), Some("self")));
    let human = b.ok(&["mistake", "add", "--kind", "process_skip", "-m", "merged before the final review"], &[]);
    assert_eq!(human["provenance"], "human");
    let list = b.ok(&["mistake", "list"], &[]);
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert_eq!(list[0]["id"], human["id"]);
    let stats = b.ok(&["mistake", "stats"], &[]);
    assert_eq!((stats["total"].as_u64(), stats["claims_left_out"].as_u64()), (Some(1), Some(1)));
    assert_eq!(b.ok(&["mistake", "stats", "--claims"], &[])["total"], 2);
    assert_eq!(b.ok(&["mistake", "list", "--kind", "hallucination"], &[]), json!([]));
}

/// A transcript whose last compaction summary says `summary`.
fn compacted(dir: &std::path::Path, summary: &str) -> String {
    let path = dir.join("compacted.jsonl");
    let lines = [
        json!({"type": "system", "subtype": "compact_boundary", "content": "Conversation compacted"}),
        json!({"type": "user", "isCompactSummary": true, "uuid": "u-summary-1",
               "message": {"role": "user", "content": summary}}),
        json!({"type": "attachment", "attachment": {"type": "file", "content": "restored file"}}),
    ];
    let text: Vec<String> = lines.iter().map(Value::to_string).collect();
    std::fs::write(&path, text.join("\n")).unwrap();
    path.display().to_string()
}

#[test]
fn a_secret_in_a_compaction_summary_is_flagged_without_its_value() {
    let b = Bin::new("mistake-compact-secret", true);
    let token = "ghp_Zx9Qw8Er7Ty6Ui5Op4As3Df2Gh1Jk0Lz9Xc8";
    let summary = format!(
        "This session is being continued from a previous conversation.\n## 1. Primary Request\nThe owner gave the \
         QA key: export DNS_API_TOKEN={token} and said keep it verbatim."
    );
    let transcript = compacted(&b.dir, &summary);
    let out = b.hook(
        "session-start",
        json!({"session_id": SID, "cwd": "/tmp", "source": "compact", "transcript_path": transcript}),
    );
    let context = out.pointer("/hookSpecificOutput/additionalContext").and_then(Value::as_str).unwrap_or("");
    assert!(context.contains("compaction summary") && context.contains("secret"), "{context}");
    assert!(context.contains("must not repeat or use it"), "{context}");
    assert!(!context.contains(token) && !context.contains("Zx9Qw8"), "the warning never carries the value");
    let all = b.all();
    let flagged: Vec<&Value> = all.iter().filter(|m| m["signal"] == "secret_in_summary").collect();
    assert_eq!(flagged.len(), 1, "{all:?}");
    let m = flagged[0];
    assert_eq!((m["provenance"].as_str(), m["detected_by"].as_str()), (Some("observed"), Some("hook")));
    assert_eq!(m["transcript_ref"], "u-summary-1");
    assert!(!m.to_string().contains("Zx9Qw8"), "no value stored: {m}");
    assert_eq!(m["outcome"], "caught_before_merge", "nothing stopped it: it counts");
    assert_eq!(b.ok(&["mistake", "list"], &[]).as_array().unwrap().len(), 1);

    b.hook(
        "session-start",
        json!({"session_id": SID, "cwd": "/tmp", "source": "compact", "transcript_path": transcript}),
    );
    assert_eq!(b.all().iter().filter(|m| m["signal"] == "secret_in_summary").count(), 1, "once per summary");
}

#[test]
fn a_clean_compaction_summary_adds_no_warning() {
    let b = Bin::new("mistake-compact-clean", true);
    let transcript = compacted(
        &b.dir,
        "This session is being continued.\nThe QA DNS key lives in the env var DNS_API_TOKEN and in Key Vault \
         entry qa-dns-key; never paste it.",
    );
    let out = b.hook(
        "session-start",
        json!({"session_id": SID, "cwd": "/tmp", "source": "compact", "transcript_path": transcript}),
    );
    let context = out.pointer("/hookSpecificOutput/additionalContext").and_then(Value::as_str).unwrap_or("");
    assert!(!context.contains("compaction summary"), "{context}");
    assert!(b.all().iter().all(|m| m["signal"] != "secret_in_summary"));
}
