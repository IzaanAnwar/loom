//! What the audit reads from Codex sessions (`<codex dir>/sessions/**/rollout-*.jsonl`, and archived ones; links in
//! the tree are not followed): the owner's prompts in an interactive session, and each SKILL.md that came into the
//! session. A `$name` mention attaches it to his turn. A command that names a SKILL.md brought it in only when the
//! command's output holds the skill's own text (`Catalog` checks): a read whose output was thrown away, failed or
//! came back empty, and a command that only names the file (`rm`, `cp`), brought nothing. A `codex exec` run's
//! prompt is another program's, not the owner's.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::history::{Log, Prompt, Session, Sessions, Use, UseHow, entries};
use crate::clock::Ts;
use crate::search::transcript::owner_words;

const LINE_CAP: usize = 2 * 1024 * 1024;
/// How deep the dated folders go (`sessions/2026/12/18/`).
const MAX_DEPTH: usize = 5;
/// How much of a command's output is kept to look for a skill's text in.
const SHOWN_CAP: usize = 64 * 1024;
/// Text Codex puts in the user's turn itself; none of it is the owner's words.
const INJECTED: &[&str] = &["# AGENTS.md", "<environment_context", "<user_instructions", "<skill>", "<turn_aborted"];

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
    for (p, t) in entries(dir) {
        if t.is_dir() && depth < MAX_DEPTH {
            walk(&p, depth + 1, out);
        } else if t.is_file() && p.extension().is_some_and(|x| x == "jsonl") {
            out.push(p);
        }
    }
}

pub fn read_all(codex_dir: &Path, since: Option<Ts>, sessions: &mut Sessions) {
    for path in rollouts(codex_dir) {
        let _ = read_one(codex_dir, &path, since, sessions);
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

fn read_one(codex_dir: &Path, path: &Path, since: Option<Ts>, sessions: &mut Sessions) -> std::io::Result<()> {
    let mut r = BufReader::with_capacity(256 * 1024, std::fs::File::open(path)?);
    let mut buf = Vec::new();
    let mut current: Option<Meta> = None;
    // The SKILL.md paths each call names, by call id, until its output comes back.
    let mut pending: HashMap<String, Vec<String>> = HashMap::new();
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
                let s = sessions.entry(m.id.clone()).or_insert_with(|| Session::new(&m.id, Log::Codex, codex_dir));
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

fn item(p: &Value, at: Ts, interactive: bool, s: &mut Session, pending: &mut HashMap<String, Vec<String>>) {
    match p.get("type").and_then(Value::as_str) {
        Some("message") => {
            let text = message_text(p);
            let user = p.get("role").and_then(Value::as_str) == Some("user");
            // A `$name` mention attaches the skill to the user's turn; the developer message only lists skills.
            if user && text.trim_start().starts_with("<skill>") {
                let attached =
                    skill_paths(&text).map(|skill| Use { at, skill: skill.to_string(), how: UseHow::Attached });
                s.uses.extend(attached);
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
            let (call, workdir) = call_text(p);
            let base = workdir.or_else(|| s.cwd.clone());
            let named: Vec<String> = skill_paths(&call).map(|path| absolute(path, base.as_deref())).collect();
            if let Some(id) = p.get("call_id").and_then(Value::as_str).filter(|_| !named.is_empty()) {
                pending.insert(id.to_string(), named);
            }
        }
        Some("function_call_output" | "custom_tool_call_output") => {
            let Some(id) = p.get("call_id").and_then(Value::as_str) else { return };
            let Some(named) = pending.remove(id) else { return };
            let shown = output_text(p.get("output").unwrap_or(&Value::Null));
            if shown.trim().is_empty() {
                return;
            }
            let shown: String = shown.chars().take(SHOWN_CAP).collect();
            let reads = named.into_iter().map(|skill| Use { at, skill, how: UseHow::Read { shown: shown.clone() } });
            s.uses.extend(reads);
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

/// A call's output as text, whichever shape Codex wrote it in.
pub(crate) fn output_text(output: &Value) -> String {
    match output {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts.iter().filter_map(|b| b.get("text").and_then(Value::as_str)).collect(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The call's command text, and the directory it ran in when the call says.
pub(crate) fn call_text(p: &Value) -> (String, Option<PathBuf>) {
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

/// `path` made absolute against `base` when written relative.
fn absolute(path: &str, base: Option<&Path>) -> String {
    if path.starts_with('/') || path.starts_with("~/") {
        return path.to_string();
    }
    base.map(|b| b.join(path).display().to_string()).unwrap_or_else(|| path.to_string())
}

/// Each `…/<name>/SKILL.md` path in `text`.
fn skill_paths(text: &str) -> impl Iterator<Item = &str> + '_ {
    text.match_indices("/SKILL.md").filter_map(move |(end, _)| {
        let start = text[..end].rfind(|c: char| c.is_whitespace() || "\"'`(<>=,".contains(c)).map_or(0, |i| i + 1);
        let path = &text[start..end + "/SKILL.md".len()];
        (path.len() > "/SKILL.md".len()).then_some(path)
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{absolute, skill_paths};

    #[test]
    fn finds_every_skill_file_a_command_names() {
        let cmd = "sed -n 1,200p /h/.codex/skills/alpha/SKILL.md && cat '/h/.agents/skills/beta/SKILL.md'";
        let got: Vec<&str> = skill_paths(cmd).collect();
        assert_eq!(got, ["/h/.codex/skills/alpha/SKILL.md", "/h/.agents/skills/beta/SKILL.md"]);
        let joined = absolute("skills/alpha/SKILL.md", Some(Path::new("/h/proj")));
        assert_eq!(Path::new(&joined), Path::new("/h/proj/skills/alpha/SKILL.md"), "{joined}");
    }
}
