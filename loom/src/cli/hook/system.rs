//! The processes and files hooks look at: the agent runtime's process, `gh`, transcripts.

use std::io::{Read, Seek, SeekFrom};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use crate::domain::runtime::Runtime;

const GH_TIMEOUT_STEPS: u32 = 100;
const GH_STEP: Duration = Duration::from_millis(50);
const TRANSCRIPT_TAIL: u64 = 256 * 1024;
/// A compaction summary sits behind the files Claude Code restores after it, which can be large.
const SUMMARY_TAIL: u64 = 4 * 1024 * 1024;
const MAX_ANCESTORS: usize = 8;

/// The agent runtime process this hook runs under and its command name: the nearest ancestor that is one
/// (`runtime::ALL`), else `CLAUDE_PID` when Claude Code exports it. The walk comes first: a runtime started from
/// another's shell inherits that one's `CLAUDE_PID`.
pub fn agent_process() -> Option<(i64, String)> {
    nearest_runtime().or_else(|| {
        let pid = std::env::var("CLAUDE_PID").ok()?.trim().parse::<i64>().ok()?;
        command_name(pid).map(|comm| (pid, comm))
    })
}

fn nearest_runtime() -> Option<(i64, String)> {
    let mut pid = i64::from(crate::sys::parent_pid());
    for _ in 0..MAX_ANCESTORS {
        let (ppid, comm) = proc_info(pid)?;
        if Runtime::by_process(&comm).is_some() {
            return Some((pid, comm));
        }
        pid = ppid;
        if pid <= 1 {
            return None;
        }
    }
    None
}

/// One process on the way up from a hook: its program, its command line and its terminal (`??` or empty: none).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub comm: String,
    pub args: String,
    pub tty: String,
}

/// The processes above this hook, nearest first (a bounded walk); empty when `ps` can't run.
pub fn hook_ancestry() -> Vec<Proc> {
    let (Some(comms), Some(args)) = (crate::sys::process_table(false), crate::sys::process_table(true)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut pid = crate::sys::parent_pid();
    for _ in 0..64 {
        let Some((ppid, comm)) = comms.get(&pid) else { break };
        let tty = if Runtime::by_process(base(comm)).is_some() {
            tty_of(pid)
        } else {
            String::new()
        };
        out.push(Proc { pid, comm: comm.clone(), args: args.get(&pid).map(|a| a.1.clone()).unwrap_or_default(), tty });
        if *ppid <= 1 || *ppid == pid {
            break;
        }
        pid = *ppid;
    }
    out
}

/// A process's terminal; none off unix, so a typed answer is never taken there.
fn tty_of(pid: u32) -> String {
    #[cfg(unix)]
    return ps(&["-o", "tty=", "-p", &pid.to_string()]).unwrap_or_default().trim().to_string();
    #[cfg(not(unix))]
    {
        let _ = pid;
        String::new()
    }
}

fn base(comm: &str) -> &str {
    comm.rsplit('/').next().unwrap_or(comm).trim_start_matches('-')
}

/// Flags and subcommands that run an agent session with no one typing: a one-shot prompt, a script's stream, an
/// `exec` run.
const UNATTENDED: [&str; 6] = ["-p", "--print", "exec", "--output-format", "--input-format", "--sdk-url"];

/// CER-728 review M1: whether a prompt this hook sees was typed by a person at the session: the nearest agent
/// runtime above the hook runs in a terminal, interactively, and no agent runtime started it. Err says why not.
pub fn typed_by_a_person(chain: &[Proc]) -> std::result::Result<(), String> {
    let is_runtime = |p: &Proc| Runtime::by_process(base(&p.comm)).is_some();
    let Some(at) = chain.iter().position(is_runtime) else {
        return Err("loom sees no agent session process above this prompt".into());
    };
    // Between the session and this hook only the shells that run a hook command: anything else (a test runner, a
    // script, an agent's tool shell, which sources its shell snapshot) means someone ran the hook by hand.
    let shells = ["sh", "bash", "zsh", "dash", "fish"];
    if let Some(p) = chain[..at].iter().find(|p| !shells.contains(&base(&p.comm)) || p.args.contains("shell-snapshots"))
    {
        return Err(format!("the hook did not come from the session itself (`{}` runs between them)", base(&p.comm)));
    }
    let session = &chain[at];
    let words: Vec<&str> = session.args.split_whitespace().collect();
    if let Some(flag) = words.iter().skip(1).find(|w| UNATTENDED.iter().any(|u| w.split('=').next() == Some(*u))) {
        return Err(format!("the session runs unattended (`{flag}`)"));
    }
    if matches!(session.tty.as_str(), "" | "?" | "??") {
        return Err("the session has no terminal".into());
    }
    if let Some(parent) = chain[at + 1..].iter().find(|p| is_runtime(p)) {
        return Err(format!("another agent session ({}) started this one", base(&parent.comm)));
    }
    Ok(())
}

/// Whether a person runs this hook's session at their terminal (`typed_by_a_person`) and no agent launched it
/// (`launched_by_an_agent`): what a typed answer or a pick in the question box needs to count as the owner's.
pub fn owner_at_the_session() -> std::result::Result<(), String> {
    let chain = hook_ancestry();
    typed_by_a_person(&chain)?;
    launched_by_an_agent(&chain, &env_of, &tmux_attached)
}

/// Variables an agent's shells carry (the runtimes' session markers, loom's own) that a session a person started from
/// their terminal never begins with.
const AGENT_ENV: [&str; 6] = [
    "CLAUDE_CODE_ENTRYPOINT",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
    "LOOM_SESSION",
    "LOOM_AGENT",
    "LOOM_RUN",
];

/// Programs that run a session with nobody at it, or for another program to drive.
const LAUNCHERS: [&str; 8] = ["script", "expect", "unbuffer", "osascript", "nohup", "setsid", "dtach", "abduco"];

/// CER-730: a session an agent started through a detached launcher, which the process walk doesn't show: the session
/// process began with an agent's variables (an agent's `tmux new`, `script`, a launcher it ran inherits them), a
/// launcher program sits above it, or it runs in a tmux session no terminal is attached to. `env_of` reads a process's
/// starting environment as `ps eww` prints it (its command line, then `NAME=value` words); `attached` says whether a
/// tmux session (its `$TMUX` value) has a client. A session whose environment can't be read is refused.
pub fn launched_by_an_agent(
    chain: &[Proc],
    env_of: &dyn Fn(u32) -> Option<String>,
    attached: &dyn Fn(&str) -> Option<bool>,
) -> std::result::Result<(), String> {
    let is_runtime = |p: &Proc| Runtime::by_process(base(&p.comm)).is_some();
    let Some(at) = chain.iter().position(is_runtime) else {
        return Err("loom sees no agent session process above this prompt".into());
    };
    if let Some(p) = chain[at + 1..].iter().find(|p| LAUNCHERS.contains(&base(&p.comm))) {
        return Err(format!("the session was started through `{}`", base(&p.comm)));
    }
    let Some(env) = env_of(chain[at].pid) else {
        return Err("loom can't read how the session was started".into());
    };
    let words: Vec<&str> = env.split_whitespace().collect();
    let markers: Vec<&str> = crate::domain::runtime::session_markers().chain(AGENT_ENV).collect();
    if let Some(m) = markers.iter().find(|m| words.iter().any(|w| w.split_once('=').is_some_and(|(k, _)| k == **m))) {
        return Err(format!("the session began with an agent's environment (`{m}`)"));
    }
    if let Some(tmux) = words.iter().find_map(|w| w.strip_prefix("TMUX=")) {
        match attached(tmux) {
            Some(true) => {}
            Some(false) => return Err("the session runs in a tmux session no terminal is attached to".into()),
            None => return Err("loom can't tell whether a terminal is attached to the session's tmux".into()),
        }
    }
    Ok(())
}

/// A process's starting environment, as `ps eww` prints it after its command line; none off unix.
fn env_of(pid: u32) -> Option<String> {
    #[cfg(unix)]
    return ps(&["eww", "-o", "command=", "-p", &pid.to_string()]).filter(|s| !s.trim().is_empty());
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

/// Whether the tmux session a `$TMUX` value names (`socket,server pid,session index`) has a client attached.
fn tmux_attached(tmux: &str) -> Option<bool> {
    let mut parts = tmux.split(',');
    let socket = parts.next().filter(|s| !s.is_empty())?;
    let session = parts.nth(1)?;
    let out = Command::new("tmux")
        .args(["-S", socket, "list-clients", "-t", &format!("${session}"), "-F", "#{client_name}"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| !String::from_utf8_lossy(&out.stdout).trim().is_empty())
}

/// The command name of a live process; `None` when no such process runs.
pub fn command_name(pid: i64) -> Option<String> {
    proc_info(pid).map(|(_, comm)| comm).filter(|s| !s.is_empty())
}

/// A live process's parent and command name: `ps` on Unix, the process snapshot on Windows (CER-652).
fn proc_info(pid: i64) -> Option<(i64, String)> {
    #[cfg(unix)]
    {
        let out = ps(&["-o", "ppid=,comm=", "-p", &pid.to_string()])?;
        let (ppid, comm) = out.trim().split_once(char::is_whitespace)?;
        Some((ppid.trim().parse().ok()?, comm.trim().to_string()))
    }
    #[cfg(not(unix))]
    {
        let (ppid, comm) = crate::sys::process_table(false)?.remove(&u32::try_from(pid).ok()?)?;
        Some((i64::from(ppid), comm))
    }
}

/// Whether `pid` still runs `comm`. A `ps` that can't run counts as alive, so nothing is ended on a guess.
pub fn still_running(pid: i64, comm: &str) -> bool {
    #[cfg(unix)]
    {
        match Command::new("ps").args(["-o", "comm=", "-p", &pid.to_string()]).output() {
            Ok(out) => out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == comm,
            Err(_) => true,
        }
    }
    #[cfg(not(unix))]
    {
        match crate::sys::process_table(false) {
            Some(t) => u32::try_from(pid).ok().and_then(|p| t.get(&p)).is_some_and(|(_, c)| c == comm),
            None => true,
        }
    }
}

#[cfg(unix)]
fn ps(args: &[&str]) -> Option<String> {
    let out = Command::new("ps").args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn hostname() -> String {
    if cfg!(windows) {
        if let Some(h) = std::env::var("COMPUTERNAME").ok().filter(|h| !h.is_empty()) {
            return h;
        }
    }
    Command::new("uname")
        .arg("-n")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

/// `gh <args>` in `cwd`, its stdout when it exits 0 within 5 s.
pub fn gh(args: &[&str], cwd: Option<&str>) -> Option<String> {
    let mut cmd = Command::new("gh");
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(dir) = cwd.filter(|d| std::path::Path::new(d).is_dir()) {
        cmd.current_dir(dir);
    }
    let mut child = cmd.spawn().ok()?;
    for _ in 0..GH_TIMEOUT_STEPS {
        if let Some(status) = child.try_wait().ok()? {
            let mut out = String::new();
            child.stdout.take()?.read_to_string(&mut out).ok()?;
            return status.success().then_some(out);
        }
        sleep(GH_STEP);
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// The last assistant text in a transcript (JSON lines), read from its tail.
pub fn last_assistant_text(path: &str) -> Option<String> {
    let text = tail_lines(path, TRANSCRIPT_TAIL)?;
    text.lines().rev().find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        if v.get("type")?.as_str()? != "assistant" {
            return None;
        }
        content_text(v.pointer("/message/content")?)
    })
}

fn tail_lines(path: &str, tail: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(tail))).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// The text of a message's content: a string, or its text blocks joined.
fn content_text(content: &serde_json::Value) -> Option<String> {
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    let parts: Vec<&str> = content
        .as_array()?
        .iter()
        .filter(|c| c.get("type").and_then(|t| t.as_str()) == Some("text"))
        .filter_map(|c| c.get("text").and_then(|t| t.as_str()))
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

/// The newest compaction summary in a transcript: the message's uuid and its text.
pub fn compact_summary(path: &str) -> Option<(String, String)> {
    let text = tail_lines(path, SUMMARY_TAIL)?;
    text.lines().rev().filter(|l| l.contains("\"isCompactSummary\"")).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        if v.get("isCompactSummary")?.as_bool() != Some(true) {
            return None;
        }
        let uuid = v.get("uuid").and_then(|u| u.as_str()).unwrap_or_default().to_string();
        Some((uuid, content_text(v.pointer("/message/content")?)?))
    })
}

/// A subagent's final report: the message of its last SubagentHandback call, read from its transcript's tail.
pub fn last_handback(path: &str) -> Option<String> {
    let text = tail_lines(path, SUMMARY_TAIL)?;
    text.lines().rev().filter(|l| l.contains("\"SubagentHandback\"")).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        v.pointer("/message/content")?.as_array()?.iter().rev().find_map(|c| {
            (c.get("type")?.as_str()? == "tool_use" && c.get("name")?.as_str()? == "SubagentHandback")
                .then(|| c.pointer("/input/message")?.as_str().map(str::to_string))
                .flatten()
        })
    })
}

/// The files staged in the clone at `dir`.
pub fn staged_files(dir: &str) -> Option<Vec<String>> {
    let out = Command::new("git")
        .args(["-C", dir, "diff", "--cached", "--name-only"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect())
}

/// CER-585, review PR #106 r2: what commit `sha` in `dir` changed, as a unified diff with no context lines (capped
/// at 2 MB), read after the commit succeeded.
pub fn commit_test_diff(dir: &str, sha: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["-C", dir, "show", "--unified=0", "--no-color", "--format=", sha])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    out.status.success().then(|| text.chars().take(2 << 20).collect())
}

/// The commit HEAD points at in `dir`; none outside a repo or before its first commit.
pub fn head(dir: &str) -> Option<String> {
    commit_of(dir, "HEAD")
}

pub fn branch_head(dir: &str, branch: &str) -> Option<String> {
    commit_of(dir, &format!("refs/heads/{branch}"))
}

fn commit_of(dir: &str, rev: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["-C", dir, "rev-parse", "--verify", "--quiet", rev])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !h.is_empty()).then_some(h)
}

/// Review PR #106 r5: the commits a command made: those HEAD gained from `old` to `new` (every commit from `new`
/// back when there was no `old`), merges left out, whose committer time is at or after `since` (when the command
/// started, in Unix seconds, less a little slack). Commits a fetch brought in were made before it and drop out; a
/// commit, rebase or cherry-pick made by the command stays, even when the same command pushes it. Oldest first. When
/// git fails nothing is returned, and the failure is said on stderr. A commit stamped earlier on purpose
/// (`GIT_COMMITTER_DATE`) escapes it: the scan is a review hint, not a control.
pub fn new_commits(dir: &str, old: Option<&str>, new: &str, since: i64) -> Vec<String> {
    const SLACK: i64 = 5;
    let range = match old {
        Some(o) => format!("{o}..{new}"),
        None => new.to_string(),
    };
    let out = Command::new("git")
        .args(["-C", dir, "rev-list", "--no-merges", "--reverse", "--timestamp", &range])
        .stdin(Stdio::null())
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| {
                let (ts, sha) = l.split_once(' ')?;
                (ts.parse::<i64>().ok()? >= since - SLACK).then(|| sha.to_string())
            })
            .take(200)
            .collect(),
        Ok(o) => {
            eprintln!("loom hook: test check: git rev-list {range} in {dir}: {}", String::from_utf8_lossy(&o.stderr).trim());
            Vec::new()
        }
        Err(e) => {
            eprintln!("loom hook: test check: git rev-list in {dir}: {e}");
            Vec::new()
        }
    }
}

/// The branch checked out in `dir`; none on a detached head.
pub fn current_branch(dir: &str) -> Option<String> {
    let out = Command::new("git")
        .args(["-C", dir, "symbolic-ref", "--quiet", "--short", "HEAD"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !b.is_empty()).then_some(b)
}

/// Where Claude Code keeps a subagent's transcript, next to its session's: `<session>/subagents/agent-<id>.jsonl`.
pub fn subagent_transcript(session_transcript: &str, agent_id: &str) -> String {
    let base = session_transcript.strip_suffix(".jsonl").unwrap_or(session_transcript);
    format!("{base}/subagents/agent-{agent_id}.jsonl")
}

/// The files the branch checked out in `dir` changes against where it forked from the remote's main line
/// (`origin/HEAD`, else `origin/release`, else `origin/main`); `None` when git can't tell.
pub fn changed_files(dir: &str) -> Option<Vec<String>> {
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let base = ["origin/HEAD", "origin/release", "origin/main"]
        .iter()
        .find_map(|b| git(&["merge-base", "HEAD", b]).filter(|s| !s.is_empty()))?;
    let files = git(&["diff", "--name-only", &format!("{base}...HEAD")])?;
    Some(files.lines().map(str::to_string).filter(|l| !l.is_empty()).collect())
}

/// The branch checked out in `dir`, the remote line it forked from most recently (`origin/release`, `origin/main`,
/// `origin/HEAD`: the fewest commits ahead), the files it changes against it, and its head.
pub fn branch_files(dir: &str) -> Option<(String, String, Vec<String>, String)> {
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).filter(|b| b != "HEAD")?;
    let head = git(&["rev-parse", "HEAD"])?;
    let (base, _) = ["origin/release", "origin/main", "origin/HEAD"]
        .iter()
        .filter_map(|b| {
            let ahead: u64 = git(&["rev-list", "--count", &format!("{b}..HEAD")])?.parse().ok()?;
            Some((*b, ahead))
        })
        .min_by_key(|(_, n)| *n)?;
    let files = git(&["diff", "--name-only", &format!("{base}...HEAD")])?;
    let files = files.lines().map(str::to_string).filter(|l| !l.is_empty()).collect();
    Some((branch, base.trim_start_matches("origin/").to_string(), files, head))
}

/// The GitHub `owner/name` of the `origin` remote of the clone at `dir`.
pub fn origin_repo(dir: &str) -> Option<String> {
    let out =
        Command::new("git").args(["-C", dir, "remote", "get-url", "origin"]).stderr(Stdio::null()).output().ok()?;
    let url = String::from_utf8_lossy(&out.stdout).trim().trim_end_matches(".git").to_string();
    let rest = url.strip_prefix("https://github.com/").or_else(|| url.strip_prefix("git@github.com:"))?;
    (rest.split('/').count() == 2).then(|| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subagent_transcripts_sit_under_the_session() {
        assert_eq!(subagent_transcript("/p/x/sid.jsonl", "a1b2"), "/p/x/sid/subagents/agent-a1b2.jsonl");
    }

    #[test]
    fn last_assistant_text_skips_tool_turns() {
        let dir = std::env::temp_dir().join(format!("loom-hook-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let lines = [
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Needs you\n1. x"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#,
            r#"{"type":"user","message":{"content":"ok"}}"#,
        ];
        std::fs::write(&path, lines.join("\n")).unwrap();
        assert_eq!(last_assistant_text(path.to_str().unwrap()).as_deref(), Some("Needs you\n1. x"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod typed_tests {
    use super::*;

    fn p(comm: &str, args: &str, tty: &str) -> Proc {
        Proc { pid: 0, comm: comm.into(), args: args.into(), tty: tty.into() }
    }

    /// CER-730: a session an agent started through a launcher the process walk doesn't show is no person's.
    #[test]
    fn a_session_an_agent_launched_is_refused() {
        let hook = p("bash", "bash /plugin/hooks/loom-hook.sh context", "");
        let mut session = p("claude", "claude", "ttys003");
        session.pid = 42;
        let owner = [hook.clone(), session.clone(), p("zsh", "-zsh", ""), p("login", "login -pf ada", "")];
        let clean =
            |_: u32| Some("claude TERM_PROGRAM=Apple_Terminal HOME=/Users/ada CLAUDE_CONFIG_DIR=/x".to_string());
        let attached = |_: &str| Some(true);
        assert_eq!(launched_by_an_agent(&owner, &clean, &attached), Ok(()));

        for marker in ["CLAUDECODE=1", "CLAUDE_CODE_SESSION_ID=abc", "CODEX_THREAD_ID=t", "LOOM_SESSION=s1"] {
            let env = move |_: u32| Some(format!("claude HOME=/Users/ada {marker}"));
            let why = launched_by_an_agent(&owner, &env, &attached).unwrap_err();
            assert!(why.contains("agent's environment"), "{marker}: {why}");
        }
        assert!(launched_by_an_agent(&owner, &|_| None, &attached).unwrap_err().contains("can't read"));

        for launcher in ["script", "osascript", "nohup", "expect"] {
            let chain = [hook.clone(), session.clone(), p("zsh", "zsh", ""), p(launcher, launcher, "")];
            let why = launched_by_an_agent(&chain, &clean, &attached).unwrap_err();
            assert!(why.contains(launcher), "{why}");
        }

        let in_tmux = |_: u32| Some("claude HOME=/Users/ada TMUX=/tmp/tmux-501/default,99,3".to_string());
        let tmux = [hook.clone(), session.clone(), p("zsh", "-zsh", ""), p("tmux", "tmux", "")];
        assert_eq!(launched_by_an_agent(&tmux, &in_tmux, &attached), Ok(()), "an attached tmux is a person's terminal");
        let detached = |t: &str| Some(t != "/tmp/tmux-501/default,99,3");
        assert!(launched_by_an_agent(&tmux, &in_tmux, &detached).unwrap_err().contains("no terminal is attached"));
        assert!(launched_by_an_agent(&tmux, &in_tmux, &|_| None).is_err());
    }

    /// CER-728 review M1: only a person at an interactive session's terminal types an answer.
    #[test]
    fn only_an_interactive_session_no_agent_started_counts_as_typed() {
        let shell = p("/bin/zsh", "-zsh", "");
        let hook = p("bash", "bash /plugin/hooks/loom-hook.sh context", "");
        let owner = [hook.clone(), p("claude", "claude", "ttys003"), shell.clone()];
        assert_eq!(typed_by_a_person(&owner), Ok(()));
        let by_hand = [
            p("zsh", "zsh -c source /h/.claude/shell-snapshots/snapshot.sh && loom hook context", ""),
            p("claude", "claude", "ttys003"),
        ];
        assert!(typed_by_a_person(&by_hand).unwrap_err().contains("did not come from the session"));
        let runner = [p("cargo", "cargo test", ""), p("zsh", "zsh", ""), p("claude", "claude", "ttys003")];
        assert!(typed_by_a_person(&runner).is_err());
        let print = [p("claude", "claude -p approve D-12", "ttys003"), shell.clone()];
        assert!(typed_by_a_person(&print).unwrap_err().contains("-p"));
        let resumed = [p("claude", "claude --resume abc --print", "ttys003"), shell.clone()];
        assert!(typed_by_a_person(&resumed).is_err());
        let exec = [p("codex", "codex exec D-12 yes", "ttys003"), shell.clone()];
        assert!(typed_by_a_person(&exec).unwrap_err().contains("exec"));
        let headless = [p("claude", "claude", "??"), shell.clone()];
        assert!(typed_by_a_person(&headless).unwrap_err().contains("terminal"));
        let spawned =
            [p("claude", "claude", "ttys004"), p("zsh", "zsh -c claude", ""), p("claude", "claude", "ttys003")];
        assert!(typed_by_a_person(&spawned).unwrap_err().contains("another agent session"));
        assert!(typed_by_a_person(&[shell]).is_err(), "no session process seen");
    }
}
