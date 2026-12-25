//! Asks Claude Code's Haiku one question without a session (`claude -p`): no tools, no MCP servers, no saved
//! session, loom's hooks off, and a hard time limit that ends the whole process group. Codex has no such call yet:
//! no switch is proven to leave a Codex call with no tools.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::error::{Error, Result};

/// How long a call may take.
pub const TIMEOUT: Duration = Duration::from_secs(90);

/// Which runtime answers, and the account folder it runs under (`None`: its default).
#[derive(Clone, Debug, PartialEq)]
pub enum Model {
    Claude { config_dir: Option<PathBuf> },
}

impl Model {
    /// The program and its arguments.
    fn command(&self) -> Command {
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
        };
        c.current_dir(std::env::temp_dir()).env("LOOM_HOOKS", "off").env_remove("LOOM_SESSION");
        c
    }
}

/// Model calls this process made: a replay asserts none came from what it replayed.
static CALLS: AtomicU64 = AtomicU64::new(0);

pub fn calls() -> u64 {
    CALLS.load(Ordering::SeqCst)
}

/// Asks `model` the question `prompt`, given on stdin; returns its answer. Only a holder of the permit calls it,
/// and only `sessions` can make one, so no other code path spends a model call.
pub fn ask(permit: &crate::sessions::ModelPermit, model: &Model, prompt: &str) -> Result<String> {
    ask_within(permit, model, prompt, TIMEOUT)
}

pub fn ask_within(_: &crate::sessions::ModelPermit, model: &Model, prompt: &str, limit: Duration) -> Result<String> {
    CALLS.fetch_add(1, Ordering::SeqCst);
    run(model.command(), prompt, limit)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A model that hangs, never reads its prompt and leaves a child behind is ended whole within the limit.
    #[cfg(unix)]
    #[test]
    fn a_hung_model_and_its_children_end_at_the_limit() {
        let pid_file = std::env::temp_dir().join(format!("loom-model-call-{}.pid", std::process::id()));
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
}
