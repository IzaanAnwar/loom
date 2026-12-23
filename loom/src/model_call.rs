//! Asks a runtime's own small model one question without a session: Claude Code's Haiku with `claude -p`, Codex's
//! [`CODEX_MODEL`] with `codex exec`. No tools (Codex keeps only a read-only sandbox), no MCP servers, no saved
//! session, loom's hooks off, and a hard time limit that ends the whole process group.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

/// How long a call may take.
pub const TIMEOUT: Duration = Duration::from_secs(90);

/// Codex's small model for easy tasks.
pub const CODEX_MODEL: &str = "gpt-6-luna";

/// Codex features that act or reach out: a description needs none of them.
const CODEX_OFF: &[&str] =
    &["shell_tool", "unified_exec", "apps", "plugins", "hooks", "browser_use", "computer_use", "image_generation"];

/// Which runtime answers, and the account folder it runs under (`None`: its default).
#[derive(Clone, Debug, PartialEq)]
pub enum Model {
    Claude { config_dir: Option<PathBuf> },
    Codex { home: Option<PathBuf> },
}

impl Model {
    /// The program and its arguments; `out` is where Codex writes its last message.
    pub fn command(&self, out: &Path) -> Command {
        let mut c = match self {
            Model::Claude { config_dir } => {
                let mut c = Command::new("claude");
                c.args([
                    "-p",
                    "--model",
                    "haiku",
                    "--tools",
                    "",
                    "--mcp-config",
                    r#"{"mcpServers":{}}"#,
                    "--strict-mcp-config",
                ]);
                c.arg("--no-session-persistence");
                c.env_remove("CLAUDE_CONFIG_DIR");
                if let Some(dir) = config_dir {
                    c.env("CLAUDE_CONFIG_DIR", dir);
                }
                c
            }
            Model::Codex { home } => {
                let mut c = Command::new("codex");
                c.args(["exec", "--ephemeral", "--skip-git-repo-check", "--ignore-user-config", "--ignore-rules"]);
                c.args(["-m", CODEX_MODEL, "--sandbox", "read-only", "-c", "model_reasoning_effort=\"low\""]);
                for feature in CODEX_OFF {
                    c.args(["--disable", feature]);
                }
                c.arg("-o");
                c.arg(out).arg("-");
                c.env_remove("CODEX_HOME");
                if let Some(dir) = home {
                    c.env("CODEX_HOME", dir);
                }
                c
            }
        };
        c.current_dir(std::env::temp_dir()).env("LOOM_HOOKS", "off").env_remove("LOOM_SESSION");
        c
    }
}

/// Asks `model` the question `prompt`, given on stdin; returns its answer.
pub fn ask(model: &Model, prompt: &str) -> Result<String> {
    ask_within(model, prompt, TIMEOUT)
}

pub fn ask_within(model: &Model, prompt: &str, limit: Duration) -> Result<String> {
    let out = answer_file()?;
    let answer = run(model.command(&out), prompt, limit);
    let written = std::fs::read_to_string(&out).ok().filter(|w| !w.trim().is_empty());
    let _ = std::fs::remove_file(&out);
    match model {
        Model::Codex { .. } => answer.map(|printed| written.unwrap_or(printed)),
        Model::Claude { .. } => answer,
    }
}

/// Runs `cmd` with `prompt` on stdin and returns what it prints; past `limit` its whole process group is ended.
fn run(mut cmd: Command, prompt: &str, limit: Duration) -> Result<String> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd.spawn().map_err(|e| Error::usage(format!("can't run the model: {e}")))?;
    let mut stdin = child.stdin.take().expect("piped");
    let question = prompt.to_string();
    std::thread::spawn(move || stdin.write_all(question.as_bytes()));
    let mut stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        stdout.read_to_string(&mut s).map(|_| s)
    });
    let status = wait_or_kill(&mut child, limit)?;
    let printed = reader.join().ok().and_then(|r| r.ok()).unwrap_or_default();
    match status.success() {
        true => Ok(printed),
        false => Err(Error::usage(format!("the model call failed ({status})"))),
    }
}

/// Waits for `child`; past `limit` it ends its whole process group and reaps it.
fn wait_or_kill(child: &mut Child, limit: Duration) -> Result<std::process::ExitStatus> {
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if started.elapsed() > limit {
            kill_group(child);
            let _ = child.wait();
            return Err(Error::usage(format!("the model gave no answer in {}s", limit.as_secs())));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
fn kill_group(child: &mut Child) {
    // SAFETY: `kill` with a negative pid signals the group `process_group(0)` made for this child.
    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
}

#[cfg(not(unix))]
fn kill_group(child: &mut Child) {
    let _ = child.kill();
}

/// A new, empty answer file under an unguessable name that only this user can read.
fn answer_file() -> Result<PathBuf> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| Error::usage(format!("can't name the answer file: {e}")))?;
    let name: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let path = std::env::temp_dir().join(format!("loom-answer-{name}.txt"));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model that hangs, never reads its prompt and leaves a child behind is ended whole within the limit.
    #[test]
    fn a_hung_model_and_its_children_end_at_the_limit() {
        let pid_file = answer_file().unwrap();
        let mut cmd = Command::new("sh");
        cmd.args(["-c", &format!("sleep 30 & echo $! > {}; wait", pid_file.display())]);
        let started = Instant::now();
        let big = "x".repeat(1 << 20);
        assert!(run(cmd, &big, Duration::from_secs(1)).is_err());
        assert!(started.elapsed() < Duration::from_secs(10), "the prompt write never blocks the limit");
        let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
        let _ = std::fs::remove_file(&pid_file);
        let gone = (0..40).any(|_| {
            // SAFETY: signal 0 only asks whether the process exists.
            let alive = unsafe { libc::kill(pid, 0) } == 0;
            std::thread::sleep(Duration::from_millis(50));
            !alive
        });
        assert!(gone, "the model's child was left running");
    }

    /// Each answer file is new, private to this user and named unpredictably.
    #[cfg(unix)]
    #[test]
    fn answer_files_are_private_and_unguessable() {
        use std::os::unix::fs::PermissionsExt;
        let (a, b) = (answer_file().unwrap(), answer_file().unwrap());
        let mode = std::fs::metadata(&a).unwrap().permissions().mode() & 0o777;
        let _ = (std::fs::remove_file(&a), std::fs::remove_file(&b));
        assert_eq!(mode, 0o600);
        assert_ne!(a, b);
        let name = a.file_name().unwrap().to_string_lossy().to_string();
        let random = name.strip_prefix("loom-answer-").and_then(|n| n.strip_suffix(".txt")).unwrap_or_default();
        assert!(random.len() == 32 && random.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
    }
}
