//! What the audit reads from Claude Code transcripts (`<config dir>/projects/*/<session>.jsonl`, and each
//! subagent's `<session>/subagents/*.jsonl`): the owner's prompts, Skill calls that worked (a call counts once its
//! result comes back without an error, at the result's time; a refused or unanswered one brought nothing in), and
//! typed `/name` commands. Only lines that can hold one of those are parsed, and links in the tree are not followed.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::history::{Log, Prompt, Session, Sessions, Use, UseHow, entries};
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
    let jsonl = |p: &Path, t: &std::fs::FileType| t.is_file() && p.extension().is_some_and(|e| e == "jsonl");
    let name = |p: &Path, stem: bool| {
        let n = if stem { p.file_stem() } else { p.file_name() };
        n.map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
    };
    let mut out = Vec::new();
    for (project, t) in entries(&config_dir.join("projects")) {
        if !t.is_dir() {
            continue;
        }
        for (entry, t) in entries(&project) {
            if jsonl(&entry, &t) {
                out.push((name(&entry, true), entry, false));
            } else if t.is_dir() {
                let subagents = entry.join("subagents");
                if !std::fs::symlink_metadata(&subagents).is_ok_and(|m| m.is_dir()) {
                    continue;
                }
                for (sub, t) in entries(&subagents) {
                    if jsonl(&sub, &t) {
                        out.push((name(&entry, false), sub, true));
                    }
                }
            }
        }
    }
    out
}

/// Reads every transcript of `config_dir` into `sessions`, keeping what happened at or after `since`.
pub fn read_all(config_dir: &Path, since: Option<Ts>, sessions: &mut Sessions) {
    for (id, path, sub) in transcripts(config_dir) {
        let session = sessions.entry(id.clone()).or_insert_with(|| Session::new(&id, Log::Claude, config_dir));
        let _ = read_one(&path, sub, since, session);
    }
}

fn read_one(path: &Path, sub: bool, since: Option<Ts>, s: &mut Session) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(256 * 1024, std::fs::File::open(path)?);
    let mut buf = Vec::new();
    // Skill calls by tool-use id, until their result says whether they worked.
    let mut pending: HashMap<String, String> = HashMap::new();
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
        let content = line.message.and_then(|m| m.content).unwrap_or(Value::Null);
        match line.kind.as_deref() {
            Some("user") => {
                results(&content, at, &mut pending, s, since);
                if sub || since.is_some_and(|from| at < from) {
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
            Some("assistant") => skill_calls(&content, s, &mut pending),
            _ => {}
        }
    }
    Ok(())
}

/// A cheap look at the raw line before parsing it: a prompt, a Skill call, a Skill call's result, or the cwd still
/// unknown.
fn worth_parsing(line: &[u8], sub: bool, need_cwd: bool, awaiting: bool) -> bool {
    let has = |n: &[u8]| line.windows(n.len()).any(|w| w == n);
    has(b"\"Skill\"")
        || (awaiting && has(b"\"tool_result\""))
        || (!sub && (has(b"\"kind\":\"human\"") || has(b"<command-name>") || need_cwd && has(b"\"cwd\"")))
}

/// Skill calls whose result came back: one without an error counts as the skill coming in, when the result did.
fn results(content: &Value, at: Ts, pending: &mut HashMap<String, String>, s: &mut Session, since: Option<Ts>) {
    for block in content.as_array().into_iter().flatten() {
        if block.get("type").and_then(Value::as_str) != Some("tool_result") {
            continue;
        }
        let Some(id) = block.get("tool_use_id").and_then(Value::as_str) else { continue };
        if let Some(skill) = pending.remove(id)
            && block.get("is_error").and_then(Value::as_bool) != Some(true)
            && since.is_none_or(|from| at >= from)
        {
            s.uses.push(Use { at, skill, how: UseHow::Tool { call: Some(id.to_string()) } });
        }
    }
}

fn skill_calls(content: &Value, s: &mut Session, pending: &mut HashMap<String, String>) {
    for block in content.as_array().into_iter().flatten() {
        let is_skill = block.get("type").and_then(Value::as_str) == Some("tool_use")
            && block.get("name").and_then(Value::as_str) == Some("Skill");
        let name = block.get("input").and_then(|i| i.get("skill")).and_then(Value::as_str);
        if let (true, Some(name), Some(id)) = (is_skill, name, block.get("id").and_then(Value::as_str)) {
            s.skill_calls.insert(id.to_string());
            pending.insert(id.to_string(), name.trim_start_matches('/').to_string());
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
