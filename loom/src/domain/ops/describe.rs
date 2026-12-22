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

/// Text with terminal escape sequences and control characters (other than line breaks) taken out.
fn strip_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                // A CSI sequence (`ESC [ ... final`) ends at its first letter; any other escape is one character.
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for d in chars.by_ref() {
                        if d.is_ascii_alphabetic() {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\n' => out.push('\n'),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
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
    let text = clean(text);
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

/// Openings of context a runtime or a hook adds to a conversation, not a person's or an agent's words.
const INJECTED: &[&str] = &[
    "<system-reminder>",
    "<environment_context>",
    "<user_instructions>",
    "<command-name>",
    "<command-message>",
    "<local-command-stdout>",
    "<task-notification>",
];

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
    let text = text.trim();
    if text.is_empty() || INJECTED.iter().any(|tag| text.starts_with(tag)) {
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
/// withheld. A Codex session asks Codex under its own home; a Claude session asks Claude under the
/// `session.describe_account` setting's account, else its own.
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
