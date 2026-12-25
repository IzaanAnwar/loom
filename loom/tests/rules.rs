//! LOOM-314 proofs through the real binary: a repo's rules go into an agent's context on its first edit in the repo
//! after a start or a compaction, never on a timer, cut to `rules.reinject_chars`; edits and commits get advice once
//! per repo area per window; a builder's report is not checked for a rules section.

mod common;

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use common::{T0, stand_in, temp_dir};
const TEST_CONFIG: &str = include_str!("../fixtures/test-loom.toml");
const SID: &str = "s-rules-0001";

const AGENTS_MD: &str = "# acme-api\n\n## How we work\n\nEvery change goes through these steps.\n\n1. **Write down the \
goal.** One paragraph.\n2. **Tests first.** Before the code.\n\n## Security\n\nTokens never reach logs in \
`internal/auth/`.\n\n## Pull requests and commits\n\nOne commit per item, no AI trailers.\n";
const REVIEW_MD: &str = "## Money\n\n- `internal/billing/**`: every amount change needs a CAP review.\n";
const DESIGN_MD: &str = "# Design\n\n## Colors\n\nCalm and flat.\n\n## Motion\n\nNone.\n";

struct Bin {
    dir: PathBuf,
    repo: PathBuf,
}

impl Drop for Bin {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Bin {
    fn new(name: &str) -> Bin {
        let dir = temp_dir(name);
        let cfg = TEST_CONFIG.replace("ancestors = [\"claude\"]", "ancestors = [\"loom-test-claude\"]");
        std::fs::write(dir.join("loom.toml"), cfg).unwrap();
        drop(loom::store::Db::open(&dir.join("data/loom.db")).unwrap());
        let repo = dir.join("acme-api");
        for d in [".git", ".agents/skills/golang-testing", ".claude/skills/secure-code-guardian", "internal/billing"] {
            std::fs::create_dir_all(repo.join(d)).unwrap();
        }
        for (f, text) in [("AGENTS.md", AGENTS_MD), ("REVIEW.md", REVIEW_MD), ("DESIGN.md", DESIGN_MD)] {
            std::fs::write(repo.join(f), text).unwrap();
        }
        Bin { dir, repo }
    }

    /// A second repo next to the first, `<name>` with its own AGENTS.md.
    fn repo2(&self, name: &str) -> PathBuf {
        let repo = self.dir.join(name);
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join("AGENTS.md"), format!("## How we work\n\n1. **{name} rule.** Only here.\n")).unwrap();
        repo
    }

    fn edit_at(&self, file: &std::path::Path) -> String {
        context(&self.hook(
            "pre-read",
            json!({"session_id": SID, "cwd": self.dir, "hook_event_name": "PreToolUse", "tool_name": "Edit",
                   "tool_use_id": "e", "tool_input": {"file_path": file}}),
        ))
    }

    fn cmd(&self, args: &[&str]) -> Command {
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
        stand_in::apply(&mut c, &self.dir);
        c
    }

    fn ok(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.cmd(&all).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
    }

    fn hook(&self, name: &str, input: Value) -> Value {
        let mut child = self.cmd(&["hook", name]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap() }
    }

    fn start(&self, source: &str) -> String {
        context(&self.hook(
            "session-start",
            json!({"session_id": SID, "cwd": self.dir, "source": source, "transcript_path": "/nope.jsonl"}),
        ))
    }

    fn edit(&self, agent: Option<&str>, file: &str) -> String {
        let mut input = json!({"session_id": SID, "cwd": self.dir, "hook_event_name": "PreToolUse",
                               "tool_name": "Edit", "tool_use_id": "e", "tool_input": {"file_path": self.repo.join(file)}});
        if let Some(a) = agent {
            input["agent_id"] = json!(a);
        }
        context(&self.hook("pre-read", input))
    }

    fn call(&self) -> String {
        context(&self.hook(
            "post-tool",
            json!({"session_id": SID, "hook_event_name": "PostToolUse", "tool_name": "Read", "tool_use_id": "r",
                   "tool_input": {"file_path": "/x"}, "tool_response": {}}),
        ))
    }

    fn set(&self, key: &str, value: &str) {
        self.ok(&["setting", "set", key, value]);
    }
}

fn context(v: &Value) -> String {
    v.pointer("/hookSpecificOutput/additionalContext").and_then(Value::as_str).unwrap_or_default().to_string()
}

#[test]
fn the_first_edit_in_a_repo_brings_its_rules_and_later_edits_only_new_areas() {
    let b = Bin::new("rules-first-edit");
    b.start("startup");
    let first = b.edit(None, "internal/billing/charge.go");
    assert!(first.contains("acme-api's rules are still in force"), "{first}");
    assert!(
        first.contains("AGENTS.md § How we work: Every change goes through these steps. | 1. Write down the goal.")
    );
    assert!(first.contains("REVIEW.md: - `internal/billing/**`: every amount change needs a CAP review."), "{first}");
    assert!(first.contains("DESIGN.md governs UI work (§ Colors, § Motion)"), "{first}");
    assert!(first.contains("golang-testing, secure-code-guardian"), "{first}");
    assert!(!first.contains("One paragraph"), "only the lead of each rule: {first}");
    assert_eq!(b.edit(None, "internal/billing/refund.go"), "", "the same area again: quiet");
    let ui = b.edit(None, "web/App.tsx");
    assert!(ui.contains("rules for web/App.tsx") && ui.contains("DESIGN.md for UI"), "{ui}");
    assert!(!ui.contains("still in force"), "the repo's rules went in already: {ui}");
    assert_eq!(b.edit(None, "docs/notes.txt"), "", "nothing in the repo is about this file");
    let outside = b.hook(
        "pre-read",
        json!({"session_id": SID, "tool_name": "Write", "tool_input": {"file_path": "/tmp/loom-no-repo/x.md"}}),
    );
    assert!(outside.is_null(), "a file in no repo: {outside}");
}

/// A compaction says nothing of the rules itself: the next edit in the repo brings them back, and no tool call does.
#[test]
fn the_rules_come_back_at_the_first_edit_after_a_compaction() {
    let b = Bin::new("rules-compact");
    b.start("startup");
    b.edit(None, "internal/billing/charge.go");
    assert!((0..5).all(|_| b.call().is_empty()), "a tool call repeats no rules");
    let after = b.start("compact");
    assert!(!after.contains("rules are still in force"), "{after}");
    let again = b.edit(None, "internal/billing/charge.go");
    assert!(again.contains("acme-api's rules are still in force"), "{again}");
    assert!(again.contains("1. Write down the goal."), "{again}");
}

/// An agent that edits only through the shell gets the rules at its first command that writes in the repo, and again
/// after a compaction if it goes on writing. A command that only reads brings none.
#[test]
fn a_shell_only_editor_gets_the_rules_once_per_window() {
    let b = Bin::new("rules-shell");
    b.start("startup");
    let run = |command: &str| {
        context(&b.hook(
            "pre-bash",
            json!({"session_id": SID, "cwd": b.repo, "hook_event_name": "PreToolUse", "tool_name": "Bash",
                   "tool_use_id": "sh", "tool_input": {"command": command}}),
        ))
    };
    let write = "cat > internal/billing/charge.go <<'EOF'\npackage billing\nEOF";
    assert_eq!(run("rg -n charge internal"), "");
    let first = run(write);
    assert!(first.contains("acme-api's rules are still in force") && first.contains("CAP review"), "{first}");
    assert_eq!(run("sed -i '' 's/a/b/' internal/billing/charge.go"), "", "once");
    b.start("compact");
    assert_eq!(run("cat internal/billing/charge.go"), "", "reading brings nothing back");
    assert!(run(write).contains("rules are still in force"), "back at the next write");
}

#[test]
fn the_rules_are_cut_to_the_cap() {
    let b = Bin::new("rules-cap");
    b.set("rules.reinject_chars", "200");
    b.start("startup");
    let packet = b.edit(None, "internal/billing/charge.go");
    let packet = packet[packet.find("loom: acme-api's rules").unwrap()..].split("\n\n").next().unwrap();
    assert!(packet.chars().count() <= 200 && packet.ends_with('…'), "{packet}");
}

#[test]
fn a_commit_names_the_rules_for_commits_once_per_window() {
    let b = Bin::new("rules-commit");
    b.start("startup");
    let commit = |c: &str| {
        context(&b.hook(
            "pre-bash",
            json!({"session_id": SID, "cwd": b.repo, "hook_event_name": "PreToolUse", "tool_name": "Bash",
                   "tool_use_id": format!("c-{c}"), "tool_input": {"command": format!("git commit -m {c}")}}),
        ))
    };
    let first = commit("one");
    assert!(
        first.contains("before this commit in acme-api") && first.contains("§ Pull requests and commits"),
        "{first}"
    );
    assert_eq!(commit("two"), "", "once per repo per window");
}

#[test]
fn a_builder_report_without_a_rules_section_tells_nobody() {
    let b = Bin::new("rules-report");
    b.start("startup");
    b.hook(
        "pre-agent",
        json!({"session_id": SID, "cwd": b.dir, "hook_event_name": "PreToolUse", "tool_name": "Agent",
               "tool_use_id": "t1", "tool_input": {"prompt": "Kind: builder\nBuild the refunds", "subagent_type": "general-purpose"}}),
    );
    b.hook(
        "subagent-start",
        json!({"session_id": SID, "agent_id": "a1", "agent_type": "general-purpose", "hook_event_name": "SubagentStart"}),
    );
    assert!(b.edit(Some("a1"), "internal/billing/charge.go").contains("still in force"), "a subagent's own window");
    b.hook(
        "subagent-stop",
        json!({"session_id": SID, "agent_id": "a1", "hook_event_name": "SubagentStop",
               "last_assistant_message": "Done: refunds built.\n\nOwner needed: None"}),
    );
    let prompt = json!({"session_id": SID, "hook_event_name": "UserPromptSubmit", "prompt": "status?"});
    let heard = context(&b.hook("context", prompt));
    assert!(!heard.contains("Rules followed") && !heard.contains("final report"), "{heard}");
}

#[test]
fn review_rules_prints_what_the_hooks_inject() {
    let b = Bin::new("rules-cli");
    let v = b.ok(&["review", "rules", b.repo.to_str().unwrap(), "--path", "internal/billing/x.go"]);
    assert_eq!(v["repo"], "acme-api");
    assert_eq!(v["files"], json!(["AGENTS.md", "REVIEW.md", "DESIGN.md"]));
    assert_eq!(v["skills"], json!(["golang-testing", "secure-code-guardian"]));
    assert!(v["packet"].as_str().unwrap().contains("CAP review"), "{v}");
}

#[test]
fn concurrent_edits_in_different_repos_all_keep_their_marks() {
    let b = Bin::new("rules-race");
    b.start("startup");
    let repos: Vec<PathBuf> = (0..8).map(|i| b.repo2(&format!("acme-r{i}"))).collect();
    let children: Vec<_> = repos
        .iter()
        .map(|r| {
            let input = json!({"session_id": SID, "cwd": b.dir, "hook_event_name": "PreToolUse", "tool_name": "Edit",
                               "tool_use_id": "e", "tool_input": {"file_path": r.join("src/a.ts")}});
            let mut c = b.cmd(&["hook", "pre-read"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(input.to_string().as_bytes()).unwrap();
            c
        })
        .collect();
    for c in children {
        c.wait_with_output().unwrap();
    }
    let again: Vec<String> = repos.iter().map(|r| b.edit_at(&r.join("src/b.ts"))).collect();
    assert!(again.iter().all(String::is_empty), "every first edit was recorded: {again:?}");
}
