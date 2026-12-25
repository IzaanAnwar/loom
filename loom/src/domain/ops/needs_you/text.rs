//! The hooks' "Needs you" text: what the owner has open that this session hasn't been told of, one short line each,
//! most blocking first. The list itself is the app's; the session only learns what changed (`fingerprint`).

use std::collections::BTreeSet;
use std::fmt::Write;

use super::{NeedsYou, Row, RowState};

/// The most bytes the hooks' Needs-you text takes.
pub const BLOCK_CAP: usize = 1024;

const HEAD: &str = "New on the owner's Needs you in the app (he sees it there: don't repeat it, ask it again or stop \
                    for it):";

/// How much of a row's words a line carries.
const WHAT: usize = 160;

fn state(row: &Row) -> &'static str {
    match row.state {
        RowState::Ready => "ready",
        RowState::OnHold => "hold",
        RowState::Confirm => "confirm",
        RowState::NotReady => "not_ready",
    }
}

/// A row as a fingerprint names it: its id and state.
fn key(row: &Row) -> String {
    format!("{}:{}", row.id, state(row))
}

fn clip(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", s[..i].trim_end()),
        None => s.to_string(),
    }
}

/// One row on one line: its id, what it is, and why it can't be answered yet.
fn line(row: &Row) -> String {
    let what = clip(&row.what, WHAT);
    let why = match row.state {
        RowState::OnHold => format!(" | on hold: {}", clip(row.hold.as_deref().unwrap_or(""), WHAT)),
        RowState::NotReady => format!(" | not ready: {}", clip(&row.missing.join("; "), WHAT)),
        RowState::Confirm => " | answered in chat, he confirms it in the app".to_string(),
        RowState::Ready => String::new(),
    };
    format!("[{}] {what}{why}", row.id)
}

/// The rows of `list` that `seen` (a fingerprint) lacks, in at most `cap` bytes. Empty when there is none.
pub fn block(list: &NeedsYou, seen: &str, cap: usize) -> String {
    let seen: BTreeSet<&str> = seen.split([',', '|']).collect();
    let fresh: Vec<&Row> = list.flat().filter(|r| !seen.contains(key(r).as_str())).collect();
    if fresh.is_empty() {
        return String::new();
    }
    let mut s = HEAD.to_string();
    for (shown, row) in fresh.iter().enumerate() {
        let l = line(row);
        let tail = format!("\n+{} more in the app", fresh.len() - shown);
        if s.len() + 1 + l.len() + tail.len() > cap {
            s.push_str(&tail);
            return s;
        }
        let _ = write!(s, "\n{l}");
    }
    s
}

/// What identifies the open list a session saw: each row's id and state, sorted, so a reorder alone is no change.
/// Empty with none.
pub fn fingerprint(list: &NeedsYou) -> String {
    let mut ids: Vec<String> = list.flat().map(key).collect();
    ids.sort();
    ids.join(",")
}
