//! Agent commands through the installed hooks, as a runtime runs them: a Bash call's PreToolUse, the command in a
//! real shell, then its PostToolUse (or PostToolUseFailure), each named by its tool_use_id, plus the hooks around
//! calls (Stop, SubagentStart/Stop, UserPromptSubmit, SessionEnd). What loom recorded is read back through
//! `loom db query`.

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use super::hooks::{Bench, later};
use super::repo::FILE;

/// A member of the room making calls: a session's main agent, or one of its subagents.
#[derive(Clone, Copy, Debug)]
pub struct Who {
    pub sid: &'static str,
    pub agent: Option<&'static str>,
}

pub const S1: Who = Who { sid: "s1", agent: None };
pub const S2: Who = Who { sid: "s2", agent: None };
/// s1's subagent.
pub const A1: Who = Who { sid: "s1", agent: Some("agent-a1") };

static IDS: AtomicU32 = AtomicU32::new(0);

/// A new tool_use_id.
pub fn id() -> String {
    format!("toolu_r{}", IDS.fetch_add(1, Ordering::Relaxed))
}

/// What a hook added to the model's context.
pub fn context(out: &Value) -> String {
    let h = &out["hookSpecificOutput"]["additionalContext"];
    h.as_str().unwrap_or_default().to_string()
}

/// One commit reservation, as `claim.take` records it.
#[derive(Clone, Debug, PartialEq)]
pub struct Take {
    pub path: String,
    pub by: String,
    pub session: Option<String>,
    pub run: Option<String>,
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub how: Option<String>,
    pub dir: Option<String>,
}

impl Bench {
    /// The hooks run at `mins` minutes after the bench's start from now on.
    pub fn at(&self, mins: u64) {
        *self.clock.borrow_mut() = later(mins);
    }

    fn now(&self) -> String {
        self.clock.borrow().clone()
    }

    fn input(&self, who: Who, dir: &Path, command: &str, id: &str, event: &str) -> Value {
        let mut v = json!({"session_id": who.sid, "cwd": dir, "hook_event_name": event, "tool_name": "Bash",
            "tool_use_id": id, "tool_input": {"command": command}});
        if let Some(a) = who.agent {
            v["agent_id"] = json!(a);
        }
        v
    }

    /// `who`'s Bash call `command` in `dir` reaches PreToolUse: its id and what the hook said.
    pub fn pre(&self, who: Who, dir: &Path, command: &str) -> (String, Value) {
        let id = id();
        let out = self.pre_as(who, dir, command, &id);
        (id, out)
    }

    /// `who`'s Bash call `command` starts, and PreToolUse lets it run: its id.
    pub fn start(&self, who: Who, dir: &Path, command: &str) -> String {
        let (id, out) = self.pre(who, dir, command);
        assert!(super::hooks::denied(&out).is_none(), "{command} was denied: {out}");
        id
    }

    pub fn pre_as(&self, who: Who, dir: &Path, command: &str, id: &str) -> Value {
        let input = self.input(who, dir, command, id, "PreToolUse");
        self.hook_at(&self.now(), "hooks.json", "PreToolUse", Some("Bash"), &input)
    }

    /// The call `id` ended: its PostToolUse, or PostToolUseFailure when it failed.
    pub fn post(&self, who: Who, dir: &Path, command: &str, id: &str, ok: bool) -> Value {
        self.post_with(who, dir, command, id, ok, json!({"stdout": "", "stderr": "", "interrupted": false}))
    }

    pub fn post_with(&self, who: Who, dir: &Path, command: &str, id: &str, ok: bool, response: Value) -> Value {
        let event = if ok { "PostToolUse" } else { "PostToolUseFailure" };
        let mut input = self.input(who, dir, command, id, event);
        input["tool_response"] = response;
        if !ok {
            input["error"] = json!("Exit code 1");
        }
        self.hook_at(&self.now(), "hooks.json", event, None, &input)
    }

    /// A tool call that is not Bash (a background job's output read back, an edit), through PostToolUse.
    pub fn post_tool(&self, who: Who, dir: &Path, tool: &str, input: Value, response: Value) -> Value {
        let mut v = json!({"session_id": who.sid, "cwd": dir, "hook_event_name": "PostToolUse", "tool_name": tool,
            "tool_use_id": id(), "tool_input": input, "tool_response": response});
        if let Some(a) = who.agent {
            v["agent_id"] = json!(a);
        }
        self.hook_at(&self.now(), "hooks.json", "PostToolUse", None, &v)
    }

    /// `command` in a real shell in `dir`, as `sid`'s Bash tool runs it (no session: the owner's terminal).
    pub fn sh(&self, sid: Option<&str>, dir: &Path, command: &str) -> Output {
        let mut c = Command::new("bash");
        c.arg("-c").arg(command).current_dir(dir);
        self.stand_in(&mut c);
        if let Some(sid) = sid {
            c.env("LOOM_SESSION", sid);
        }
        c.stdin(Stdio::null()).output().unwrap()
    }

    /// Starts `command` in a real shell without waiting for it.
    pub fn sh_spawn(&self, sid: Option<&str>, dir: &Path, command: &str) -> std::process::Child {
        let mut c = Command::new("bash");
        c.arg("-c").arg(command).current_dir(dir);
        self.stand_in(&mut c);
        if let Some(sid) = sid {
            c.env("LOOM_SESSION", sid);
        }
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    }

    /// One whole call: PreToolUse, the command, PostToolUse (or the failure). What its PostToolUse said.
    pub fn bash(&self, who: Who, dir: &Path, command: &str) -> Value {
        let (id, pre) = self.pre(who, dir, command);
        assert!(super::hooks::denied(&pre).is_none(), "{command} was denied: {pre}");
        let out = self.sh(Some(who.sid), dir, command);
        self.post(who, dir, command, &id, out.status.success())
    }

    pub fn subagent_start(&self, who: Who) {
        let input = json!({"session_id": who.sid, "agent_id": who.agent.unwrap(), "agent_type": "general-purpose",
            "cwd": self.repo.root, "hook_event_name": "SubagentStart"});
        self.hook_at(&self.now(), "hooks.json", "SubagentStart", None, &input);
    }

    pub fn subagent_stop(&self, who: Who) -> Value {
        let input = json!({"session_id": who.sid, "agent_id": who.agent.unwrap(), "cwd": self.repo.root,
            "hook_event_name": "SubagentStop", "last_assistant_message": "done"});
        self.hook_at(&self.now(), "hooks.json", "SubagentStop", None, &input)
    }

    pub fn stop(&self, sid: &str) -> Value {
        let input = json!({"session_id": sid, "cwd": self.repo.root, "hook_event_name": "Stop",
            "stop_hook_active": true});
        self.hook_at(&self.now(), "hooks.json", "Stop", None, &input)
    }

    pub fn prompt(&self, sid: &str, text: &str) -> Value {
        let input =
            json!({"session_id": sid, "cwd": self.repo.root, "hook_event_name": "UserPromptSubmit", "prompt": text});
        self.hook_at(&self.now(), "hooks.json", "UserPromptSubmit", None, &input)
    }

    pub fn session_end(&self, sid: &str) -> Value {
        let input = json!({"session_id": sid, "cwd": self.repo.root, "hook_event_name": "SessionEnd",
            "reason": "other"});
        self.hook_at(&self.now(), "hooks.json", "SessionEnd", None, &input)
    }

    /// Rows of a read-only SQL statement over the bench's database.
    pub fn rows(&self, sql: &str) -> Vec<Value> {
        let out = self.loom(&["db", "query", "--json", "--limit", "5000", sql]);
        assert!(out.status.success(), "{sql}: {}", String::from_utf8_lossy(&out.stderr));
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        v["rows"].as_array().cloned().unwrap_or_default()
    }

    /// Every reservation a commit made (`by: commit`), oldest first.
    pub fn commit_takes(&self) -> Vec<Take> {
        let s = |v: &Value| v.as_str().map(str::to_string);
        self.rows(
            "SELECT json_extract(data,'$.path') p, json_extract(data,'$.by') b, session_id s, run_id r, \
             json_extract(data,'$.commit') c, json_extract(data,'$.branch') br, json_extract(data,'$.how') h, \
             json_extract(data,'$.dir') d FROM event WHERE type = 'claim.take' AND json_extract(data,'$.by') = 'commit' \
             ORDER BY seq",
        )
        .iter()
        .map(|r| Take {
            path: s(&r["p"]).unwrap_or_default(),
            by: s(&r["b"]).unwrap_or_default(),
            session: s(&r["s"]),
            run: s(&r["r"]),
            commit: s(&r["c"]),
            branch: s(&r["br"]),
            how: s(&r["h"]),
            dir: s(&r["d"]),
        })
        .collect()
    }

    /// How many events of `kind` there are, and their data.
    pub fn events(&self, kind: &str) -> Vec<Value> {
        self.rows(&format!("SELECT data, session_id, subject FROM event WHERE type = '{kind}' ORDER BY seq"))
            .into_iter()
            .map(|r| {
                let mut d: Value = serde_json::from_str(r["data"].as_str().unwrap_or("{}")).unwrap_or(Value::Null);
                d["_session"] = r["session_id"].clone();
                d["_subject"] = r["subject"].clone();
                d
            })
            .collect()
    }

    pub fn meta(&self, key: &str) -> Option<String> {
        self.rows(&format!("SELECT value FROM meta WHERE key = '{key}'"))
            .first()
            .and_then(|r| r["value"].as_str().map(str::to_string))
    }

    /// The commits loom has yet to judge in any clone, late (`claims.unjudged.<common dir>`): each entry's kind.
    pub fn unjudged_kinds(&self) -> Vec<String> {
        let mut kinds = Vec::new();
        for r in self.rows("SELECT value FROM meta WHERE key LIKE 'claims.unjudged.%'") {
            let v: Value = serde_json::from_str(r["value"].as_str().unwrap_or("[]")).unwrap_or(Value::Null);
            for e in v.as_array().cloned().unwrap_or_default() {
                kinds.push(e["kind"].as_str().unwrap_or_default().to_string());
            }
        }
        kinds
    }

    /// How many times a commit was found only by reachability (`claims.fallback`, counted for M9).
    pub fn fallbacks(&self) -> u64 {
        self.meta("claims.fallback").and_then(|v| v.trim().parse().ok()).unwrap_or(0)
    }

    /// The open watches loom keeps of commands in flight (`claims.watch.*`).
    pub fn watches(&self) -> Vec<String> {
        self.rows("SELECT key FROM meta WHERE key LIKE 'claims.watch.%'")
            .iter()
            .filter_map(|r| r["key"].as_str().map(str::to_string))
            .collect()
    }

    /// s2 reserves line 3 of the file in its own worktree on `branch`, through its edit hooks: the rival.
    pub fn rival_on_line3(&self, branch: &str) -> std::path::PathBuf {
        let two = self.repo.branch(branch, "main");
        assert_eq!(self.write_at(&self.now(), "s2", &two, "theirs", &id()), None);
        two
    }
}

/// Rewrites line `n` of the bench's file in `dir` behind loom's back, as `sed` or a formatter would.
pub fn sed(dir: &Path, n: usize, text: &str) {
    std::fs::write(dir.join(FILE), super::repo::with_line(dir, n, text)).unwrap();
}
