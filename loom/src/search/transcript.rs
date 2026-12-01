//! What search reads from a Claude Code transcript, and nothing else: in a main session, each prompt the owner typed
//! and each turn's final answer; in a subagent's, its final report. Each is its own doc, masked and capped, linked to
//! the session, the time and the items it names; a prompt and its answer are never stored together. Thinking, tool
//! calls, tool results, notifications and intermediate text are skipped, most of them unparsed.

use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;

use super::model::{Kind, NewChunk, NewDoc};
use super::sources::{Ctx, stored_chunks};
use super::text::clip;
use crate::clock::Ts;
use crate::domain::mask::withhold_lines;
use crate::store::search::RunSrc;

/// Answers and reports keep their first 4 KB; the rest stays in the transcript while it exists.
pub const ANSWER_CAP: usize = 4 * 1024;
const PROMPT_CAP: usize = 8 * 1024;
const PASTE_CAP: usize = 1500;
/// Lines longer than this are tool output or API blobs, skipped unparsed.
const LINE_CAP: usize = 2 * 1024 * 1024;
const TITLE_CHARS: usize = 70;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Log {
    /// `<session>.jsonl`: the owner's prompts and the turns' final answers.
    Main,
    /// `<session>/subagents/agent-<id>.jsonl`: the final report.
    Subagent,
}

/// Where a transcript was read to, and what it yielded.
#[derive(Debug, Default)]
pub struct Scan {
    pub docs: Vec<NewDoc>,
    pub done_off: i64,
    pub done_line: i64,
    /// Claude Code's `ai-title`s, newest last.
    pub titles: Vec<String>,
}

pub struct Source<'a> {
    pub path: &'a Path,
    pub log: Log,
    pub session_id: &'a str,
    pub agent_id: Option<&'a str>,
    pub run: Option<&'a RunSrc>,
    pub from_off: i64,
    pub from_line: i64,
    /// Nothing was written for a while: an open turn's last text is its answer.
    pub quiet: bool,
}

struct Candidate {
    off: i64,
    line: i64,
    text: String,
    at: String,
}

/// The line's top-level type from its head, unparsed: `user` and `ai-title` name it before the message, an
/// assistant line only after its content, so its message's role says it.
fn line_type(line: &[u8]) -> Option<&'static [u8]> {
    let head = &line[..line.len().min(1024)];
    if contains(head, b"\"role\":\"assistant\"") {
        Some(b"assistant")
    } else if contains(head, b"\"type\":\"user\"") {
        Some(b"user")
    } else if head.starts_with(b"{\"type\":\"ai-title\"") {
        Some(b"ai-title")
    } else {
        None
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn at_of(v: &Value) -> String {
    v.get("timestamp")
        .and_then(Value::as_str)
        .and_then(|t| t.parse::<Ts>().ok())
        .map(|t| t.to_string())
        .unwrap_or_default()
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

/// Removes `<tag …>…</tag>` blocks.
fn strip_blocks(s: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find(&open) {
        out.push_str(&rest[..a]);
        match rest[a..].find(&close) {
            Some(b) => rest = &rest[a + b + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The owner's own words in a prompt: reminders dropped, each pasted block cut to 1,500 chars, masked. None for
/// slash commands and shell escapes, which are not his prose.
pub fn owner_words(raw: &str) -> Option<String> {
    let t = raw.trim_start();
    if ["<command-", "<bash-", "<local-command-", "<task-notification", "<system-reminder>"]
        .iter()
        .any(|p| t.starts_with(p))
        && !t.starts_with("<pasted_content")
    {
        return None;
    }
    let s = strip_blocks(raw, "system-reminder");
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(a) = rest.find("<pasted_content") {
        out.push_str(&rest[..a]);
        let after = &rest[a..];
        let body_at = after.find('>').map(|p| p + 1).unwrap_or(after.len());
        let body = &after[body_at..];
        let end = body.find("</pasted_content").unwrap_or(body.len());
        let pasted = body[..end].trim();
        out.push_str(clip(pasted, PASTE_CAP));
        if pasted.len() > PASTE_CAP {
            out.push('…');
        }
        out.push('\n');
        rest = body[end..].find('>').map(|p| &body[end + p + 1..]).unwrap_or("");
    }
    out.push_str(rest);
    let words = out.trim();
    (!words.is_empty()).then(|| withhold_lines(clip(words, PROMPT_CAP)))
}

/// The first line that says something: Markdown marks off, and the "Needs you" header every answer to the owner
/// opens with skipped.
pub fn title_of(text: &str) -> String {
    let clean = |l: &str| l.trim().trim_start_matches(['#', '*', '-', '>', ' ']).replace("**", "").replace('`', "");
    let lines: Vec<String> = text.lines().map(clean).filter(|l| !l.trim().is_empty()).collect();
    let says = |l: &&String| {
        let lower = l.trim().to_ascii_lowercase();
        !(lower.starts_with("needs you") || lower == "none" || lower == "none." || lower == "owner needed: none")
    };
    let line = lines.iter().find(says).or(lines.first()).map(String::as_str).unwrap_or("");
    let line = line.trim();
    let mut out: String = line.chars().take(TITLE_CHARS).collect();
    if line.chars().count() > TITLE_CHARS {
        out.push('…');
    }
    out
}

fn base_doc(ctx: &Ctx, key: String, kind: Kind, target: String, title: String, body: &str, at: String) -> NewDoc {
    let mut refs = ctx.refs(body);
    refs.sort();
    refs.dedup();
    let work_id = refs.iter().find(|r| r.starts_with(&format!("{}-", ctx.cfg.work.prefix))).cloned();
    NewDoc {
        key,
        kind,
        target,
        title,
        work_id: if kind == Kind::Prompt || kind == Kind::Answer { None } else { work_id },
        session_id: None,
        repo: None,
        actor_id: None,
        at,
        chunks: stored_chunks(body),
        refs,
    }
}

fn prompt_doc(ctx: &Ctx, src: &Source, line: i64, words: &str, at: String) -> NewDoc {
    let mut d = base_doc(
        ctx,
        format!("prompt:{}:{line}", src.session_id),
        Kind::Prompt,
        format!("/sessions/{}", src.session_id),
        title_of(words),
        words,
        at,
    );
    d.session_id = Some(src.session_id.to_string());
    d.actor_id = Some(ctx.cfg.me.id.clone());
    d.refs.push(src.session_id.to_string());
    d
}

/// A final answer or report: its first 4 KB masked and stored, with where the rest is in the transcript.
fn answer_doc(ctx: &Ctx, src: &Source, c: &Candidate) -> NewDoc {
    let masked = withhold_lines(clip(c.text.trim(), ANSWER_CAP));
    let (key, kind, target, title, actor, work) = match (src.log, src.run) {
        (Log::Main, _) => (
            format!("answer:{}:{}", src.session_id, c.line),
            Kind::Answer,
            format!("/sessions/{}", src.session_id),
            title_of(&masked),
            "agent:main".to_string(),
            None,
        ),
        (Log::Subagent, run) => {
            let agent = src.agent_id.unwrap_or("");
            let kind_word = run.map(|r| r.kind.as_str()).unwrap_or("subagent");
            let work = run.and_then(|r| r.work_id.clone());
            let label = match &work {
                Some(w) => format!("{kind_word} report · {w} · {}", title_of(&masked)),
                None => format!("{kind_word} report · {}", title_of(&masked)),
            };
            let target = match run {
                Some(r) => format!("/runs/{}", r.id),
                None => format!("/sessions/{}", src.session_id),
            };
            (format!("report:{agent}"), Kind::Report, target, label, format!("agent:{kind_word}"), work)
        }
    };
    let mut d = base_doc(ctx, key, kind, target, title, &masked, c.at.clone());
    if work.is_some() {
        d.work_id = work;
    }
    d.session_id = Some(src.session_id.to_string());
    d.actor_id = Some(actor);
    d.refs.push(src.session_id.to_string());
    let pointer = |ch: &mut NewChunk| ch.src_line = Some(c.off);
    d.chunks.iter_mut().for_each(pointer);
    d
}

/// Reads `src.path` from `src.from_off`. An open turn's (or a running subagent's) last text is held back:
/// `done_off` stays on its line until the turn closes, so the next scan picks it up again.
pub fn scan(ctx: &Ctx, src: &Source) -> std::io::Result<Scan> {
    let mut f = std::fs::File::open(src.path)?;
    f.seek(SeekFrom::Start(src.from_off as u64))?;
    let mut r = BufReader::with_capacity(256 * 1024, f);
    let mut out = Scan { done_off: src.from_off, done_line: src.from_line, ..Default::default() };
    let (mut off, mut line_no) = (src.from_off, src.from_line);
    let mut cand: Option<Candidate> = None;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = r.read_until(b'\n', &mut buf)?;
        if n == 0 || buf.last() != Some(&b'\n') {
            break;
        }
        let this_off = off;
        off += n as i64;
        line_no += 1;
        if buf.len() > LINE_CAP {
            continue;
        }
        let Some(ty) = line_type(&buf) else { continue };
        match (src.log, ty) {
            (Log::Main, b"user") if contains(&buf, b"\"kind\":\"human\"") => {
                let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
                if v.pointer("/origin/kind").and_then(Value::as_str) != Some("human") {
                    continue;
                }
                if let Some(c) = cand.take() {
                    out.docs.push(answer_doc(ctx, src, &c));
                }
                let raw = texts(v.pointer("/message/content").unwrap_or(&Value::Null));
                if let Some(words) = owner_words(&raw) {
                    out.docs.push(prompt_doc(ctx, src, line_no, &words, at_of(&v)));
                }
            }
            (_, b"assistant") if contains(&buf, b"\"type\":\"text\"") || contains(&buf, b"SubagentHandback") => {
                let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
                let content = v.pointer("/message/content").unwrap_or(&Value::Null);
                let handback = content.as_array().and_then(|bs| {
                    bs.iter().find_map(|b| {
                        let tool = b.get("name").and_then(Value::as_str)?;
                        (b.get("type").and_then(Value::as_str) == Some("tool_use")
                            && tool.ends_with("SubagentHandback"))
                        .then(|| b.pointer("/input/message").and_then(Value::as_str).map(str::to_string))
                        .flatten()
                    })
                });
                if let (Log::Subagent, Some(report)) = (src.log, handback) {
                    let c = Candidate { off: this_off, line: line_no, text: report, at: at_of(&v) };
                    out.docs.push(answer_doc(ctx, src, &c));
                    cand = None;
                    continue;
                }
                let text = texts(content);
                if !text.trim().is_empty() {
                    cand = Some(Candidate { off: this_off, line: line_no, text, at: at_of(&v) });
                }
            }
            (Log::Main, b"ai-title") => {
                if let Ok(v) = serde_json::from_slice::<Value>(&buf)
                    && let Some(t) = v.get("aiTitle").or_else(|| v.get("title")).and_then(Value::as_str)
                {
                    out.titles.push(withhold_lines(t));
                }
            }
            _ => {}
        }
    }
    let closed = src.quiet || src.run.is_some_and(|r| r.ended);
    match cand {
        Some(c) if closed => {
            out.docs.push(answer_doc(ctx, src, &c));
            (out.done_off, out.done_line) = (off, line_no);
        }
        Some(c) => (out.done_off, out.done_line) = (c.off, c.line - 1),
        None => (out.done_off, out.done_line) = (off, line_no),
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_words_drop_reminders_and_cut_pastes() {
        assert_eq!(owner_words("<command-name>/clear</command-name>"), None);
        assert_eq!(owner_words("hi <system-reminder>x</system-reminder> there").as_deref(), Some("hi  there"));
        let paste = format!("look\n<pasted_content id=\"1\">{}</pasted_content id=\"1\">\nthanks", "p".repeat(3000));
        let w = owner_words(&paste).unwrap();
        assert!(w.starts_with("look\n") && w.ends_with("…\n\nthanks") && w.len() < 1600, "{}", w.len());
        assert_eq!(
            owner_words("the qa login\nuser -> Fake9!pass").as_deref(),
            Some("the qa login\n[withheld: looks like a login and password]")
        );
        assert_eq!(title_of("\n## Done: CER-1 shipped\nmore"), "Done: CER-1 shipped");
        assert_eq!(title_of("**Needs you:** nothing right now.\n\nCER-142 is merged"), "CER-142 is merged");
    }
}

/// CER-655: one message of a conversation as the board shows it around a search hit.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ChatLine {
    /// The transcript line it is on.
    pub line: i64,
    /// `you` (the owner's own words) or `agent`.
    pub who: &'static str,
    pub text: String,
    pub at: String,
}

/// A message's text as shown: secrets withheld, cut to this many characters.
const CHAT_CAP: usize = 2000;

/// CER-655: the owner's messages and the agent's text replies of a main transcript, `around` on each side of the
/// one on (or last before) line `at`; and that message's index in the list.
pub fn conversation(path: &std::path::Path, at: i64, around: usize) -> std::io::Result<(Vec<ChatLine>, Option<usize>)> {
    let r = BufReader::with_capacity(256 * 1024, std::fs::File::open(path)?);
    let mut all: Vec<ChatLine> = Vec::new();
    for (i, raw) in std::io::BufRead::split(r, b'\n').enumerate() {
        let buf = raw?;
        let line_no = i as i64 + 1;
        if buf.len() > LINE_CAP {
            continue;
        }
        let Some(ty) = line_type(&buf) else { continue };
        let Ok(v) = serde_json::from_slice::<Value>(&buf) else { continue };
        let content = v.pointer("/message/content").unwrap_or(&Value::Null);
        let (who, text) = match ty {
            b"user" if v.pointer("/origin/kind").and_then(Value::as_str) == Some("human") => {
                let Some(words) = owner_words(&texts(content)) else { continue };
                ("you", words)
            }
            b"assistant" => {
                let t = texts(content);
                if t.trim().is_empty() {
                    continue;
                }
                ("agent", t)
            }
            _ => continue,
        };
        let text = withhold_lines(clip(text.trim(), CHAT_CAP));
        all.push(ChatLine { line: line_no, who, text, at: at_of(&v) });
    }
    let focus = all.iter().rposition(|c| c.line <= at);
    let Some(f) = focus else { return Ok((all.into_iter().take(around * 2 + 1).collect(), None)) };
    let start = f.saturating_sub(around);
    let end = (f + around + 1).min(all.len());
    Ok((all[start..end].to_vec(), Some(f - start)))
}

/// CER-655: the Claude account folder a transcript lives in (`~/.claude-work` for
/// `~/.claude-work/projects/<project>/<session>.jsonl`).
pub fn account_dir(path: &std::path::Path) -> Option<std::path::PathBuf> {
    path.ancestors().find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".claude"))).map(|p| p.to_path_buf())
}

#[cfg(test)]
mod chat_tests {
    use super::*;

    #[test]
    fn a_conversation_is_read_around_the_message_with_its_account() {
        let dir = std::env::temp_dir().join(format!("loom-chat-{}", std::process::id()));
        let file = dir.join(".claude-work/projects/-w-acme/s1.jsonl");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let human = |t: &str, at: &str| {
            format!(
                r#"{{"type":"user","origin":{{"kind":"human"}},"timestamp":"{at}","message":{{"role":"user","content":"{t}"}}}}"#
            )
        };
        let agent = |t: &str, at: &str| {
            format!(
                r#"{{"type":"assistant","timestamp":"{at}","message":{{"role":"assistant","content":[{{"type":"text","text":"{t}"}}]}}}}"#
            )
        };
        let lines = [
            human("first question", "2026-11-30T10:00:00Z"),
            agent("first reply", "2026-11-30T10:00:05Z"),
            human("what is status", "2026-11-30T11:00:00Z"),
            agent("CER-12 is in review, CI green.", "2026-11-30T11:00:09Z"),
            human("thanks", "2026-11-30T11:05:00Z"),
        ];
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let (chat, focus) = conversation(&file, 3, 1).unwrap();
        assert_eq!(focus, Some(1));
        assert_eq!(chat.iter().map(|c| (c.who, c.text.as_str())).collect::<Vec<_>>(), vec![
            ("agent", "first reply"),
            ("you", "what is status"),
            ("agent", "CER-12 is in review, CI green.")
        ]);
        assert_eq!(chat[1].line, 3);
        assert_eq!(account_dir(&file), Some(dir.join(".claude-work")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
