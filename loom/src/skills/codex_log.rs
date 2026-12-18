//! What the audit reads from Codex sessions (`<codex dir>/sessions/**/rollout-*.jsonl`, and archived ones): the
//! owner's prompts in an interactive session, each tool call, and each SKILL.md that came into the session, read by a
//! command or attached by a `$name` mention. A `codex exec` run's prompt is another program's, not the owner's.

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
        item(v.get("payload").unwrap_or(&Value::Null), at, m.interactive, s);
    }
    Ok(())
}

fn item(p: &Value, at: Ts, interactive: bool, s: &mut Session) {
    match p.get("type").and_then(Value::as_str) {
        Some("message") => {
            let text = message_text(p);
            let user = p.get("role").and_then(Value::as_str) == Some("user");
            // A `$name` mention attaches the skill to the user's turn; the developer message only lists skills.
            if user && text.trim_start().starts_with("<skill>") {
                s.uses.extend(skill_paths(&text).map(|skill| Use { at, skill, how: UseHow::Path }));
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
            let call = call_text(p);
            s.uses.extend(skill_paths(&call).map(|skill| Use { at, skill, how: UseHow::Path }));
            if reverts_work(&call) {
                s.reverts.push(at);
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

fn call_text(p: &Value) -> String {
    for key in ["arguments", "input"] {
        if let Some(s) = p.get(key).and_then(Value::as_str) {
            return s.to_string();
        }
    }
    p.pointer("/action/command").map(|c| c.to_string()).unwrap_or_default()
}

/// Each `…/<name>/SKILL.md` path in `text`.
fn skill_paths(text: &str) -> impl Iterator<Item = String> + '_ {
    text.match_indices("/SKILL.md").filter_map(move |(end, _)| {
        let start = text[..end].rfind(|c: char| c.is_whitespace() || "\"'`(<>=,".contains(c)).map_or(0, |i| i + 1);
        let path = &text[start..end + "/SKILL.md".len()];
        (path.len() > "/SKILL.md".len()).then(|| path.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::skill_paths;

    #[test]
    fn finds_skill_paths_in_commands() {
        let cmd = r#"{"cmd":"sed -n 1,200p /h/.codex/skills/alpha/SKILL.md && cat '/h/.agents/skills/beta/SKILL.md'"}"#;
        let got: Vec<String> = skill_paths(cmd).collect();
        assert_eq!(got, ["/h/.codex/skills/alpha/SKILL.md", "/h/.agents/skills/beta/SKILL.md"]);
    }
}
