//! What the audit reads from Codex sessions (`<codex dir>/sessions/**/rollout-*.jsonl`, and archived ones): the
//! owner's prompts in an interactive session, each tool call, and each SKILL.md that came into the session: attached
//! by a `$name` mention, or read by a command that reads files (`cat`, `sed`, …) whose output came back without a
//! failure. A command that only names the file (`rm`, `cp`, a script) brought nothing in. A `codex exec` run's prompt
//! is another program's, not the owner's.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::history::{Log, Prompt, Session, Sessions, Use, UseHow, reverts_work};
use crate::clock::Ts;
use crate::search::transcript::owner_words;

const LINE_CAP: usize = 2 * 1024 * 1024;
/// How deep the dated folders go (`sessions/2026/12/18/`).
const MAX_DEPTH: usize = 5;
/// Text Codex puts in the user's turn itself; none of it is the owner's words.
const INJECTED: &[&str] = &["# AGENTS.md", "<environment_context", "<user_instructions", "<skill>", "<turn_aborted"];
/// Commands that read a file into the session.
const READERS: &[&str] = &["cat", "sed", "head", "tail", "nl", "bat", "less", "more", "awk", "rg", "grep"];
/// Where a shell command starts, in a command line or the script around it.
const COMMAND_STARTS: &[char] = &['\n', ';', '&', '|', '(', '{', '`'];

/// Every rollout under `codex_dir`'s live and archived sessions.
pub fn rollouts(codex_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in ["sessions", "archived_sessions"] {
        walk(&codex_dir.join(dir), 0, &mut out);
    }
    out.sort();
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && depth < MAX_DEPTH {
            walk(&p, depth + 1, out);
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            out.push(p);
        }
    }
}

pub fn read_all(codex_dir: &Path, since: Option<Ts>, sessions: &mut Sessions) {
    for path in rollouts(codex_dir) {
        let _ = read_one(&path, since, sessions);
    }
}

/// The session a rollout belongs to, and whether the owner typed into it.
struct Meta {
    id: String,
    cwd: Option<PathBuf>,
    interactive: bool,
}

fn meta(v: &Value) -> Option<Meta> {
    let p = v.get("payload")?;
    let own = p.get("id").and_then(Value::as_str)?;
    let parent = p.get("session_id").and_then(Value::as_str).unwrap_or(own);
    let source = p.get("source").unwrap_or(&Value::Null);
    let interactive = matches!(source.as_str(), Some(s) if s != "exec") && !source.is_object();
    Some(Meta { id: parent.to_string(), cwd: p.get("cwd").and_then(Value::as_str).map(PathBuf::from), interactive })
}

fn read_one(path: &Path, since: Option<Ts>, sessions: &mut Sessions) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(256 * 1024, std::fs::File::open(path)?);
    let mut buf = Vec::new();
    let mut current: Option<Meta> = None;
    // SKILL.md reads by call id, until the call's output says whether they worked.
    let mut pending: HashMap<String, Vec<Use>> = HashMap::new();
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if buf.len() > LINE_CAP {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
        if v.get("type").and_then(Value::as_str) == Some("session_meta") {
            current = meta(&v);
            if let Some(m) = &current {
                let s = sessions.entry(m.id.clone()).or_insert_with(|| Session::new(&m.id, Log::Codex));
                if s.cwd.is_none() {
                    s.cwd = m.cwd.clone();
                }
            }
            continue;
        }
        let Some(m) = &current else { continue };
        let Some(at) = v.get("timestamp").and_then(Value::as_str).and_then(|t| t.parse::<Ts>().ok()) else { continue };
        if since.is_some_and(|from| at < from) {
            continue;
        }
        let Some(s) = sessions.get_mut(&m.id) else { continue };
        item(v.get("payload").unwrap_or(&Value::Null), at, m.interactive, s, &mut pending);
    }
    Ok(())
}

fn item(p: &Value, at: Ts, interactive: bool, s: &mut Session, pending: &mut HashMap<String, Vec<Use>>) {
    match p.get("type").and_then(Value::as_str) {
        Some("message") => {
            let text = message_text(p);
            let user = p.get("role").and_then(Value::as_str) == Some("user");
            // A `$name` mention attaches the skill to the user's turn; the developer message only lists skills.
            if user && text.trim_start().starts_with("<skill>") {
                s.uses.extend(skill_paths(&text).map(|(_, skill)| Use {
                    at,
                    skill: skill.to_string(),
                    how: UseHow::Path,
                }));
            }
            if interactive
                && user
                && !INJECTED.iter().any(|i| text.trim_start().starts_with(i))
                && let Some(words) = owner_words(&text)
            {
                s.prompts.push(Prompt { at, text: words });
            }
        }
        Some("function_call" | "custom_tool_call" | "local_shell_call") => {
            s.calls.push(at);
            let (call, workdir) = call_text(p);
            let base = workdir.or_else(|| s.cwd.clone());
            let reads: Vec<Use> =
                skill_reads(&call, base.as_deref()).map(|skill| Use { at, skill, how: UseHow::Path }).collect();
            if let Some(id) = p.get("call_id").and_then(Value::as_str).filter(|_| !reads.is_empty()) {
                pending.insert(id.to_string(), reads);
            }
            if reverts_work(&call) {
                s.reverts.push(at);
            }
        }
        Some("function_call_output" | "custom_tool_call_output") => {
            let Some(id) = p.get("call_id").and_then(Value::as_str) else { return };
            if let Some(reads) = pending.remove(id)
                && worked(p.get("output").unwrap_or(&Value::Null))
            {
                s.uses.extend(reads);
            }
        }
        _ => {}
    }
}

fn message_text(p: &Value) -> String {
    p.get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|b| b.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The call's command text, and the directory it ran in when the call says.
fn call_text(p: &Value) -> (String, Option<PathBuf>) {
    if let Some(args) = p.get("arguments").and_then(Value::as_str) {
        let parsed: Option<Value> = serde_json::from_str(args).ok();
        let cmd = parsed.as_ref().and_then(|v| v.get("cmd").or_else(|| v.get("command")));
        let workdir = parsed.as_ref().and_then(|v| v.get("workdir")).and_then(Value::as_str).map(PathBuf::from);
        let text = match cmd {
            Some(Value::String(c)) => c.clone(),
            Some(Value::Array(parts)) => parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" "),
            _ => args.to_string(),
        };
        return (text, workdir);
    }
    if let Some(input) = p.get("input").and_then(Value::as_str) {
        return (input.to_string(), None);
    }
    let action = p.get("action");
    let cmd = action.and_then(|a| a.get("command")).and_then(Value::as_array);
    let text = cmd.map(|c| c.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    (text, action.and_then(|a| a.get("working_directory")).and_then(Value::as_str).map(PathBuf::from))
}

/// How far into a call's output its status is written; past it is what the command printed (a skill's own text
/// may say "No such file").
const STATUS_CHARS: usize = 400;

/// The call's output reports no failure: no non-zero exit code, and no missing or unreadable file in its status.
fn worked(output: &Value) -> bool {
    let text = match output {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect(),
        Value::Null => return false,
        other => other.to_string(),
    };
    let failed_exit = ["\"exit_code\":", "Exit code: ", "exit code "].iter().any(|k| {
        text.match_indices(k).any(|(i, _)| {
            let code: String = text[i + k.len()..].chars().take_while(|c| c.is_ascii_digit() || *c == '-').collect();
            !code.is_empty() && code != "0"
        })
    });
    let status: String = text.chars().take(STATUS_CHARS).collect();
    !failed_exit && !["No such file or directory", "Permission denied"].iter().any(|f| status.contains(f))
}

/// Each `…/<name>/SKILL.md` a command in `text` reads, made absolute against `base` when written relative.
fn skill_reads<'a>(text: &'a str, base: Option<&'a Path>) -> impl Iterator<Item = String> + 'a {
    skill_paths(text).filter(|(at, _)| reads_file(&text[..*at])).map(move |(_, path)| {
        if path.starts_with('/') || path.starts_with("~/") {
            path.to_string()
        } else {
            base.map(|b| b.join(path).display().to_string()).unwrap_or_else(|| path.to_string())
        }
    })
}

/// The command a path is an argument of, written before it, is one that reads files.
fn reads_file(before: &str) -> bool {
    let start = before.rfind(COMMAND_STARTS).map_or(0, |i| i + 1);
    let first = before[start..].split_whitespace().next().unwrap_or("");
    let word = first.rsplit(['"', '\'', ':', '=']).next().unwrap_or(first);
    READERS.contains(&word.rsplit('/').next().unwrap_or(word))
}

/// Each `…/<name>/SKILL.md` path in `text`, with where it starts.
fn skill_paths(text: &str) -> impl Iterator<Item = (usize, &str)> + '_ {
    text.match_indices("/SKILL.md").filter_map(move |(end, _)| {
        let start = text[..end].rfind(|c: char| c.is_whitespace() || "\"'`(<>=,".contains(c)).map_or(0, |i| i + 1);
        let path = &text[start..end + "/SKILL.md".len()];
        (path.len() > "/SKILL.md".len()).then_some((start, path))
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::json;

    use super::{skill_reads, worked};

    #[test]
    fn counts_reads_of_skill_files_only() {
        let cmd = "sed -n 1,200p /h/.codex/skills/alpha/SKILL.md && cat '/h/.agents/skills/beta/SKILL.md'";
        let got: Vec<String> = skill_reads(cmd, None).collect();
        assert_eq!(got, ["/h/.codex/skills/alpha/SKILL.md", "/h/.agents/skills/beta/SKILL.md"]);
        let js = "const r=await tools.exec_command({cmd:\"cat /h/.codex/skills/alpha/SKILL.md\\nls\"})";
        assert_eq!(skill_reads(js, None).count(), 1, "a read inside a script");
        for not_a_read in
            ["rm -rf /h/.codex/skills/alpha/SKILL.md", "cp /h/a/SKILL.md /tmp/x", "echo x > /h/a/SKILL.md"]
        {
            assert_eq!(skill_reads(not_a_read, None).count(), 0, "{not_a_read}");
        }
        let relative: Vec<String> = skill_reads("cat skills/alpha/SKILL.md", Some(Path::new("/h/proj"))).collect();
        assert_eq!(relative, ["/h/proj/skills/alpha/SKILL.md"]);
    }

    #[test]
    fn a_read_counts_once_its_output_reports_no_failure() {
        assert!(worked(&json!("Exit code: 0\nOutput:\n---\nname: alpha")));
        assert!(worked(&json!([{"type": "input_text", "text": "{\"exit_code\":0,\"output\":\"---\"}"}])));
        assert!(!worked(&json!("Exit code: 1\nOutput:\ncat: x: No such file or directory")));
        assert!(!worked(&json!([{"type": "input_text", "text": "{\"exit_code\":2}"}])));
        assert!(!worked(&serde_json::Value::Null));
    }
}
