//! Every external CLI loom syncs through (`gh`, Jira's `acli`) runs through `run_with`: no prompt, no terminal, a
//! deadline after which it is killed, and a sign-in problem reported as one. A hung TCP read once held the whole sync
//! loop for 33 minutes.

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

/// `run_on` with more environment, such as one account's `GH_TOKEN`.
pub fn run_on_env(
    host: &str,
    env: &[(&str, &str)],
    args: &[&str],
    stdin: Option<&[u8]>,
    deadline: Duration,
) -> Result<Output, Failure> {
    let mut extra = vec![("GH_HOST", host)];
    extra.extend_from_slice(env);
    run_env(&GH, &extra, args, stdin, deadline)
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
        Ok(o) => graphql_answer(o),
        Err(f) => Err(f.text("gh api graphql")),
    }
}

/// What an error names when GitHub gave up on a query as too slow (HTTP 502 or 504).
pub const GAVE_UP: &str = "GitHub gave up on the query";

/// What `gh api graphql` printed. On an HTTP error `gh` exits non-zero with GitHub's body on stdout: a GraphQL body
/// is the answer, for the caller to read its errors; a gateway error (502 or 504, or GitHub's HTML error page) is a
/// query GitHub gave up on.
pub fn graphql_answer(o: Output) -> Result<Vec<u8>, String> {
    if o.success {
        return Ok(o.stdout);
    }
    let body = String::from_utf8_lossy(&o.stdout);
    let gateway = ["HTTP 502", "HTTP 504"].into_iter().find(|s| o.stderr.contains(s));
    if let Some(status) = gateway.or_else(|| body.trim_start().starts_with('<').then_some("an HTML error page")) {
        return Err(format!("gh api graphql failed: {GAVE_UP} ({status})"));
    }
    if body.trim_start().starts_with('{') {
        return Ok(o.stdout);
    }
    Err(format!("gh api graphql failed: {}", o.stderr))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read behind git's own options is still a read the memo keeps, keyed on its options and environment too.
    #[test]
    fn a_read_behind_gits_options_is_memoized_by_all_it_ran_with() {
        let read = ["--no-replace-objects", "-c", "core.commitGraph=false", "rev-parse", "HEAD"];
        assert_eq!(command(&read), Some("rev-parse"));
        assert_eq!(command(&["-c", "rev-parse=x", "fetch"]), Some("fetch"));
        let dir = std::path::Path::new("/c");
        let plain = memo_key(dir, &read, &GitIo::default()).expect("a read");
        let io = GitIo { env: vec![("GIT_GRAFT_FILE", "/dev/null".into())], isolated: true, ..GitIo::default() };
        let hardened = memo_key(dir, &read, &io).expect("a read with an environment of its own");
        assert_ne!(plain, hardened, "a different environment is a different answer");
        assert!(memo_key(dir, &["fetch", "origin"], &io).is_none());
        assert!(memo_key(dir, &read, &GitIo { max_out: 10, ..GitIo::default() }).is_none());
    }

    #[test]
    fn gh_error_bodies_read_as_github_answered() {
        let out = |stdout: &str, stderr: &str| Output { stdout: stdout.into(), stderr: stderr.into(), success: false };
        let timeout = r#"{"data":null,"errors":[{"message":"Something went wrong while executing your query. This may be the result of a timeout."}]}"#;
        assert_eq!(graphql_answer(out(timeout, "gh: Something went wrong")).unwrap(), timeout.as_bytes());
        let e = graphql_answer(out("{\"message\":\"Server Error\"}", "gh: HTTP 502")).unwrap_err();
        assert!(e.contains(GAVE_UP) && e.contains("HTTP 502"), "{e}");
        let e = graphql_answer(out("<html><title>502 Bad Gateway</title></html>", "gh: exit 1")).unwrap_err();
        assert!(e.contains(GAVE_UP), "{e}");
        let pr_502 = r#"{"data":{"p0":{"pullRequest":{"number":502}}},"errors":[{"message":"x"}]}"#;
        assert!(graphql_answer(out(pr_502, "gh: x")).is_ok(), "a 502 in the data is not a gateway error");
        assert!(graphql_answer(out("", "gh: not logged in")).unwrap_err().contains("not logged in"));
        let ok = Output { stdout: b"{}".to_vec(), stderr: String::new(), success: true };
        assert!(graphql_answer(ok).is_ok());
    }

    #[test]
    fn sign_in_problems_read_as_such() {
        assert!(is_auth(&GH, "To get started with GitHub CLI, please run:  gh auth login"));
        assert!(is_auth(&GH, "gh: Bad credentials (HTTP 401)"));
        assert!(!is_auth(&GH, "gh: HTTP 502"));
        let t = Failure::Auth("HTTP 401".into()).text("gh api graphql");
        assert!(t.contains("`gh auth status`") && t.contains("`gh auth login`"), "{t}");
        assert!(Failure::Timeout(Duration::from_secs(60)).text("x").contains("within 60s"));
    }

    /// A call for one host names it to the tool (`GH_HOST` for `gh`).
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
/// repack must never hold a board read.
pub const GIT_DEADLINE: Duration = Duration::from_secs(20);

/// `git -C <dir> <args>`, with no prompt, killed once `deadline` passes (an error naming the timeout).
pub fn git(dir: &std::path::Path, args: &[&str], deadline: Duration) -> std::io::Result<std::process::Output> {
    git_with(dir, args, &GitIo { deadline, ..GitIo::default() })
}

/// What one `git` call takes besides its arguments: extra environment (an index, object directories), bytes for its
/// stdin, a deadline, and a cap on its stdout past which it is killed (an error, never a cut answer).
#[derive(Clone, Debug)]
pub struct GitIo<'a> {
    pub env: Vec<(&'static str, std::ffi::OsString)>,
    pub stdin: Option<&'a [u8]>,
    pub deadline: Duration,
    pub max_out: u64,
    /// git's repository variables from loom's own environment (a git hook's `GIT_DIR`, `GIT_INDEX_FILE`) are left
    /// out, so git finds the repo from `dir` alone, and pathspecs are literal; `env` still sets any of them.
    pub isolated: bool,
    /// None of loom's own environment reaches git but what finds programs and temporary files (`KEPT_ENV`): no
    /// config, askpass, SSH command or trace variable of whoever runs loom. `env` sets the rest.
    pub clean: bool,
    /// The git to run, by full path; None: `git` as PATH finds it.
    pub program: Option<std::path::PathBuf>,
}

impl Default for GitIo<'_> {
    fn default() -> Self {
        GitIo {
            env: Vec::new(),
            stdin: None,
            deadline: GIT_DEADLINE,
            max_out: u64::MAX,
            isolated: false,
            clean: false,
            program: None,
        }
    }
}

/// What a `clean` git keeps of loom's environment.
pub(crate) const KEPT_ENV: &[&str] = &["PATH", "PATHEXT", "SYSTEMROOT", "WINDIR", "COMSPEC", "TEMP", "TMP", "TMPDIR", "LANG"];

/// The variables that point git at a repository, an index or object store, or change how it reads config (`git
/// rev-parse --local-env-vars`, and the ones that bound or rename the repo it finds).
pub const REPO_VARS: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_GRAFT_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_QUARANTINE_PATH",
];

/// `git` with `io`'s environment, stdin, deadline and stdout cap. While a `GitMemo` is held on this thread a read's
/// answer is kept and given again for the same read.
pub fn git_with(dir: &std::path::Path, args: &[&str], io: &GitIo) -> std::io::Result<std::process::Output> {
    let key = memo_key(dir, args, io);
    if let Some(out) = key.as_ref().and_then(|k| MEMO.with(|m| m.borrow().as_ref()?.get(k).cloned())) {
        return Ok(out);
    }
    #[cfg(feature = "test-fault")]
    RUNS.with(|n| n.set(n.get() + 1));
    let out = run_git(dir, args, io);
    MEMO.with(|m| {
        let mut m = m.borrow_mut();
        let Some(memo) = m.as_mut() else { return };
        match (key, &out) {
            (Some(k), Ok(o)) => {
                memo.insert(k, o.clone());
            }
            (Some(_), Err(_)) => {}
            // Anything but a read (a fetch) may change what the reads answer.
            (None, _) => memo.clear(),
        }
    });
    out
}

/// The git commands whose answer depends only on the clone's objects and refs, which only a write changes. (`diff` is
/// not one: without revisions it reads the working tree.)
const READS: &[&str] = &["cat-file", "merge-base", "rev-parse", "rev-list", "ls-tree", "cherry", "merge-tree"];

/// The folder, the arguments, the environment set and whether loom's own repository variables were left out: two
/// calls alike in all four get the same answer.
type MemoKey = (std::path::PathBuf, Vec<String>, Vec<(String, std::ffi::OsString)>, bool);

thread_local! {
    static MEMO: std::cell::RefCell<Option<std::collections::HashMap<MemoKey, std::process::Output>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(feature = "test-fault")]
thread_local! {
    static RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// How many git processes this thread started: a test counts what a write runs under the lock.
#[cfg(feature = "test-fault")]
pub fn git_runs_here() -> u64 {
    RUNS.with(|n| n.get())
}

fn memo_key(dir: &std::path::Path, args: &[&str], io: &GitIo) -> Option<MemoKey> {
    let plain = io.stdin.is_none() && io.max_out == u64::MAX && io.program.is_none() && !io.clean;
    (plain && command(args).is_some_and(|a| READS.contains(&a))).then(|| {
        let env = io.env.iter().map(|(k, v)| (k.to_string(), v.clone())).collect();
        (dir.to_path_buf(), args.iter().map(|a| a.to_string()).collect(), env, io.isolated)
    })
}

/// The git command in `args`, after git's own options (`-c key=value`, `--no-replace-objects`).
fn command<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "-c" => {
                it.next();
            }
            a if a.starts_with('-') => {}
            a => return Some(a),
        }
    }
    None
}

/// While held, this thread's git reads are answered once and the answer reused: a sync reads the clones once before
/// its write transaction (`sync::warm`), and the write then reads the same answers without running git under the
/// database's write lock. Dropping the last one forgets them.
#[must_use = "the memo lasts only while the guard is held"]
pub struct GitMemo {
    first: bool,
}

pub fn git_memo() -> GitMemo {
    let first = MEMO.with(|m| {
        let mut m = m.borrow_mut();
        let first = m.is_none();
        m.get_or_insert_with(Default::default);
        first
    });
    GitMemo { first }
}

impl Drop for GitMemo {
    fn drop(&mut self) {
        if self.first {
            MEMO.with(|m| *m.borrow_mut() = None);
        }
    }
}

fn run_git(dir: &std::path::Path, args: &[&str], io: &GitIo) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new(io.program.as_deref().unwrap_or(std::path::Path::new("git")));
    if io.clean {
        cmd.env_clear();
        for k in KEPT_ENV {
            if let Some(v) = std::env::var_os(k) {
                cmd.env(k, v);
            }
        }
    }
    cmd.arg("-C").arg(dir).args(args).env("GIT_TERMINAL_PROMPT", "0");
    // Under the sync's write lock a partial clone must not fetch missing objects on demand either (an older
    // git ignores GIT_NO_LAZY_FETCH; an empty protocol allow list stops every transport).
    if !super::heads::network_allowed() {
        cmd.env("GIT_NO_LAZY_FETCH", "1").env("GIT_ALLOW_PROTOCOL", "");
    }
    if io.isolated {
        for k in REPO_VARS {
            cmd.env_remove(k);
        }
        cmd.env("GIT_LITERAL_PATHSPECS", "1").env("GIT_OPTIONAL_LOCKS", "0");
    }
    for (k, v) in &io.env {
        cmd.env(k, v);
    }
    let stdin = match io.stdin {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    };
    let mut child = cmd.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let feed = io.stdin.map(|bytes| {
        let mut pipe = child.stdin.take();
        let bytes = bytes.to_vec();
        thread::spawn(move || {
            if let Some(p) = pipe.as_mut() {
                let _ = p.write_all(&bytes);
            }
        })
    });
    let drain = |p: Option<Box<dyn Read + Send>>, cap: u64| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = p {
                let _ = (&mut p).take(cap.saturating_add(1)).read_to_end(&mut buf);
                // Past the cap the rest is read and dropped, so git never blocks on a full pipe.
                let _ = std::io::copy(&mut p, &mut std::io::sink());
            }
            buf
        })
    };
    let out = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), io.max_out);
    let err = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>), 64 * 1024);
    let started = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(s) => break s,
            None if started.elapsed() >= io.deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("git {} took over {}ms", args.join(" "), io.deadline.as_millis()),
                ));
            }
            None => thread::sleep(GIT_POLL),
        }
    };
    if let Some(f) = feed {
        let _ = f.join();
    }
    let stdout = out.join().unwrap_or_default();
    if stdout.len() as u64 > io.max_out {
        return Err(std::io::Error::new(
            std::io::ErrorKind::FileTooLarge,
            format!("git {} wrote over {} bytes", args.join(" "), io.max_out),
        ));
    }
    Ok(std::process::Output { status, stdout, stderr: err.join().unwrap_or_default() })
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
