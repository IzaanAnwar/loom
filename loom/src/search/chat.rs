//! A search hit that lands in its conversation: the messages around one transcript line, and the command that
//! reopens the session in a terminal. The board's `/api/search/chat` and the app's `search.chat` both answer it.

use std::path::{Path, PathBuf};

use serde::Serialize;

use super::transcript::{self, ChatLine};
use crate::domain::ops;
use crate::error::{Error, Result};
use crate::store::search::SearchDb;

/// Messages shown on each side of the hit.
const AROUND: usize = 6;

#[derive(Debug, Serialize)]
pub struct ChatView {
    pub session_id: String,
    pub session: Option<String>,
    pub lines: Vec<ChatLine>,
    /// The hit's index in `lines`.
    pub focus: Option<usize>,
    /// The Claude account folder the transcript is in, and the command that reopens the chat in a terminal there.
    pub account: Option<String>,
    pub resume: String,
}

/// A session id as transcripts name it; anything else is refused before it reaches a path.
pub fn check_session(sid: &str) -> Result<()> {
    if sid.is_empty() || !sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(Error::usage("session is a session id"));
    }
    Ok(())
}

/// The transcript the index read for session `sid`, while it is still there, and the session's name.
pub fn transcript_of(db: &SearchDb, sid: &str) -> Result<(PathBuf, Option<String>)> {
    check_session(sid)?;
    let path = db.source_ending(&format!("{sid}.jsonl"))?.map(PathBuf::from).filter(|p| p.exists());
    let path = path.ok_or_else(|| Error::not_found("transcript of session", sid))?;
    Ok((path, db.session_names()?.remove(sid)))
}

/// The conversation around transcript line `at`; `cwd` is the session's working folder, where resume runs.
pub fn view(path: &Path, sid: &str, session: Option<String>, at: i64, cwd: Option<&str>) -> Result<ChatView> {
    let (lines, focus) = transcript::conversation(path, at, AROUND).map_err(Error::from)?;
    let account = transcript::account_dir(path);
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let config = account.as_ref().filter(|a| home.as_ref().is_none_or(|h| *a != &h.join(".claude")));
    // Every word quoted for the shell it is pasted into.
    let dir = config.map(|a| ops::reach::home_word(a, home.as_deref()));
    let resume = ops::reach::resume_line(
        cwd,
        dir.as_deref().map(|d| ("CLAUDE_CONFIG_DIR", d)),
        "claude --resume ".into(),
        sid,
    );
    Ok(ChatView {
        session_id: sid.to_string(),
        session,
        lines,
        focus,
        account: account.map(|a| tilde(&a, home.as_deref())),
        resume,
    })
}

/// A path under the home folder written from `~` (the shell expands it, and the page names no home folder).
fn tilde(p: &Path, home: Option<&Path>) -> String {
    match home.and_then(|h| p.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}
