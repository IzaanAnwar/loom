//! A made-up machine for the skill audit (CER-851): a home folder with Claude Code and Codex skills, a plugin,
//! transcripts and Codex sessions, whose answers are known. Every name, prompt and id here is invented.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// A secret that must never reach the report, in the shape the mask knows.
pub const SECRET_PROMPT: &str = "use the alpha-review skill, then gh auth login --with-token ghp_abc123XYZ";

pub struct World {
    pub home: PathBuf,
}

const ALPHA: &str =
    "Review a pull request with a second model and fix findings until clean. Use when the user says alpha review.";
const BETA: &str = "Polish interface spacing, typography and color details on screens before release.";
const GAMMA: &str =
    "Design spring animation timing, easing curves, gesture motion and transitions for interface components.";
const DELTA: &str = "Tune spring animation timing, easing curves and transitions so interface motion feels responsive.";
const QUIET: &str = "Convert legacy mainframe COBOL copybooks into protobuf schemas.";
const EPSILON: &str = "Summarize release notes from merged pull requests.";
const EPSILON_BODY: &str = "Run `codex exec --json` for a draft.\n```bash\ngh pr list --state merged\n```\nKeep notes in /Users/ada/notes.md and ask ada@acme.test.\n";

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn skill(dir: &Path, name: &str, description: &str, body: &str) {
    write(&dir.join(name).join("SKILL.md"), &format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}"));
}

pub fn prompt(at: &str, cwd: &str, text: &str) -> Value {
    json!({"type": "user", "timestamp": at, "cwd": cwd, "origin": {"kind": "human"},
           "message": {"role": "user", "content": text}})
}

pub fn tool(at: &str, name: &str, input: Value) -> Value {
    json!({"type": "assistant", "timestamp": at,
           "message": {"role": "assistant", "content": [{"type": "tool_use", "id": "t", "name": name, "input": input}]}})
}

pub fn invoke(at: &str, skill: &str) -> Value {
    tool(at, "Skill", json!({"skill": skill}))
}

fn lines(path: &Path, rows: &[Value]) {
    let text: Vec<String> = rows.iter().map(Value::to_string).collect();
    write(path, &(text.join("\n") + "\n"));
}

impl World {
    pub fn new(dir: &Path) -> World {
        let home = dir.join("home");
        let w = World { home };
        w.skills();
        w.claude_sessions();
        w.codex_sessions();
        w
    }

    pub fn claude_dir(&self) -> PathBuf {
        self.home.join(".claude")
    }

    pub fn second_account(&self) -> PathBuf {
        self.home.join(".claude-second")
    }

    pub fn codex_dir(&self) -> PathBuf {
        self.home.join(".codex")
    }

    pub fn project(&self) -> String {
        self.home.join("work/acme-app").display().to_string()
    }

    fn skills(&self) {
        let user = self.claude_dir().join("skills");
        skill(&user, "alpha-review", ALPHA, "Steps.\n");
        skill(&user, "beta-polish", BETA, "Steps.\n");
        skill(&user, "gamma-motion", GAMMA, "Steps.\n");
        skill(&user, "delta-motion", DELTA, "Steps.\n");
        skill(&user, "quiet-tool", QUIET, "Steps.\n");
        skill(&user, "epsilon-ship", EPSILON, EPSILON_BODY);
        let plugin = self.home.join("plugin-cache/acme/1.0.0");
        write(&plugin.join(".claude-plugin/plugin.json"), r#"{"name": "acme", "author": {"name": "Acme Tools"}}"#);
        write(&plugin.join("LICENSE"), "MIT License\n\nCopyright (c) Acme Tools\n");
        skill(&plugin.join("skills"), "beta-polish", "Plugin copy: polish button states.", "Steps.\n");
        let installs = json!({"version": 2, "plugins": {"acme@acme-market": [{"installPath": plugin}]}});
        write(&self.claude_dir().join("plugins/installed_plugins.json"), &installs.to_string());
        skill(
            &self.home.join("work/acme-app/.claude/skills"),
            "zeta-local",
            "Seed the local fixtures database.",
            "x\n",
        );
        // A second Claude account with its own copy of one skill, and no transcripts.
        std::fs::create_dir_all(self.second_account().join("projects")).unwrap();
        skill(&self.second_account().join("skills"), "quiet-tool", QUIET, "Steps.\n");
    }

    fn claude_sessions(&self) {
        let p = self.project();
        let dir = self.claude_dir().join("projects/-work-acme-app");
        lines(
            &dir.join("sess-a.jsonl"),
            &[
                prompt("2026-11-02T09:00:00Z", &p, SECRET_PROMPT),
                prompt("2026-11-02T09:05:00Z", &p, "polish the settings screen"),
                invoke("2026-11-02T09:05:10Z", "beta-polish"),
                prompt("2026-11-02T09:10:00Z", &p, "no, that's wrong, the spacing is worse"),
                invoke("2026-11-02T09:10:10Z", "beta-polish"),
                tool("2026-11-02T09:14:00Z", "Bash", json!({"command": "git reset --hard HEAD~1"})),
                prompt("2026-11-02T09:15:00Z", &p, "stop, you broke the header"),
                prompt("2026-11-02T09:20:00Z", &p, "ok thanks"),
            ],
        );
        lines(
            &dir.join("sess-b.jsonl"),
            &[
                prompt("2026-11-04T09:00:00Z", &p, "polish the billing page"),
                invoke("2026-11-04T09:00:10Z", "beta-polish"),
                prompt("2026-11-04T09:05:00Z", &p, "wrong, revert that"),
                prompt("2026-11-04T09:10:00Z", &p, "now write the release notes"),
                invoke("2026-11-04T09:10:10Z", "epsilon-ship"),
                prompt("2026-11-04T09:15:00Z", &p, "great"),
            ],
        );
        for (n, s) in ["sess-c", "sess-d"].iter().enumerate() {
            let day = format!("2026-11-0{}", 5 + n);
            lines(
                &dir.join(format!("{s}.jsonl")),
                &[
                    prompt(&format!("{day}T09:00:00Z"), &p, "release notes please"),
                    invoke(&format!("{day}T09:00:10Z"), "epsilon-ship"),
                    invoke(&format!("{day}T09:01:10Z"), "epsilon-ship"),
                    prompt(&format!("{day}T09:05:00Z"), &p, "thanks"),
                ],
            );
        }
        lines(
            &dir.join("sess-f.jsonl"),
            &[
                prompt("2026-11-07T09:00:00Z", &p, "use gamma-motion for the sheet"),
                invoke("2026-11-07T09:00:10Z", "gamma-motion"),
                prompt("2026-11-07T09:05:00Z", &p, "looks good"),
            ],
        );
        lines(
            &dir.join("sess-f/subagents/agent-one.jsonl"),
            &[invoke("2026-11-07T09:01:00Z", "delta-motion"), prompt("2026-11-07T09:02:00Z", &p, "not the owner")],
        );
    }

    fn codex_sessions(&self) {
        let p = self.project();
        let meta = |id: &str, source: &str| {
            json!({"type": "session_meta", "timestamp": "2026-11-08T09:00:00Z",
                   "payload": {"id": id, "session_id": id, "cwd": p, "source": source}})
        };
        let user = |at: &str, text: &str| {
            json!({"type": "response_item", "timestamp": at,
                   "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": text}]}})
        };
        let read = r#"{"cmd":"sed -n 1,200p ~/.claude/skills/gamma-motion/SKILL.md"}"#;
        let sessions = self.codex_dir().join("sessions/2026/11/08");
        lines(
            &sessions.join("rollout-interactive.jsonl"),
            &[
                meta("codex-one", "cli"),
                user("2026-11-08T09:00:01Z", "tune the drawer motion"),
                json!({"type": "response_item", "timestamp": "2026-11-08T09:00:05Z",
                       "payload": {"type": "function_call", "name": "exec_command", "arguments": read}}),
                user("2026-11-08T09:05:00Z", "# AGENTS.md instructions for the repo"),
            ],
        );
        lines(
            &sessions.join("rollout-exec.jsonl"),
            &[meta("codex-exec", "exec"), user("2026-11-08T10:00:00Z", "use the alpha-review skill")],
        );
    }
}
