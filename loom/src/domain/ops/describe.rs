//! A session's description: one or two lines on what it is on now. Until someone writes one, loom says what its
//! record says. A refresh asks the session's own runtime about its transcript tail, items and handoffs, with
//! secrets withheld; only the answer is kept (`session.described`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::runtime::{self, Runtime};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, RunQuery, Tx};

use super::resume::Resume;
use super::{Ctx, emit};

/// The longest description kept, in characters.
pub const MAX_CHARS: usize = 280;
/// The transcript tail a refresh reads, in characters.
pub const TAIL_CHARS: usize = 8_000;
/// Items named in loom's own description before it counts the rest.
const INITIAL_IDS: usize = 4;
/// Bytes read from the end of a transcript to find that tail.
const TAIL_BYTES: u64 = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Description {
    pub text: String,
    /// `loom` (from its record, never written), `model`, `owner` or `agent`.
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Ts>,
    /// The items it is on now.
    pub items: Vec<String>,
    /// Its items changed since the description was written.
    pub stale: bool,
}

/// The open items a session is on: the ones it claims, and its session run's item.
pub fn items(r: &dyn Reader, sid: &str) -> Result<Vec<WorkRef>> {
    let mut ids: Vec<String> =
        r.claims(Some(sid))?.into_iter().filter(|c| c.kind == ClaimKind::Work).map(|c| c.target).collect();
    let main = r.runs(&RunQuery {
        session_id: Some(sid.to_string()),
        kind: Some(RunKind::Session),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    ids.extend(main.into_iter().filter_map(|run| run.work_id));
    let mut out: Vec<WorkRef> = Vec::new();
    for id in ids {
        if out.iter().any(|w| w.id == id) {
            continue;
        }
        if let Some(w) = r.work(&id)?.filter(|w| !matches!(w.state, WorkState::Done | WorkState::Cancelled)) {
            out.push(WorkRef::from(&w));
        }
    }
    Ok(out)
}

/// What loom's record says a session is on, before anyone describes it.
pub fn initial(s: &Session, items: &[WorkRef]) -> String {
    if items.is_empty() {
        let folder = s.cwd.as_deref().and_then(|c| Path::new(c).file_name()).map(|f| f.to_string_lossy().into_owned());
        return match folder {
            Some(f) => format!("In {f}; on no item yet."),
            None => "On no item yet.".to_string(),
        };
    }
    if let [w] = items {
        return clean(&format!("On {} ({}).", w.id, w.title));
    }
    let ids: Vec<&str> = items.iter().take(INITIAL_IDS).map(|w| w.id.as_str()).collect();
    match items.len() - ids.len() {
        0 => format!("On {}.", ids.join(", ")),
        more => format!("On {} and {more} more.", ids.join(", ")),
    }
}

/// The session's description now: the newest written one, else loom's own from its record.
pub fn current(r: &dyn Reader, s: &Session) -> Result<Description> {
    let on = items(r, &s.id)?;
    let ids: Vec<String> = on.iter().map(|w| w.id.clone()).collect();
    Ok(match last(r, &s.id)? {
        Some(e) => {
            let then: Vec<String> = e.data["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            Description {
                text: e.data["text"].as_str().unwrap_or_default().to_string(),
                by: e.data["by"].as_str().unwrap_or("agent").to_string(),
                at: Some(e.ts),
                stale: !same_items(&then, &ids),
                items: ids,
            }
        }
        None => Description { text: initial(s, &on), by: "loom".into(), at: None, items: ids, stale: false },
    })
}

/// Whether two item lists hold the same items, in any order.
fn same_items(a: &[String], b: &[String]) -> bool {
    let (mut a, mut b) = (a.to_vec(), b.to_vec());
    a.sort();
    b.sort();
    a == b
}

/// The newest written description of a session, if any.
pub fn written(r: &dyn Reader, sid: &str) -> Result<Option<String>> {
    Ok(last(r, sid)?.and_then(|e| e.data["text"].as_str().map(str::to_string)))
}

fn last(r: &dyn Reader, sid: &str) -> Result<Option<Event>> {
    let q = EventQuery {
        kinds: vec![ty::SESSION_DESCRIBED.into()],
        subject: Some(sid.to_string()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.pop())
}

/// A description as kept: trimmed, at most two lines and `MAX_CHARS` characters.
pub fn clean(text: &str) -> String {
    let plain = strip_escapes(text);
    let lines: Vec<&str> = plain.lines().map(str::trim).filter(|l| !l.is_empty()).take(2).collect();
    let joined = lines.join("\n");
    match joined.char_indices().nth(MAX_CHARS) {
        Some((at, _)) => format!("{}…", joined[..at].trim_end()),
        None => joined,
    }
}

/// A terminal sequence whose body is skipped: CSI ends at its final byte, the string kinds (OSC, DCS and the like)
/// at BEL or ST.
enum Sequence {
    Csi,
    Text,
}

/// Text with terminal escape sequences and control characters (other than line breaks) taken out.
fn strip_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let seq = match c {
            '\u{1b}' => match chars.next() {
                Some('[') => Sequence::Csi,
                Some(']' | 'P' | 'X' | '^' | '_') => Sequence::Text,
                _ => continue,
            },
            '\u{9b}' => Sequence::Csi,
            '\u{90}' | '\u{98}' | '\u{9d}' | '\u{9e}' | '\u{9f}' => Sequence::Text,
            '\n' => {
                out.push('\n');
                continue;
            }
            c if c.is_control() => continue,
            c => {
                out.push(c);
                continue;
            }
        };
        skip_sequence(&mut chars, seq);
    }
    out
}

fn skip_sequence(chars: &mut std::iter::Peekable<std::str::Chars>, seq: Sequence) {
    while let Some(d) = chars.next() {
        match seq {
            Sequence::Csi if ('\u{40}'..='\u{7e}').contains(&d) => return,
            Sequence::Text if d == '\u{7}' || d == '\u{9c}' => return,
            Sequence::Text if d == '\u{1b}' && chars.peek() == Some(&'\\') => {
                chars.next();
                return;
            }
            _ => {}
        }
    }
}

/// Refuses a writer other than the owner or the session itself, and an agent over the owner's words.
pub fn may_write(r: &dyn Reader, ctx: &Ctx, sid: &str) -> Result<()> {
    if ctx.is_human() {
        return Ok(());
    }
    if ctx.session_id.as_deref() != Some(sid) {
        return Err(Error::refused("a session describes only itself; the owner describes any session"));
    }
    if last(r, sid)?.is_some_and(|e| e.data["by"] == "owner") {
        return Err(Error::refused("the owner wrote this session's description; only the owner changes it"));
    }
    Ok(())
}

/// Writes a session's description; `by` is `model` for a refresh, else it is the caller's own words.
pub fn set(tx: &mut dyn Tx, ctx: &Ctx, sid: &str, text: &str, by: &str) -> Result<Description> {
    let s = tx.session(sid)?.ok_or_else(|| Error::not_found("session", sid))?;
    may_write(&*tx, ctx, sid)?;
    // Masked before the cut, so a token crossing it is caught whole, and after, on exactly what is kept.
    let unmasked = crate::domain::mask::withhold_lines(&strip_escapes(text));
    let text = crate::domain::mask::withhold_lines(&clean(&unmasked));
    if text.is_empty() {
        return Err(Error::usage("a description needs some words"));
    }
    let by = match by {
        "model" => "model",
        _ if ctx.is_human() => "owner",
        _ => "agent",
    };
    let ids: Vec<String> = items(&*tx, sid)?.into_iter().map(|w| w.id).collect();
    emit(
        tx,
        ctx,
        ctx.event(ty::SESSION_DESCRIBED)
            .session(Some(sid))
            .subject(sid)
            .data(json!({"text": text, "by": by, "items": ids})),
    )?;
    current(&*tx, &s)
}

/// Tags whose blocks a runtime or a hook adds to a conversation, or that hold `!` shell input and output: never a
/// person's or an agent's words.
const INJECTED: &[&str] = &[
    "system-reminder",
    "environment_context",
    "user_instructions",
    "command-name",
    "command-message",
    "command-args",
    "local-command-stdout",
    "local-command-stderr",
    "local-command-caveat",
    "task-notification",
    "bash-input",
    "bash-stdout",
    "bash-stderr",
    "user-prompt-submit-hook",
    "user_shell_command",
    "turn_aborted",
    "subagent_notification",
    "skill",
    "collaboration_mode",
    "model_switch",
    "INSTRUCTIONS",
];

/// `text` with every injected block taken out; a block left open runs to the end.
fn without_injected(text: &str) -> String {
    let mut out = text.to_string();
    for tag in INJECTED {
        let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
        let mut from = 0;
        while let Some(at) = out[from..].find(&open).map(|i| from + i) {
            let next = out[at + open.len()..].chars().next();
            if !matches!(next, Some('>' | ' ' | '\n')) {
                from = at + open.len();
                continue;
            }
            let end = out[at..].find(&close).map_or(out.len(), |i| at + i + close.len());
            out.replace_range(at..end, "");
            from = at;
        }
    }
    out
}

/// One transcript line's words as `(who, text)`, from Claude Code or Codex; tool traffic and injected context are
/// left out.
fn message(line: &str) -> Option<(&'static str, String)> {
    let v: Value = serde_json::from_str(line).ok()?;
    let (role, content) = match v["type"].as_str()? {
        "user" | "assistant" => (v["message"]["role"].as_str()?, &v["message"]["content"]),
        "response_item" if v["payload"]["type"] == "message" => {
            (v["payload"]["role"].as_str()?, &v["payload"]["content"])
        }
        _ => return None,
    };
    let who = match role {
        "user" => "Person",
        "assistant" => "Agent",
        _ => return None,
    };
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| matches!(p["type"].as_str(), Some("text" | "input_text" | "output_text")))
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    let text = without_injected(&text);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some((who, text.to_string()))
}

/// The newest messages of a transcript that fit in `max` characters, oldest first, each `Person:` or `Agent:`.
pub fn tail(path: &Path, max: usize) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))?;
    let mut raw = Vec::new();
    file.read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw);
    let mut out: Vec<String> = Vec::new();
    let mut used = 0;
    for line in text.lines().rev() {
        let Some((who, words)) = message(line) else { continue };
        let words: String = words.chars().take(1_500).collect();
        let entry = format!("{who}: {words}");
        if used + entry.len() > max {
            break;
        }
        used += entry.len() + 1;
        out.push(entry);
    }
    out.reverse();
    Ok(out.join("\n"))
}

/// The model's question: the session's items with their handoff notes, then its transcript tail.
pub fn prompt(items: &[(WorkRef, Option<String>)], tail: &str) -> String {
    let mut p = String::from(
        "Describe in one or two short lines what this coding-agent session is working on now and what it waits on, \
         if anything. Plain words, present tense, no preamble, no quotes, at most 200 characters. Name its work \
         items by id when it has any. Judge by the newest messages: the first request may be out of date.\n\n",
    );
    if items.is_empty() {
        p.push_str("Work items: none.\n");
    }
    for (w, handoff) in items {
        p.push_str(&format!("Work item {}: {}\n", w.id, w.title));
        if let Some(h) = handoff.as_deref().filter(|h| !h.trim().is_empty()) {
            let h: String = h.chars().take(1_200).collect();
            p.push_str(&format!("Its handoff note: {h}\n"));
        }
    }
    p.push_str("\nThe session's newest messages, oldest first:\n");
    p.push_str(if tail.is_empty() { "(none found)" } else { tail });
    p.push('\n');
    p
}

/// What a refresh asks, and whom: the session's own runtime under an account folder (`None`: its default).
pub struct Request {
    pub prompt: String,
    pub runtime: Runtime,
    pub account: Option<PathBuf>,
}

/// Builds the refresh request for `session` from its items, their handoffs and its transcript tail, secrets
/// withheld, asked of Claude under the `session.describe_account` setting's account, else the session's own.
pub fn request(r: &dyn Reader, cfg: &crate::config::Config, session: &Resume, home: &Path) -> Result<Request> {
    let mut on = Vec::new();
    for w in items(r, &session.session_id)? {
        let note = super::handoff::get(r, &w.id)?.map(|h| crate::domain::mask::withhold_lines(&h.body_md));
        on.push((w, note));
    }
    let tail = match session.transcript.as_deref().map(Path::new).filter(|p| p.is_file()) {
        Some(p) => crate::domain::mask::withhold_lines(&tail(p, TAIL_CHARS)?),
        None => String::new(),
    };
    let rt = Runtime::by_process(&session.runtime).unwrap_or(runtime::CLAUDE_CODE);
    let paying = super::settings::get(r, cfg, "session.describe_account")?;
    let chosen = Some(paying.trim()).filter(|a| !a.is_empty() && rt == runtime::CLAUDE_CODE).map(str::to_string);
    let account = chosen.or(session.account.clone()).filter(|a| a != rt.home_dir()).map(|a| home.join(a));
    Ok(Request { prompt: prompt(&on, &tail), runtime: rt, account })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Option<String> {
        let line = json!({"type": "user", "message": {"role": "user", "content": text}}).to_string();
        message(&line).map(|(_, words)| words)
    }

    /// Item lists match in any order, and a repeated id is not the same list.
    #[test]
    fn item_lists_compare_in_any_order() {
        let v = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(same_items(&v(&["A-1", "B-2"]), &v(&["B-2", "A-1"])));
        assert!(!same_items(&v(&["A-1", "A-1", "B-2"]), &v(&["A-1", "B-2", "B-2"])));
        assert!(!same_items(&v(&["A-1"]), &v(&["A-1", "A-1"])));
    }

    /// CSI, OSC, 8-bit sequences, bells and a lone escape at the end leave only the words.
    #[test]
    fn every_terminal_sequence_is_stripped() {
        assert_eq!(strip_escapes("\u{1b}[2J\u{1b}[31;1mred\u{1b}[0m"), "red");
        assert_eq!(strip_escapes("\u{1b}]0;window title\u{7}after"), "after");
        assert_eq!(strip_escapes("\u{1b}]8;;https://x.test\u{1b}\\link\u{1b}]8;;\u{1b}\\"), "link");
        assert_eq!(strip_escapes("\u{9b}31mred\u{9d}0;title\u{9c}"), "red");
        assert_eq!(strip_escapes("\u{1b}Pq#0\u{1b}\\ok"), "ok");
        assert_eq!(strip_escapes("one\u{7}\ntwo\u{1b}"), "one\ntwo");
    }

    /// Each injected block is left out, alone or inside a person's words, with or without attributes.
    #[test]
    fn each_injected_block_is_left_out() {
        for tag in INJECTED {
            assert_eq!(said(&format!("<{tag}>machine api password hunter2</{tag}>")), None, "{tag}");
            let mixed = format!("Build the list\n<{tag} id=\"1\">secret-value</{tag}>\nthen ship");
            assert_eq!(said(&mixed).as_deref(), Some("Build the list\n\nthen ship"), "{tag}");
            assert_eq!(said(&format!("Keep this <{tag}>cut to the end")).as_deref(), Some("Keep this"), "{tag}");
        }
        assert_eq!(
            said("<bash-inputs> is not a tag loom knows").as_deref(),
            Some("<bash-inputs> is not a tag loom knows")
        );
    }

    /// A description keeps two lines and is cut at the character limit with an ellipsis.
    #[test]
    fn a_description_is_cut_at_the_limit() {
        let long = "a".repeat(MAX_CHARS + 20);
        let kept = clean(&long);
        assert_eq!(kept.chars().count(), MAX_CHARS + 1);
        assert!(kept.ends_with('…'));
        assert_eq!(clean("one\n\n two \nthree"), "one\ntwo");
    }
}
