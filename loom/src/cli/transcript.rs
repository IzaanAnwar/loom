//! What loom reads from a Claude Code transcript (JSON lines): for a mistake record, one tool call and its result,
//! the context size the harness reported, and the instruction files and skills loaded before it; for `usage count`,
//! each API response's token usage and model; for a stop, its turn's tool calls, their results and its prompts' typed
//! text. Only those fields are parsed; assistant text, thinking and prompts are never stored, and a prompt is read
//! only to find a turn's start and an instruction that limits the work (held in memory for the check, then dropped).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use serde::Deserialize;
use serde_json::Value;

use crate::clock::Ts;
use crate::domain::model::TokenUsage;
use crate::domain::ops::mistake::TEXT_CAP;
use crate::domain::ops::principles::{self, Attempt, CHALLENGE_MARK, Turn};

const TAIL: u64 = 512 * 1024;
const INSTRUCTION_FILES: [&str; 5] = ["AGENTS.md", "CLAUDE.md", "CLAUDE.local.md", "SKILL.md", "MEMORY.md"];

/// The context the harness reported on an assistant message: input plus cache reads and writes.
fn context_tokens(v: &Value) -> Option<i64> {
    let u = v.pointer("/message/usage")?;
    let n = |k: &str| u.get(k).and_then(Value::as_i64).unwrap_or(0);
    let total = n("input_tokens") + n("cache_creation_input_tokens") + n("cache_read_input_tokens");
    (total > 0).then_some(total)
}

/// The newest context size and model in the transcript's tail.
pub fn tail_usage(path: &str) -> (Option<i64>, Option<String>) {
    let read = || -> Option<String> {
        let mut f = std::fs::File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).ok()?;
        Some(String::from_utf8_lossy(&buf).into_owned())
    };
    let Some(text) = read() else { return (None, None) };
    text.lines()
        .rev()
        .filter(|l| l.contains("\"usage\""))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find_map(|v| {
            let tokens = context_tokens(&v)?;
            Some((Some(tokens), v.pointer("/message/model").and_then(Value::as_str).map(str::to_string)))
        })
        .unwrap_or((None, None))
}

/// The fields of a transcript line `usage_between` reads; serde skips the rest (content above all) unparsed.
#[derive(Deserialize)]
struct UsageLine {
    timestamp: Option<String>,
    #[serde(rename = "requestId")]
    request_id: Option<String>,
    message: Option<UsageMessage>,
}

#[derive(Deserialize)]
struct UsageMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<ApiUsage>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct ApiUsage {
    input_tokens: i64,
    output_tokens: i64,
    cache_read_input_tokens: i64,
    cache_creation_input_tokens: i64,
}

/// The tokens of every API response in the transcript written in `[from, to]`. A response with several content
/// blocks is several lines carrying the same message id and usage; it counts once. The model is the one with the
/// most tokens.
pub fn usage_between(path: &str, from: Option<Ts>, to: Option<Ts>) -> std::io::Result<TokenUsage> {
    let f = std::fs::File::open(path)?;
    let mut by_message: HashMap<String, (ApiUsage, Option<String>)> = HashMap::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line?;
        if !line.contains("\"usage\"") {
            continue;
        }
        let Ok(UsageLine { timestamp, request_id, message: Some(m) }) = serde_json::from_str::<UsageLine>(&line) else {
            continue;
        };
        let Some(u) = m.usage else { continue };
        let at: Option<Ts> = timestamp.and_then(|t| t.parse().ok());
        if at.is_some_and(|t| from.is_some_and(|f| t < f) || to.is_some_and(|e| t > e)) {
            continue;
        }
        let id = m.id.or(request_id).unwrap_or_else(|| format!("line:{i}"));
        by_message.insert(id, (u, m.model.filter(|m| !m.starts_with('<'))));
    }
    let mut total = TokenUsage::default();
    let mut per_model: HashMap<String, i64> = HashMap::new();
    for (u, model) in by_message.into_values() {
        total.tokens_in += u.input_tokens;
        total.tokens_out += u.output_tokens;
        total.cache_read += u.cache_read_input_tokens;
        total.cache_write += u.cache_creation_input_tokens;
        if let Some(m) = model {
            *per_model.entry(m).or_default() +=
                u.input_tokens + u.output_tokens + u.cache_read_input_tokens + u.cache_creation_input_tokens;
        }
    }
    total.model = per_model.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0))).map(|(m, _)| m);
    Ok(total)
}

/// Instruction files a Read of `path` loads, as `instructions:<path>`.
pub fn instruction_file(path: &str) -> bool {
    INSTRUCTION_FILES.contains(&path.rsplit('/').next().unwrap_or(path))
}

/// One tool call as the transcript holds it.
#[derive(Debug, Default)]
pub struct Call {
    pub line: usize,
    pub tool: String,
    pub input: Value,
    pub at: Option<Ts>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    pub context_tokens: Option<i64>,
    pub is_error: Option<bool>,
    /// The result's text, cut to `TEXT_CAP` around the first `around` match when one is given.
    pub result: Option<String>,
    pub exit_code: Option<i64>,
    /// `instructions:<path>` and `skill:<name>`, in the order they were loaded before the call.
    pub loaded: Vec<String>,
}

fn push(loaded: &mut Vec<String>, item: String) {
    if !loaded.contains(&item) {
        loaded.push(item);
    }
}

fn result_text(part: &Value) -> String {
    match part.get("content") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(items)) => {
            items.iter().filter_map(|i| i.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")
        }
        _ => String::new(),
    }
}

/// `TEXT_CAP` bytes of `text`, starting a little before the first `around`, on character boundaries.
fn excerpt(text: &str, around: Option<&str>) -> String {
    let start = around.and_then(|a| text.find(a)).map_or(0, |at| at.saturating_sub(TEXT_CAP / 4));
    let mut start = start.min(text.len());
    while !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + TEXT_CAP).min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(&text[start..end]);
    if end < text.len() {
        out.push('…');
    }
    out
}

fn note_loaded(v: &Value, loaded: &mut Vec<String>) {
    if let Some(a) = v.get("attachment")
        && matches!(a.get("type").and_then(Value::as_str), Some("instructions" | "nested_memory"))
    {
        let files = a.get("files").and_then(Value::as_array).cloned().unwrap_or_else(|| vec![a.clone()]);
        for f in files {
            if let Some(p) = f.get("path").and_then(Value::as_str) {
                push(loaded, format!("instructions:{p}"));
            }
        }
    }
    let Some(parts) = v.pointer("/message/content").and_then(Value::as_array) else { return };
    for p in parts.iter().filter(|p| p.get("type").and_then(Value::as_str) == Some("tool_use")) {
        let input = p.get("input").cloned().unwrap_or(Value::Null);
        match p.get("name").and_then(Value::as_str) {
            Some("Skill") => {
                if let Some(s) = input.get("skill").and_then(Value::as_str) {
                    push(loaded, format!("skill:{s}"));
                }
            }
            Some("Read") => {
                if let Some(path) = input.get("file_path").and_then(Value::as_str).filter(|p| instruction_file(p)) {
                    push(loaded, format!("instructions:{path}"));
                }
            }
            _ => {}
        }
    }
}

/// A call moved to the background says where Claude Code writes its output; that file holds what it printed.
fn background_output(result: &str) -> Option<String> {
    let rest = result.split_once("Output is being written to: ")?.1;
    let path = rest.split_whitespace().next()?.trim_end_matches('.');
    std::fs::read_to_string(path).ok()
}

/// The tool call `tool_use_id` in the transcript at `path`, with its result and what was loaded before it. `None`
/// when the file has no such call.
pub fn find_call(path: &str, tool_use_id: &str, around: Option<&str>) -> std::io::Result<Option<Call>> {
    let f = std::fs::File::open(path)?;
    let mut call: Option<Call> = None;
    let mut loaded = Vec::new();
    for (i, line) in BufReader::new(f).lines().enumerate() {
        let line = line?;
        let mentions = line.contains(tool_use_id);
        let maybe_loaded = call.is_none()
            && (line.contains("\"Skill\"")
                || line.contains("\"instructions\"")
                || line.contains("nested_memory")
                || (line.contains("\"Read\"") && INSTRUCTION_FILES.iter().any(|f| line.contains(f))));
        if !mentions && !maybe_loaded {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        let parts = v.pointer("/message/content").and_then(Value::as_array).cloned().unwrap_or_default();
        if mentions
            && call.is_none()
            && let Some(p) = parts.iter().find(|p| {
                p.get("type").and_then(Value::as_str) == Some("tool_use")
                    && p.get("id").and_then(Value::as_str) == Some(tool_use_id)
            })
        {
            let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
            call = Some(Call {
                line: i + 1,
                tool: p.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                input: p.get("input").cloned().unwrap_or(Value::Null),
                at: s("timestamp").and_then(|t| t.parse().ok()),
                session_id: s("sessionId"),
                agent_id: s("agentId"),
                cwd: s("cwd"),
                git_branch: s("gitBranch"),
                context_tokens: context_tokens(&v),
                loaded: std::mem::take(&mut loaded),
                ..Default::default()
            });
            continue;
        }
        if let Some(c) = call.as_mut()
            && mentions
            && let Some(p) = parts.iter().find(|p| {
                p.get("type").and_then(Value::as_str) == Some("tool_result")
                    && p.get("tool_use_id").and_then(Value::as_str) == Some(tool_use_id)
            })
        {
            let text = result_text(p);
            let is_error = p.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            c.is_error = Some(is_error);
            c.exit_code = text
                .strip_prefix("Exit code ")
                .and_then(|r| r.split(|ch: char| !ch.is_ascii_digit()).next())
                .and_then(|n| n.parse().ok());
            let text = match background_output(&text) {
                Some(out) => format!("{text}\n--- background output ---\n{out}"),
                None => text,
            };
            c.result = Some(excerpt(&text, around));
            break;
        }
        if call.is_none() {
            note_loaded(&v, &mut loaded);
        }
    }
    Ok(call)
}

/// How far back a stop reads its own turn.
const TURN_TAIL: u64 = 2 * 1024 * 1024;

/// How much of a call's input and result the turn keeps for matching: the result's start and, past it, its end.
const ATTEMPT_TEXT: usize = 1500;

/// How much of a prompt's typed text the turn keeps.
const PROMPT_TEXT: usize = 8 * 1024;

/// The tool calls of a transcript's last turns, for `principles::stop_check`: since the `TRY_PROMPTS`th last prompt,
/// since the last stop block, and the last hand-back since the last prompt; and the typed text of those prompts and
/// of the first one read.
pub fn turn(path: &str) -> Option<Turn> {
    Some(turn_of(tail_text(path)?.lines()))
}

/// The last `TURN_TAIL` bytes of `path` as text, from its first whole line.
fn tail_text(path: &str) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(TURN_TAIL);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let skip = if from > 0 { text.find('\n').map_or(text.len(), |i| i + 1) } else { 0 };
    Some(text[skip..].to_string())
}

/// One prompt's span: when it came, its typed text and the calls made since.
#[derive(Default)]
struct Span {
    at: Option<Ts>,
    text: String,
    calls: Vec<Attempt>,
}

/// The spans of the latest `TRY_PROMPTS` prompts, oldest first, the first prompt read, and the turn it builds.
#[derive(Default)]
struct Spans {
    spans: std::collections::VecDeque<Span>,
    first: Option<String>,
    turn: Turn,
}

impl Spans {
    /// A new prompt: a new span, the oldest dropped past `TRY_PROMPTS`, and the turn's own state cleared.
    fn prompt(&mut self, text: &str, at: Option<Ts>) {
        let text: String = principles_typed(text).chars().take(PROMPT_TEXT).collect();
        if self.first.is_none() {
            self.first = Some(text.clone());
        }
        self.spans.push_back(Span { at, text, calls: Vec::new() });
        while self.spans.len() > principles::TRY_PROMPTS {
            self.spans.pop_front();
        }
        self.turn = Turn::default();
    }

    fn call(&mut self, a: Attempt) {
        if self.spans.is_empty() {
            self.spans.push_back(Span::default());
        }
        self.turn.since_block.push(a.clone());
        self.spans.back_mut().expect("a span").calls.push(a);
    }

    /// A stop block: the reply's own calls start here.
    fn block(&mut self, limit: bool) {
        self.turn.since_block.clear();
        self.turn.handback = None;
        self.turn.limit_block = Some(limit);
    }

    fn done(mut self) -> Turn {
        self.turn.since = self.spans.front().and_then(|s| s.at);
        let texts: Vec<String> = self.spans.iter().map(|s| s.text.clone()).collect();
        self.turn.prompts = self.first.into_iter().chain(texts).filter(|t| !t.trim().is_empty()).collect();
        self.turn.prompts.dedup();
        self.turn.attempts = self.spans.into_iter().flat_map(|s| s.calls).collect();
        self.turn
    }
}

/// A prompt as its writer typed it, machine and pasted blocks cut out; empty when it may not be typed at all, so text
/// no one typed never limits a claim.
fn principles_typed(prompt: &str) -> String {
    crate::domain::ops::prompt_answer::typed_text(prompt).unwrap_or_default()
}

/// When a transcript line was written, when it says.
fn line_time(v: &Value) -> Option<Ts> {
    v.get("timestamp").and_then(Value::as_str).and_then(|t| t.parse().ok())
}

/// The last turns of `lines` (transcript JSON lines, oldest first).
pub fn turn_of<'a>(lines: impl Iterator<Item = &'a str>) -> Turn {
    let mut s = Spans::default();
    let mut calls: HashMap<String, String> = HashMap::new();
    let mut handbacks: Vec<String> = Vec::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let kind = v.get("type").and_then(Value::as_str);
        let content = v.pointer("/message/content");
        match (kind, content) {
            (Some("assistant"), Some(Value::Array(parts))) => {
                for p in parts.iter().filter(|p| p.get("type").and_then(Value::as_str) == Some("tool_use")) {
                    let name = p.get("name").and_then(Value::as_str).unwrap_or_default();
                    let input = p.get("input").cloned().unwrap_or(Value::Null);
                    if name == "SubagentHandback" {
                        s.turn.handback = input.get("message").and_then(Value::as_str).map(str::to_string);
                        handbacks.extend(p.get("id").and_then(Value::as_str).map(str::to_string));
                        continue;
                    }
                    let what = call_text(name, &input);
                    // A proof of the claim is no attempt at it.
                    if what.contains("loom limit") {
                        continue;
                    }
                    if let Some(id) = p.get("id").and_then(Value::as_str) {
                        calls.insert(id.to_string(), what);
                    }
                }
            }
            (Some("user"), Some(Value::Array(parts)))
                if parts.iter().any(|p| p.get("type").and_then(Value::as_str) == Some("tool_result")) =>
            {
                for p in parts {
                    let id = p.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
                    // A hand-back loom refused was never delivered; refused as a limit challenge, it is a block.
                    if handbacks.iter().any(|h| h == id) {
                        let a = attempt_of(String::new(), p, ATTEMPT_TEXT);
                        match a.failed {
                            true => s.turn.refused = s.turn.handback.take(),
                            false => s.turn.refused = None,
                        }
                        if a.result.contains(CHALLENGE_MARK) {
                            s.turn.since_block.clear();
                            s.turn.limit_block = Some(true);
                        }
                        continue;
                    }
                    let Some(what) = calls.remove(id) else { continue };
                    s.call(attempt_of(what, p, ATTEMPT_TEXT));
                }
            }
            (Some("user"), Some(c)) if v.get("isMeta").and_then(Value::as_bool) != Some(true) => {
                let said = match c {
                    Value::String(s) => s.clone(),
                    Value::Array(parts) => parts
                        .iter()
                        .filter_map(|p| p.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                let said = said.trim_start();
                if said.starts_with("Stop hook feedback") || said.starts_with("SubagentStop hook feedback") {
                    s.block(said.contains(CHALLENGE_MARK));
                } else if !["<task-notification>", "[SYSTEM NOTIFICATION", "<system-reminder>"]
                    .iter()
                    .any(|m| said.starts_with(m))
                {
                    s.prompt(said, line_time(&v));
                }
            }
            _ => {}
        }
    }
    s.done()
}

/// Text Codex puts in a user message itself; none of it is a prompt.
const CODEX_INJECTED: &[&str] =
    &["# AGENTS.md", "<environment_context", "<user_instructions", "<skill>", "<turn_aborted", "<command_sessions"];

/// The turns of a Codex rollout's tail, in the shape `turn` gives a Claude Code transcript.
pub fn codex_turn(path: &str) -> Option<Turn> {
    Some(codex_turn_of(tail_text(path)?.lines()))
}

/// The last turns of a Codex rollout's `lines`: a user message is a prompt, or a stop block when it carries a
/// challenge; each call is paired with its output by `call_id`.
pub fn codex_turn_of<'a>(lines: impl Iterator<Item = &'a str>) -> Turn {
    let mut s = Spans::default();
    let mut calls: HashMap<String, String> = HashMap::new();
    for line in lines {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v.get("type").and_then(Value::as_str) != Some("response_item") {
            continue;
        }
        let p = v.get("payload").unwrap_or(&Value::Null);
        match p.get("type").and_then(Value::as_str) {
            Some("message") => {
                let role = p.get("role").and_then(Value::as_str);
                let text: String = p
                    .get("content")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n");
                // A hook's block comes back as `<hook_prompt …>`: ours when it carries the challenge, never a prompt.
                if role == Some("user") && text.trim_start().starts_with("<hook_prompt") {
                    s.block(text.contains(CHALLENGE_MARK));
                } else if text.contains(CHALLENGE_MARK) && role != Some("assistant") {
                    s.block(true);
                } else if role == Some("user") && !CODEX_INJECTED.iter().any(|i| text.trim_start().starts_with(i)) {
                    s.prompt(&text, line_time(&v));
                }
            }
            Some("function_call" | "custom_tool_call" | "local_shell_call") => {
                let name = p.get("name").and_then(Value::as_str).unwrap_or("shell");
                let what = format!("{name}: {}", codex_call_text(p));
                if what.contains("loom limit") {
                    continue;
                }
                if let Some(id) = p.get("call_id").and_then(Value::as_str) {
                    calls.insert(id.to_string(), what);
                }
            }
            Some("function_call_output" | "custom_tool_call_output" | "local_shell_call_output") => {
                let id = p.get("call_id").and_then(Value::as_str).unwrap_or_default();
                let Some(what) = calls.remove(id) else { continue };
                let out = crate::skills::codex_log::output_text(p.get("output").unwrap_or(&Value::Null));
                let failed = codex_failed(&out);
                s.call(Attempt { what, result: kept(&out, ATTEMPT_TEXT), failed });
            }
            _ => {}
        }
    }
    s.done()
}

/// What a Codex call acted on: its command, code, path, URL or query, never the title or reason it gave itself.
fn codex_call_text(p: &Value) -> String {
    const ACTED_ON: [&str; 8] = ["cmd", "command", "code", "path", "file_path", "url", "query", "pattern"];
    if let Some(args) = p.get("arguments").and_then(Value::as_str) {
        let Ok(v) = serde_json::from_str::<Value>(args) else { return args.chars().take(ATTEMPT_TEXT).collect() };
        let said: Vec<String> = ACTED_ON
            .iter()
            .filter_map(|k| match v.get(*k) {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Array(parts)) => Some(parts.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")),
                _ => None,
            })
            .map(|s| s.chars().take(ATTEMPT_TEXT).collect())
            .collect();
        return said.join(" ");
    }
    crate::skills::codex_log::call_text(p).0.chars().take(ATTEMPT_TEXT).collect()
}

/// Whether a Codex call's output says it failed: a non-zero exit code in any of the forms Codex writes, or a failed
/// or terminated script.
fn codex_failed(out: &str) -> bool {
    let nonzero = |mark: &str| {
        out.match_indices(mark).any(|(at, _)| {
            let rest = out[at + mark.len()..].trim_start_matches([' ', ':', '"']);
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            digits.parse::<i64>().is_ok_and(|n| n != 0)
        })
    };
    out.contains("Script failed")
        || out.contains("Script terminated")
        || ["exit_code", "Exit code", "exited with code"].iter().any(|m| nonzero(m))
}

/// The Codex rollout of session `id`: under `codex_dir`'s `sessions/YYYY/MM/DD` folders for the days around `now`
/// (they use local dates), its file name holding the id.
pub fn find_rollout(codex_dir: &std::path::Path, id: &str, now: Ts) -> Option<String> {
    let day = std::time::Duration::from_secs(86_400);
    let days = [now.plus(day), now, now.minus(day), now.minus(2 * day)];
    days.iter().map(|t| t.to_string()[..10].replace('-', "/")).find_map(|d| {
        let dir = std::fs::read_dir(codex_dir.join("sessions").join(d)).ok()?;
        dir.filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                name.starts_with("rollout-") && name.ends_with(".jsonl") && name.contains(id) && p.is_file()
            })
            .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
            .map(|p| p.display().to_string())
    })
}

/// A call's result as an attempt: the start of its text, failed when the harness says so or it exited non-zero.
fn attempt_of(what: String, part: &Value, cap: usize) -> Attempt {
    let text = result_text(part);
    let exit = text.strip_prefix("Exit code ").and_then(|r| r.split(|c: char| !c.is_ascii_digit()).next());
    let failed = part.get("is_error").and_then(Value::as_bool).unwrap_or(false)
        || exit.and_then(|n| n.parse::<i64>().ok()).is_some_and(|n| n != 0);
    Attempt { what, result: kept(&text, cap), failed }
}

/// About `cap` chars of `text`: its start and, when longer, its last fifth, where an error is often printed.
fn kept(text: &str, cap: usize) -> String {
    let n = text.chars().count();
    if n <= cap {
        return text.to_string();
    }
    let end = cap / 5;
    let head: String = text.chars().take(cap - end).collect();
    let tail: String = text.chars().skip(n - end).collect();
    format!("{head}\n…\n{tail}")
}

/// A call as the turn keeps it: the tool and the inputs that say what it did.
fn call_text(name: &str, input: &Value) -> String {
    // What the call acted on, never the words the agent wrote about it (a description, a subagent's prompt).
    let fields = ["command", "file_path", "path", "pattern", "url", "query", "skill"];
    let said: Vec<String> = fields
        .iter()
        .filter_map(|k| input.get(*k).and_then(Value::as_str))
        .map(|s| s.chars().take(ATTEMPT_TEXT).collect())
        .collect();
    format!("{name}: {}", said.join(" "))
}

/// How much of each transcript a proof's evidence is looked for in, from its end.
const EVIDENCE_TAIL: u64 = 8 * 1024 * 1024;

/// How much of a result a proof's evidence may come from.
const EVIDENCE_TEXT: usize = 16 * 1024;

/// Whether `evidence` (whitespace and case aside) is in the result of a call in `paths` that failed or is about
/// `claim`: a passing call on something else proves nothing. Each transcript is read from its tail.
pub fn result_holds(paths: &[String], evidence: &str, claim: &str) -> bool {
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let want = norm(evidence);
    if want.is_empty() {
        return false;
    }
    paths.iter().any(|path| {
        let Ok(mut f) = std::fs::File::open(path) else { return false };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        let from = len.saturating_sub(EVIDENCE_TAIL);
        let mut buf = Vec::new();
        if f.seek(SeekFrom::Start(from)).is_err() || f.read_to_end(&mut buf).is_err() {
            return false;
        }
        let text = String::from_utf8_lossy(&buf);
        let mut calls: HashMap<String, String> = HashMap::new();
        text.lines().skip(usize::from(from > 0)).any(|line| {
            let Ok(v) = serde_json::from_str::<Value>(line) else { return false };
            let parts = v.pointer("/message/content").and_then(Value::as_array).cloned().unwrap_or_default();
            parts.iter().any(|p| match p.get("type").and_then(Value::as_str) {
                Some("tool_use") => {
                    let what = call_text(p.get("name").and_then(Value::as_str).unwrap_or_default(), &p["input"]);
                    calls.extend(p.get("id").and_then(Value::as_str).map(|id| (id.to_string(), what)));
                    false
                }
                Some("tool_result") => {
                    let what = p.get("tool_use_id").and_then(Value::as_str).and_then(|id| calls.remove(id));
                    let a = attempt_of(what.unwrap_or_default(), p, EVIDENCE_TEXT);
                    a.backs(claim) && norm(&a.result).contains(&want)
                }
                _ => false,
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(lines: &[Value]) -> String {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("loom-transcript-{}-{n}.jsonl", std::process::id()));
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        std::fs::write(&path, text.join("\n")).unwrap();
        path.display().to_string()
    }

    #[test]
    fn a_call_with_its_result_and_what_was_loaded() {
        let path = write(&[
            serde_json::json!({"type": "attachment", "attachment": {"type": "instructions", "files": [
                {"path": "/r/app/CLAUDE.md", "type": "Project", "content": "secret rules"}]}}),
            serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "thinking", "thinking": "private"},
                {"type": "tool_use", "id": "t0", "name": "Skill", "input": {"skill": "loom-work"}}]}}),
            serde_json::json!({"type": "assistant", "sessionId": "s1", "cwd": "/r/app", "gitBranch": "main",
                "timestamp": "2026-11-05T10:00:00.000Z",
                "message": {"usage": {"input_tokens": 10, "cache_read_input_tokens": 90_000}, "content": [
                {"type": "text", "text": "I will run it"},
                {"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "loom lock run release:docs -- x"}}]}}),
            serde_json::json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t1", "is_error": true, "content": "Exit code 2\nunknown service docs"}]}}),
        ]);
        let c = find_call(&path, "t1", None).unwrap().unwrap();
        assert_eq!((c.line, c.tool.as_str()), (3, "Bash"));
        assert_eq!(c.input["command"], "loom lock run release:docs -- x");
        assert_eq!(c.context_tokens, Some(90_010));
        assert_eq!((c.is_error, c.exit_code), (Some(true), Some(2)));
        assert_eq!(c.result.as_deref(), Some("Exit code 2\nunknown service docs"));
        assert_eq!(c.loaded, vec!["instructions:/r/app/CLAUDE.md", "skill:loom-work"]);
        assert_eq!((c.session_id.as_deref(), c.git_branch.as_deref()), (Some("s1"), Some("main")));
        assert!(find_call(&path, "t9", None).unwrap().is_none());
        assert_eq!(tail_usage(&path).0, Some(90_010));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_background_call_carries_its_output_file() {
        let out = std::env::temp_dir().join(format!("loom-bg-{}.output", std::process::id()));
        std::fs::write(&out, "loom: release:docs: not a service\n").unwrap();
        let path = write(&[
            serde_json::json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "b1", "name": "Bash", "input": {"command": "loom lock run release:docs -- x"}}]}}),
            serde_json::json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "b1",
                "content": format!("Command running in background with ID: x. Output is being written to: {}. You will be notified", out.display())}]}}),
        ]);
        let c = find_call(&path, "b1", Some("not a service")).unwrap().unwrap();
        assert!(c.result.unwrap().contains("loom: release:docs: not a service"));
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(out);
    }

    #[test]
    fn usage_counts_each_response_once_inside_the_window() {
        let line = |id: &str, at: &str, model: &str, usage: Value| {
            serde_json::json!({"type": "assistant", "timestamp": at, "requestId": format!("req-{id}"),
                "message": {"id": id, "model": model, "usage": usage, "content": [{"type": "text", "text": "x"}]}})
        };
        let big = serde_json::json!({"input_tokens": 2, "output_tokens": 300, "cache_read_input_tokens": 40_000,
            "cache_creation_input_tokens": 500});
        let path = write(&[
            line("m0", "2026-11-05T09:00:00.000Z", "claude-opus-5-5", big.clone()),
            line("m1", "2026-11-05T10:00:00.000Z", "claude-sonnet-5-5", big.clone()),
            line("m1", "2026-11-05T10:00:01.000Z", "claude-sonnet-5-5", big.clone()),
            line("m1", "2026-11-05T10:00:02.000Z", "claude-sonnet-5-5", big.clone()),
            line(
                "m2",
                "2026-11-05T10:05:00.000Z",
                "claude-sonnet-5-5",
                serde_json::json!({"input_tokens": 1, "output_tokens": 20, "cache_read_input_tokens": 40_500}),
            ),
            line("m3", "2026-11-05T10:06:00.000Z", "<synthetic>", serde_json::json!({"input_tokens": 0})),
        ]);
        let from = Some("2026-11-05T09:30:00Z".parse().unwrap());
        let u = usage_between(&path, from, None).unwrap();
        assert_eq!((u.tokens_in, u.tokens_out, u.cache_read, u.cache_write), (3, 320, 80_500, 500));
        assert_eq!(u.model.as_deref(), Some("claude-sonnet-5-5"));
        let all = usage_between(&path, None, Some("2026-11-05T09:30:00Z".parse().unwrap())).unwrap();
        assert_eq!((all.tokens_out, all.model.as_deref()), (300, Some("claude-opus-5-5")));
        assert!(usage_between("/nonexistent/loom.jsonl", None, None).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn excerpt_centres_on_the_match() {
        let text = format!("{}React is not defined{}", "a".repeat(10_000), "b".repeat(10_000));
        let e = excerpt(&text, Some("React is not defined"));
        assert!(e.contains("React is not defined") && e.starts_with('…') && e.ends_with('…'));
        assert!(e.len() <= TEXT_CAP + 2 * '…'.len_utf8());
    }

    /// A turn starts at the owner's prompt; a stop block starts the reply's own calls and drops an older hand-back.
    #[test]
    fn a_turn_is_read_from_its_prompt_and_its_block() {
        use serde_json::json;
        let call = |id: &str, cmd: &str| {
            json!({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": cmd}}]}})
        };
        let result = |id: &str, out: &str, err: bool| {
            json!({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": id, "is_error": err, "content": out}]}})
        };
        let lines = [
            json!({"type": "user", "message": {"content": "first task"}}),
            call("a", "make old"),
            result("a", "Exit code 2\nold failure", true),
            json!({"type": "user", "message": {"content": "second task"}}),
            json!({"type": "user", "isMeta": true, "message": {"content": "a hook's note"}}),
            call("b", "xcodebuild test"),
            result("b", "Exit code 70\nSDK cannot be located", false),
            call("p", "loom limit prove \"x\""),
            result("p", "Exit code 2\nrefused", true),
            json!({"type": "assistant", "message": {"content": [
                {"type": "tool_use", "id": "h", "name": "SubagentHandback", "input": {"message": "old report"}}]}}),
            json!({"type": "user", "message": {"content": "Stop hook feedback:\nloom: try it"}}),
            call("c", "xcodebuild test again"),
            result("c", "TEST SUCCEEDED", false),
        ];
        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        let t = turn_of(text.iter().map(String::as_str));
        let whats: Vec<(&str, bool)> = t.attempts.iter().map(|a| (a.what.as_str(), a.failed)).collect();
        let want = [("Bash: make old", true), ("Bash: xcodebuild test", true), ("Bash: xcodebuild test again", false)];
        assert_eq!(whats, want, "the calls of the last prompts");
        assert_eq!(t.since_block.len(), 1);
        assert_eq!(t.handback, None, "the hand-back before the block was already read");
        let path = write(&lines);
        assert_eq!(turn(&path).unwrap().attempts.len(), 3);
        let _ = std::fs::remove_file(path);
        let more: Vec<String> = text
            .iter()
            .cloned()
            .chain(["p3", "p4"].iter().map(|p| json!({"type": "user", "message": {"content": p}}).to_string()))
            .collect();
        let t = turn_of(more.iter().map(String::as_str));
        assert_eq!(t.attempts.len(), 2, "a call more than three prompts back is out");
    }

    /// A Codex rollout reads as the same turn: prompts, calls paired with their outputs, and each output's exit.
    #[test]
    fn a_codex_rollout_reads_as_a_turn() {
        use serde_json::json;
        let item = |p: Value| json!({"type": "response_item", "payload": p}).to_string();
        let lines = [
            item(json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Fix it"}]})),
            item(
                json!({"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>"}]}),
            ),
            item(
                json!({"type": "function_call", "name": "exec_command", "arguments": "{\"cmd\":\"xcodebuild test\"}", "call_id": "a"}),
            ),
            item(
                json!({"type": "function_call_output", "call_id": "a", "output": "Process exited with code 70\nno SDK"}),
            ),
            item(json!({"type": "custom_tool_call", "name": "exec", "input": "cargo test", "call_id": "b"})),
            item(json!({"type": "custom_tool_call_output", "call_id": "b",
                "output": [{"type": "input_text", "text": "{\"exit_code\":0,\"output\":\"ok\"}"}]})),
        ];
        let js = json!({"title": "Selecting the iOS simulator", "code": "await tabs.list()"}).to_string();
        let lines: Vec<String> = lines
            .into_iter()
            .chain([
                item(json!({"type": "function_call", "name": "js", "arguments": js, "call_id": "c"})),
                item(json!({"type": "function_call_output", "call_id": "c", "output": "Script terminated"})),
                item(json!({"type": "local_shell_call", "call_id": "d", "action": {"command": ["make", "docs"]}})),
                item(json!({"type": "local_shell_call_output", "call_id": "d", "output": "ok"})),
                item(json!({"type": "message", "role": "user", "content": [{"type": "input_text",
                    "text": "<hook_prompt hook_run_id=\"h1\">Add the Needs you block.</hook_prompt>"}]})),
            ])
            .collect();
        let t = codex_turn_of(lines.iter().map(String::as_str));
        let whats: Vec<(&str, bool)> = t.attempts.iter().map(|a| (a.what.as_str(), a.failed)).collect();
        let want = [
            ("exec_command: xcodebuild test", true),
            ("exec: cargo test", false),
            ("js: await tabs.list()", true),
            ("shell: make docs", false),
        ];
        assert_eq!(whats, want, "a call's own title is no part of what it did");
        assert_eq!(t.prompts, ["Fix it"], "another hook's block is no prompt");
        assert_eq!(t.limit_block, Some(false), "and no limit block");
        assert!(codex_failed("{\"exit_code\":1}") && codex_failed("Exit code: 2") && !codex_failed("exit_code\":0"));
    }

    /// A long result keeps its start and its end, where the error usually is.
    #[test]
    fn a_long_result_keeps_its_end() {
        let out = format!("{}error: linker failed", "compiling crate\n".repeat(400));
        let kept = kept(&out, ATTEMPT_TEXT);
        assert!(kept.starts_with("compiling crate") && kept.ends_with("error: linker failed"), "{kept}");
        assert!(kept.chars().count() <= ATTEMPT_TEXT + 3);
    }

    /// The turn keeps the typed text and time of its prompts, the first one read too.
    #[test]
    fn a_turn_keeps_its_prompts_text_and_time() {
        use serde_json::json;
        let p =
            |text: &str, at: &str| json!({"type": "user", "timestamp": at, "message": {"content": text}}).to_string();
        let lines = [
            p("Build the lexer. Never merge.", "2026-12-24T01:00:00Z"),
            p("More", "2026-12-24T02:00:00Z"),
            p("<system-reminder>x</system-reminder>", "2026-12-24T02:30:00Z"),
            p("Again", "2026-12-24T03:00:00Z"),
            p("Wrap up <command-name>/x</command-name>", "2026-12-24T04:00:00Z"),
        ];
        let t = turn_of(lines.iter().map(String::as_str));
        assert_eq!(t.since.map(|t| t.to_string()), Some("2026-12-24T02:00:00.000Z".into()));
        assert_eq!(t.prompts[0], "Build the lexer. Never merge.", "the brief is kept past the window");
        assert_eq!(t.prompts, ["Build the lexer. Never merge.", "More", "Again"], "a slash command is no one's typing");
    }

    /// Only a regular file is a rollout: a pipe named like one is never opened.
    #[cfg(unix)]
    #[test]
    fn a_rollout_is_a_regular_file() {
        let dir = std::env::temp_dir().join(format!("loom-rollout-{}", std::process::id()));
        let now: Ts = "2026-12-24T12:00:00Z".parse().unwrap();
        let day = dir.join("sessions/2026/12/24");
        std::fs::create_dir_all(&day).unwrap();
        let pipe = day.join("rollout-2026-12-24T00-00-00-abc123.jsonl");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status().unwrap();
        assert!(made.success());
        assert_eq!(find_rollout(&dir, "abc123", now), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
