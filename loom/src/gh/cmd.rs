//! Every external CLI loom syncs through (`gh`, Jira's `acli`) runs through `run_with`: no prompt, no terminal, a
//! deadline after which it is killed, and a sign-in problem reported as one. A hung TCP read once held the whole sync
//! loop for 33 minutes (CER-284).

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::store::Reader;

/// The runtime setting with the deadline of one `gh` call.
pub const TIMEOUT_KEY: &str = "sync.gh_timeout";
const POLL: Duration = Duration::from_millis(20);

/// One external CLI: its program, the environment that keeps it from prompting, the stderr phrases that mean it is
/// signed out, and how a person signs it back in.
pub struct Tool {
    pub program: &'static str,
    pub env: &'static [(&'static str, &'static str)],
    pub auth_hints: &'static [&'static str],
    /// What refused the sign-in and how to fix it, for the failure text.
    pub service: &'static str,
    pub sign_in: &'static str,
}

pub const GH: Tool = Tool {
    program: "gh",
    env: &[
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("GH_SPINNER_DISABLED", "1"),
        ("NO_COLOR", "1"),
    ],
    auth_hints: &[
        "gh auth login",
        "http 401",
        "bad credentials",
        "requires authentication",
        "not logged in",
        "token is invalid",
    ],
    service: "GitHub",
    sign_in: "Run `gh auth status`, then `gh auth login` if it says so",
};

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
        self.text_for(&GH, what)
    }

    pub fn text_for(&self, tool: &Tool, what: &str) -> String {
        let p = tool.program;
        match self {
            Failure::Timeout(d) => format!("{what}: {p} gave no answer within {}s and was stopped", d.as_secs()),
            Failure::Auth(e) => format!("{what}: {} refused {p}'s sign-in ({e}). {}", tool.service, tool.sign_in),
            Failure::Exit(e) => format!("{what} failed: {e}"),
            Failure::Spawn(e) => format!("cannot run {p}: {e}"),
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
    run_with(&GH, args, stdin, deadline)
}

/// `run` against one GitHub host (`GH_HOST`): `github.com`, or a GitHub Enterprise Server host `gh` is signed in to.
pub fn run_on(host: &str, args: &[&str], stdin: Option<&[u8]>, deadline: Duration) -> Result<Output, Failure> {
    run_env(&GH, &[("GH_HOST", host)], args, stdin, deadline)
}

/// `run` for any `Tool`.
pub fn run_with(tool: &Tool, args: &[&str], stdin: Option<&[u8]>, deadline: Duration) -> Result<Output, Failure> {
    run_env(tool, &[], args, stdin, deadline)
}

fn run_env(
    tool: &Tool,
    extra: &[(&str, &str)],
    args: &[&str],
    stdin: Option<&[u8]>,
    deadline: Duration,
) -> Result<Output, Failure> {
    let mut child = Command::new(tool.program)
        .args(args)
        .envs(tool.env.iter().copied())
        .envs(extra.iter().copied())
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
    if !status.success() && is_auth(tool, &stderr) {
        return Err(Failure::Auth(first_line(&stderr)));
    }
    if !status.success() && stdout.is_empty() {
        return Err(Failure::Exit(if stderr.is_empty() { status.to_string() } else { stderr }));
    }
    Ok(Output { stdout, stderr, success: status.success() })
}

fn is_auth(tool: &Tool, stderr: &str) -> bool {
    let e = stderr.to_ascii_lowercase();
    tool.auth_hints.iter().any(|p| e.contains(p))
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(s).chars().take(200).collect()
}

/// `gh api graphql` with `query` on `host`: its JSON body, or why there is none.
pub fn graphql_on(host: &str, query: &str, deadline: Duration) -> Result<Vec<u8>, String> {
    let q = format!("query={query}");
    match run_on(host, &["api", "graphql", "-f", &q], None, deadline) {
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
        assert!(is_auth(&GH, "To get started with GitHub CLI, please run:  gh auth login"));
        assert!(is_auth(&GH, "gh: Bad credentials (HTTP 401)"));
        assert!(!is_auth(&GH, "gh: HTTP 502"));
        let t = Failure::Auth("HTTP 401".into()).text("gh api graphql");
        assert!(t.contains("`gh auth status`") && t.contains("`gh auth login`"), "{t}");
        assert!(Failure::Timeout(Duration::from_secs(60)).text("x").contains("within 60s"));
    }

    /// CER-783 review S2: a call for one host names it to the tool (`GH_HOST` for `gh`).
    #[cfg(unix)]
    #[test]
    fn a_host_call_names_its_host() {
        let sh = Tool { program: "sh", ..GH };
        let out = run_env(&sh, &[("GH_HOST", "github.acme.example")], &["-c", "printf %s \"$GH_HOST\""], None, Duration::from_secs(10))
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "github.acme.example");
    }
}

/// How long one local `git` read may take before it is killed: a clone on a stalled network disk or a huge
/// repack must never hold a board read (CER-316 review S5).
pub const GIT_DEADLINE: Duration = Duration::from_secs(20);

/// `git -C <dir> <args>`, with no prompt, killed once `deadline` passes (an error naming the timeout).
pub fn git(dir: &std::path::Path, args: &[&str], deadline: Duration) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0");
    // CER-660: under the sync's write lock a partial clone must not fetch missing objects on demand either (an older
    // git ignores GIT_NO_LAZY_FETCH; an empty protocol allow list stops every transport).
    if !super::heads::network_allowed() {
        cmd.env("GIT_NO_LAZY_FETCH", "1").env("GIT_ALLOW_PROTOCOL", "");
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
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
        match child.try_wait()? {
            Some(s) => break s,
            None if started.elapsed() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("git {} took over {}s", args.join(" "), deadline.as_secs()),
                ));
            }
            None => thread::sleep(GIT_POLL),
        }
    };
    Ok(std::process::Output { status, stdout: out.join().unwrap_or_default(), stderr: err.join().unwrap_or_default() })
}

const GIT_POLL: Duration = Duration::from_millis(5);

#[cfg(test)]
mod git_tests {
    use super::*;

    #[test]
    fn a_git_read_past_its_deadline_is_killed() {
        let dir = std::env::temp_dir();
        let t = Instant::now();
        let slow = git(&dir, &["-c", "alias.slow=!sleep 5", "slow"], Duration::from_millis(200));
        assert_eq!(slow.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
        assert!(git(&dir, &["--version"], GIT_DEADLINE).unwrap().status.success());
    }
}
