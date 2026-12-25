//! The processes and files hooks look at: the agent runtime's process, `gh`, transcripts.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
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

/// `claimed` when loom's own read of the process table puts it at or under the agent runtime this process runs under
/// ([`agent_process`]). A pid a hook's input or a flag names is recorded only then, so a later stop can't be pointed
/// at another program.
pub fn vouched(claimed: Option<u32>) -> Option<u32> {
    let pid = claimed?;
    let root = u32::try_from(agent_process()?.0).ok()?;
    descends(&crate::sys::process_table(false)?, pid, root).then_some(pid)
}

/// Whether `pid` is `root` or a process under it in `table` (pid to parent and program).
pub fn descends(table: &std::collections::HashMap<u32, (u32, String)>, mut pid: u32, root: u32) -> bool {
    for _ in 0..64 {
        if pid == root {
            return true;
        }
        match table.get(&pid) {
            Some((ppid, _)) if *ppid > 1 && *ppid != pid => pid = *ppid,
            _ => return false,
        }
    }
    false
}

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
        let tty = if Runtime::by_process(base(comm)).is_some() { tty_of(pid) } else { String::new() };
        out.push(Proc { comm: comm.clone(), args: args.get(&pid).map(|a| a.1.clone()).unwrap_or_default(), tty });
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

/// Whether process `pid` answers one prompt and ends (`claude -p`, `codex exec`). An app that keeps a session open
/// over a stream passes `--input-format` too.
pub fn runs_one_prompt(pid: i64) -> bool {
    let Some(args) = u32::try_from(pid).ok().and_then(|p| crate::sys::process_table(true)?.remove(&p)).map(|p| p.1)
    else {
        return false;
    };
    let words: Vec<&str> = args.split_whitespace().skip(1).map(|w| w.split('=').next().unwrap_or(w)).collect();
    ["-p", "--print", "exec"].iter().any(|f| words.contains(f)) && !words.contains(&"--input-format")
}

/// The Claude Code background job this hook runs in, which a restart of the job keeps.
pub fn background_job(runtime: Runtime) -> Option<String> {
    let dir = std::env::var("CLAUDE_JOB_DIR").ok().filter(|_| runtime == crate::domain::runtime::CLAUDE_CODE)?;
    std::path::Path::new(dir.trim()).file_name().map(|n| n.to_string_lossy().into_owned())
}

/// Whether a prompt this hook sees was typed by a person at the session: the nearest agent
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

/// The command name of a live process; `None` when no such process runs.
pub fn command_name(pid: i64) -> Option<String> {
    proc_info(pid).map(|(_, comm)| comm).filter(|s| !s.is_empty())
}

/// A live process's parent and command name: `ps` on Unix, the process snapshot on Windows.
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

/// `gh <args>` in `cwd`, its stdout when it exits 0 within 5 s. `gh` on purpose, not the GitHub host: a hook reads
/// the login of the session's own `gh` in its own directory, and never waits on a sign-in or the system's store.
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

/// A reviewer's final report: its last hand-back, or text it wrote after one that gives a verdict of its own (a
/// resumed reviewer's corrected answer, after a hand-back loom refused). Later text without a verdict ("Done.")
/// never replaces the report.
pub fn last_report(path: &str) -> Option<String> {
    let text = tail_lines(path, SUMMARY_TAIL)?;
    text.lines().rev().filter(|l| l.contains("\"assistant\"")).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        v.pointer("/message/content")?.as_array()?.iter().rev().find_map(|c| match c.get("type")?.as_str()? {
            "tool_use" if c.get("name")?.as_str()? == "SubagentHandback" => {
                c.pointer("/input/message")?.as_str().map(str::to_string)
            }
            "text" => c
                .get("text")?
                .as_str()
                .filter(|t| !crate::domain::ops::review_report::parse(t).is_empty())
                .map(str::to_string),
            _ => None,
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

/// Each commit's own diff (`--unified=0`, a merge's combined one), for the weakened-test scan: one `git log` for all
/// of them (a 200-commit rebase was 200 `git show`s), each capped at 2 MiB. A commit git can't show is missing.
pub fn commit_test_diffs(dir: &str, shas: &[String]) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
    if shas.is_empty() {
        return out;
    }
    let child = Command::new("git")
        .args(["-C", dir, "log", "--no-walk=unsorted", "--stdin", "--cc", "--unified=0", "--no-color"])
        .args(["--root", "--no-show-signature", "--no-ext-diff", "--format=%x00%H"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else { return out };
    let input: String = shas.iter().map(|s| format!("{s}\n")).collect();
    let mut stdin = child.stdin.take();
    let writer = std::thread::spawn(move || {
        if let Some(w) = stdin.as_mut() {
            let _ = std::io::Write::write_all(w, input.as_bytes());
        }
    });
    let Ok(done) = child.wait_with_output() else { return out };
    let _ = writer.join();
    let text = String::from_utf8_lossy(&done.stdout);
    for part in text.split('\0').skip(1) {
        let (sha, diff) = part.split_once('\n').unwrap_or((part, ""));
        out.insert(sha.trim().to_string(), diff.chars().take(2 << 20).collect());
    }
    out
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
    let url = origin_url(Path::new(dir), crate::gh::cmd::GIT_DEADLINE).ok()??;
    let url = url.trim_end_matches(".git");
    let rest = url.strip_prefix("https://github.com/").or_else(|| url.strip_prefix("git@github.com:"))?;
    (rest.split('/').count() == 2).then(|| rest.to_string())
}

/// The URL of the `origin` remote of the clone at `dir` (`None`: it has none), read once per process for each clone:
/// a hook's claim and its rules advice ask for the same clone. git finds the clone from `dir` alone, whatever
/// repository variables loom's environment holds. `Err`: git didn't answer within `deadline`.
pub fn origin_url(dir: &Path, deadline: std::time::Duration) -> std::io::Result<Option<String>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static READ: OnceLock<Mutex<HashMap<std::path::PathBuf, Option<String>>>> = OnceLock::new();
    let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let read = READ.get_or_init(Default::default);
    if let Some(hit) = read.lock().ok().and_then(|m| m.get(&dir).cloned()) {
        return Ok(hit);
    }
    let io = crate::gh::cmd::GitIo { deadline, isolated: true, ..Default::default() };
    let out = crate::gh::cmd::git_with(&dir, &["remote", "get-url", "origin"], &io)?;
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let url = (out.status.success() && !url.is_empty()).then_some(url);
    if let Ok(mut m) = read.lock() {
        m.insert(dir, url.clone());
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pid counts only at or under the runtime's process; one elsewhere, or not in the table, doesn't.
    #[test]
    fn only_a_process_under_the_runtime_is_vouched_for() {
        let table = std::collections::HashMap::from([
            (40, (30, "codex".to_string())),
            (30, (20, "zsh".to_string())),
            (20, (1, "claude".to_string())),
            (50, (1, "Google Chrome".to_string())),
        ]);
        assert!(descends(&table, 40, 20) && descends(&table, 20, 20));
        assert!(!descends(&table, 50, 20), "another program");
        assert!(!descends(&table, 1, 20), "init");
        assert!(!descends(&table, 99, 20), "not running");
    }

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
        Proc { comm: comm.into(), args: args.into(), tty: tty.into() }
    }

    /// Only a person at an interactive session's terminal types an answer.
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
