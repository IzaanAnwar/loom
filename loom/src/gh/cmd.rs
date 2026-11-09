//! Every `gh` loom runs goes through `run`: no prompt, no terminal, a deadline after which it is killed, and a
//! sign-in problem reported as one. A hung TCP read once held the whole sync loop for 33 minutes (CER-284).

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::store::Reader;

/// The runtime setting with the deadline of one `gh` call.
pub const TIMEOUT_KEY: &str = "sync.gh_timeout";
const POLL: Duration = Duration::from_millis(20);

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// Killed at the deadline.
    Timeout(Duration),
    /// Not signed in, or the token was refused.
    Auth(String),
    /// Any other non-zero exit, with stderr.
    Exit(String),
    /// gh couldn't be started.
    Spawn(String),
}

impl Failure {
    pub fn text(&self, what: &str) -> String {
        match self {
            Failure::Timeout(d) => format!("{what}: gh gave no answer within {}s and was stopped", d.as_secs()),
            Failure::Auth(e) => format!(
                "{what}: GitHub refused gh's sign-in ({e}). Run `gh auth status`, then `gh auth login` if it says so"
            ),
            Failure::Exit(e) => format!("{what} failed: {e}"),
            Failure::Spawn(e) => format!("cannot run gh: {e}"),
        }
    }
}

pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub success: bool,
}

/// The deadline in force for one `gh` call.
pub fn timeout(r: &dyn Reader, cfg: &Config) -> Duration {
    crate::domain::ops::settings::duration(r, cfg, TIMEOUT_KEY).unwrap_or(Duration::from_secs(60))
}

/// `gh <args>` with `stdin` (or none), killed once `deadline` passes. A GraphQL error exits non-zero with its
/// JSON on stdout, so a failed exit with stdout is returned for the caller to read; only a sign-in problem, a
/// timeout or an exit with nothing on stdout is a `Failure`.
pub fn run(args: &[&str], stdin: Option<&[u8]>, deadline: Duration) -> Result<Output, Failure> {
    let mut child = Command::new("gh")
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_SPINNER_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Failure::Spawn(e.to_string()))?;
    if let (Some(body), Some(mut pipe)) = (stdin, child.stdin.take()) {
        let body = body.to_vec();
        thread::spawn(move || pipe.write_all(&body));
    }
    let drain = |p: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Failure::Timeout(deadline));
            }
            Ok(None) => thread::sleep(POLL),
            Err(e) => return Err(Failure::Spawn(e.to_string())),
        }
    };
    let stdout = out.join().unwrap_or_default();
    let stderr = String::from_utf8_lossy(&err.join().unwrap_or_default()).trim().to_string();
    if !status.success() && is_auth(&stderr) {
        return Err(Failure::Auth(first_line(&stderr)));
    }
    if !status.success() && stdout.is_empty() {
        return Err(Failure::Exit(if stderr.is_empty() { status.to_string() } else { stderr }));
    }
    Ok(Output { stdout, stderr, success: status.success() })
}

fn is_auth(stderr: &str) -> bool {
    let e = stderr.to_ascii_lowercase();
    ["gh auth login", "http 401", "bad credentials", "requires authentication", "not logged in", "token is invalid"]
        .iter()
        .any(|p| e.contains(p))
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(s).chars().take(200).collect()
}

/// `gh api graphql` with `query`: its JSON body, or why there is none.
pub fn graphql(query: &str, deadline: Duration) -> Result<Vec<u8>, String> {
    let q = format!("query={query}");
    match run(&["api", "graphql", "-f", &q], None, deadline) {
        Ok(o) if o.success || !o.stdout.is_empty() => Ok(o.stdout),
        Ok(o) => Err(format!("gh api graphql failed: {}", o.stderr)),
        Err(f) => Err(f.text("gh api graphql")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_problems_read_as_such() {
        assert!(is_auth("To get started with GitHub CLI, please run:  gh auth login"));
        assert!(is_auth("gh: Bad credentials (HTTP 401)"));
        assert!(!is_auth("gh: HTTP 502"));
        let t = Failure::Auth("HTTP 401".into()).text("gh api graphql");
        assert!(t.contains("`gh auth status`") && t.contains("`gh auth login`"), "{t}");
        assert!(Failure::Timeout(Duration::from_secs(60)).text("x").contains("within 60s"));
    }
}
