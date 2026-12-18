//! What the audit reads from Claude Code transcripts (`<config dir>/projects/*/<session>.jsonl`, and each
//! subagent's `<session>/subagents/*.jsonl`): the owner's prompts, Skill calls that succeeded (a call counts once its
//! result comes back without an error; a refused or unanswered one brought nothing in), typed `/name` commands, and
//! each tool call's time. Only lines that can hold one of those are parsed; assistant text and thinking are skipped.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::history::{Log, Prompt, Session, Sessions, Use, UseHow, reverts_work};
use crate::clock::Ts;
use crate::search::transcript::owner_words;

/// Longer lines are tool output or pasted blobs, skipped unparsed.
const LINE_CAP: usize = 2 * 1024 * 1024;

#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    origin: Option<Origin>,
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Origin {
    kind: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<Value>,
}

/// Every transcript under `config_dir/projects`: (session id, path, is a subagent's).
pub fn transcripts(config_dir: &Path) -> Vec<(String, PathBuf, bool)> {
    let mut out = Vec::new();
    for project in read_dir(&config_dir.join("projects")) {
        for entry in read_dir(&project) {
            if entry.extension().is_some_and(|e| e == "jsonl") {
                let id = entry.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                out.push((id, entry, false));
            } else if entry.is_dir() {
                let id = entry.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                for sub in read_dir(&entry.join("subagents")) {
                    if sub.extension().is_some_and(|e| e == "jsonl") {
                        out.push((id.clone(), sub, true));
                    }
                }
            }
        }
    }
    out
}

fn read_dir(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

/// Reads every transcript of `config_dir` into `sessions`, keeping what happened at or after `since`.
pub fn read_all(config_dir: &Path, since: Option<Ts>, sessions: &mut Sessions) {
    for (id, path, sub) in transcripts(config_dir) {
        let session = sessions.entry(id.clone()).or_insert_with(|| Session::new(&id, Log::Claude));
        let _ = read_one(&path, sub, since, session);
    }
}

fn read_one(path: &Path, sub: bool, since: Option<Ts>, s: &mut Session) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(256 * 1024, std::fs::File::open(path)?);
    let mut buf = Vec::new();
    // Skill calls by tool-use id, until their result says whether they worked.
    let mut pending: HashMap<String, Use> = HashMap::new();
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        if buf.len() > LINE_CAP || !worth_parsing(&buf, sub, s.cwd.is_none(), !pending.is_empty()) {
            continue;
        }
        let Ok(line) = serde_json::from_slice::<Line>(&buf) else { continue };
        if s.cwd.is_none() && !sub {
            s.cwd = line.cwd.as_deref().map(PathBuf::from);
        }
        let Some(at) = line.timestamp.as_deref().and_then(|t| t.parse::<Ts>().ok()) else { continue };
        if since.is_some_and(|from| at < from) {
            continue;
        }
        let content = line.message.and_then(|m| m.content).unwrap_or(Value::Null);
        match line.kind.as_deref() {
            Some("user") => {
                results(&content, &mut pending, s);
                if sub {
                    continue;
                }
                let text = texts(&content);
                if let Some(name) = typed_command(&text) {
                    s.uses.push(Use { at, skill: name, how: UseHow::Slash });
                } else if line.origin.and_then(|o| o.kind).as_deref() == Some("human")
                    && let Some(words) = owner_words(&text)
                {
                    s.prompts.push(Prompt { at, text: words });
                }
            }
            Some("assistant") => tool_calls(&content, at, s, &mut pending),
            _ => {}
        }
    }
    Ok(())
}

/// A cheap look at the raw line before parsing it: a prompt, a tool call, a Skill call's result, or the cwd still
/// unknown.
fn worth_parsing(line: &[u8], sub: bool, need_cwd: bool, awaiting: bool) -> bool {
    let has = |n: &[u8]| line.windows(n.len()).any(|w| w == n);
    has(b"\"tool_use\"")
        || (awaiting && has(b"\"tool_result\""))
        || (!sub && (has(b"\"kind\":\"human\"") || has(b"<command-name>") || need_cwd && has(b"\"cwd\"")))
}

/// Skill calls whose result came back: one without an error counts as the skill coming in.
fn results(content: &Value, pending: &mut HashMap<String, Use>, s: &mut Session) {
    for block in content.as_array().into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else { continue };
        if let Some(u) = pending.remove(id)
            && block.get("is_error").and_then(Value::as_bool) != Some(true)
        {
            s.uses.push(u);
        }
    }
}

fn tool_calls(content: &Value, at: Ts, s: &mut Session, pending: &mut HashMap<String, Use>) {
    for block in content.as_array().into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        s.calls.push(at);
        let input = block.get("input").unwrap_or(&Value::Null);
        match block.get("name").and_then(Value::as_str) {
            Some("Skill") => {
                let name = input.get("skill").and_then(Value::as_str);
                if let (Some(name), Some(id)) = (name, block.get("id").and_then(Value::as_str)) {
                    let u = Use { at, skill: name.trim_start_matches('/').to_string(), how: UseHow::Tool };
                    pending.insert(id.to_string(), u);
                }
            }
            Some("Bash") if input.get("command").and_then(Value::as_str).is_some_and(reverts_work) => {
                s.reverts.push(at);
            }
            _ => {}
        }
    }
}

/// `<command-name>/name</command-name>`: what the owner typed as a slash command.
fn typed_command(text: &str) -> Option<String> {
    let start = text.find("<command-name>")? + "<command-name>".len();
    let end = text[start..].find("</command-name>")? + start;
    let name = text[start..end].trim().trim_start_matches('/');
    (!name.is_empty()).then(|| name.to_string())
}

fn texts(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|b| b.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}
