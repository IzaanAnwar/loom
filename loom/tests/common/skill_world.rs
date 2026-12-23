//! A made-up machine for the skill audit (LOOM-851): a home folder with Claude Code and Codex skills, a plugin,
//! transcripts and Codex sessions, whose answers are known. Every name, prompt and id here is invented.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

/// A secret that must never reach the report, in the shape the mask knows.
pub const SECRET_PROMPT: &str = "use the alpha-review skill, then gh auth login --with-token ghp_abc123XYZ";
/// A token where a skill's name or a project's folder name should be.
pub const TOKEN: &str = "ghp_0123456789abcdefghijABCDEFGHIJ012345";
/// An ordinary password, which no masking recognises, in a prompt and as a skill's name.
pub const PASSWORD: &str = "orchidgarden";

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
const OMEGA: &str = "---\nname: omega-old\ndescription: Draft weekly status digests from merged work.\n---\n\nSteps.\n";
const RENAMED: &str =
    "---\nname: renamed-tool\ndescription: Rename symbols across a repository safely.\n---\n\nSteps.\n";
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
    let id = format!("toolu-{at}-{name}");
    json!({"type": "assistant", "timestamp": at,
           "message": {"role": "assistant", "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}})
}

fn result(at: &str, call: &Value, error: bool) -> Value {
    let id = &call["message"]["content"][0]["id"];
    json!({"type": "user", "timestamp": at,
           "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "is_error": error,
                                                    "content": if error { "Unknown skill" } else { "Launching skill" }}]}})
}

/// A Skill call and its successful result: the skill came in.
pub fn invoke(at: &str, skill: &str) -> Value {
    let call = tool(at, "Skill", json!({"skill": skill}));
    json!([call.clone(), result(at, &call, false)])
}

/// A Skill call that failed: nothing came in.
pub fn invoke_failed(at: &str, skill: &str) -> Value {
    let call = tool(at, "Skill", json!({"skill": skill}));
    json!([call.clone(), result(at, &call, true)])
}

/// The tool-use id `invoke` gives the Skill call at `at`.
pub fn call_id(at: &str) -> String {
    format!("toolu-{at}-Skill")
}

/// One JSON line per row; a row that is an array is several lines.
fn lines(path: &Path, rows: &[Value]) {
    let flat = rows.iter().flat_map(|r| r.as_array().cloned().unwrap_or_else(|| vec![r.clone()]));
    let text: Vec<String> = flat.map(|v| v.to_string()).collect();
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
        self.project_dir().display().to_string()
    }

    /// The owner's one configured project.
    pub fn project_dir(&self) -> PathBuf {
        self.home.join("work/acme-app")
    }

    /// A folder outside the home, which a session's log names as its cwd through `..`.
    pub fn outside(&self) -> PathBuf {
        self.home.parent().unwrap().join("outside")
    }

    /// Where `omega-old` sits since an archive moved it, and where it was before.
    pub fn omega_old(&self) -> (PathBuf, PathBuf) {
        let account = self.claude_dir();
        (account.join("skills/omega-old"), account.join("skills-archive/omega-old/skills/omega-old"))
    }

    /// The folder a skill named `renamed-tool` was in until an archive moved it; it was installed again since.
    pub fn renamed_folder(&self) -> (PathBuf, PathBuf) {
        let account = self.claude_dir();
        (account.join("skills/rt-folder"), account.join("skills-archive/rt-folder/skills/rt-folder"))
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
        // Archived through loom (the test records the moves): omega-old, and renamed-tool, installed again elsewhere.
        write(&self.omega_old().1.join("SKILL.md"), OMEGA);
        write(&self.renamed_folder().1.join("SKILL.md"), RENAMED);
        write(&user.join("renamed-tool-v2/SKILL.md"), RENAMED);
        // Skills where no configured folder is: a log naming the folder must not make the audit read them.
        skill(&self.outside().join(".claude/skills"), "leak", "Never to be read.", "x\n");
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
                prompt("2026-11-07T09:00:00Z", &p, "use the gamma-motion skill for the sheet"),
                invoke("2026-11-07T09:00:10Z", "gamma-motion"),
                prompt("2026-11-07T09:05:00Z", &p, "looks good"),
            ],
        );
        lines(
            &dir.join("sess-f/subagents/agent-one.jsonl"),
            &[invoke("2026-11-07T09:01:00Z", "delta-motion"), prompt("2026-11-07T09:02:00Z", &p, "not the owner")],
        );
        // A failed call brings nothing in; a token where a skill's name and a project's folder should be is withheld.
        let odd = self.home.join("work").join(TOKEN).display().to_string();
        lines(
            &dir.join("sess-h.jsonl"),
            &[
                prompt("2026-11-07T10:00:00Z", &odd, "check the build"),
                invoke_failed("2026-11-07T10:00:10Z", "quiet-tool"),
                invoke("2026-11-07T10:00:20Z", TOKEN),
            ],
        );
        // An ask with a password in it, a password as a skill's name, and a cwd that climbs out of the home.
        let climbing = self.home.join("work/../../outside").display().to_string();
        lines(
            &dir.join("sess-i.jsonl"),
            &[
                prompt(
                    "2026-11-07T11:00:00Z",
                    &climbing,
                    &format!("use the epsilon-ship skill. The password is {PASSWORD}"),
                ),
                invoke("2026-11-07T11:00:10Z", PASSWORD),
            ],
        );
    }

    /// A transcript folder that is a link to somewhere else: never read.
    pub fn linked_transcripts(&self) {
        let elsewhere = self.outside().join("transcripts");
        lines(
            &elsewhere.join("sess-link.jsonl"),
            &[prompt("2026-11-07T12:00:00Z", &self.project(), "go"), invoke("2026-11-07T12:00:10Z", "quiet-tool")],
        );
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, self.claude_dir().join("projects/-linked")).unwrap();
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
        let call = |at: &str, id: &str, cmd: &str| {
            json!({"type": "response_item", "timestamp": at,
                   "payload": {"type": "function_call", "name": "exec_command", "call_id": id,
                               "arguments": json!({"cmd": cmd}).to_string()}})
        };
        let output = |at: &str, id: &str, printed: &str| {
            json!({"type": "response_item", "timestamp": at,
                   "payload": {"type": "function_call_output", "call_id": id,
                               "output": format!("Exit code: 0\nOutput:\n{printed}")}})
        };
        let gamma = format!("---\nname: gamma-motion\ndescription: {GAMMA}\n---\n");
        let sessions = self.codex_dir().join("sessions/2026/11/08");
        lines(
            &sessions.join("rollout-interactive.jsonl"),
            &[
                meta("codex-one", "cli"),
                user("2026-11-08T09:00:01Z", "tune the drawer motion"),
                call("2026-11-08T09:00:05Z", "c1", "sed -n 1,200p ~/.claude/skills/gamma-motion/SKILL.md"),
                output("2026-11-08T09:00:06Z", "c1", &gamma),
                // Naming a skill's file is not reading it, and a read whose output was thrown away brought nothing.
                call("2026-11-08T09:00:07Z", "c2", "rm ~/.claude/skills/alpha-review/SKILL.md"),
                output("2026-11-08T09:00:08Z", "c2", ""),
                call("2026-11-08T09:00:09Z", "c4", "cat ~/.claude/skills/delta-motion/SKILL.md > /dev/null"),
                output("2026-11-08T09:00:10Z", "c4", ""),
                // A skill archived since: its history stays its own.
                user("2026-11-08T09:01:00Z", "now use the omega-old skill"),
                call("2026-11-08T09:01:05Z", "c3", "cat ~/.claude/skills/omega-old/SKILL.md"),
                output("2026-11-08T09:01:06Z", "c3", OMEGA),
                // Read from its folder before an archive moved it; the same skill is installed elsewhere now.
                call("2026-11-08T09:02:05Z", "c5", "cat ~/.claude/skills/rt-folder/SKILL.md"),
                output("2026-11-08T09:02:06Z", "c5", RENAMED),
                user("2026-11-08T09:05:00Z", "# AGENTS.md instructions for the repo"),
            ],
        );
        lines(
            &sessions.join("rollout-exec.jsonl"),
            &[meta("codex-exec", "exec"), user("2026-11-08T10:00:00Z", "use the alpha-review skill")],
        );
    }
}
