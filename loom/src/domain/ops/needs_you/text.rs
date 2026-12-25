//! The hooks' "Needs you" text: only open rows, one line each, most blocking first, about 2 KB at most with a count of
//! the rest. The hooks send it only when the list changed since the session last saw it (`fingerprint`).

use std::fmt::Write;

use super::{NeedsYou, Row, RowState};

/// The most bytes the hooks' Needs-you text takes.
pub const BLOCK_CAP: usize = 2048;

const HEAD: &str = "Needs you changed. Start your reply with this list for the owner, one line each, in this order, \
                    and ask each decision with AskUserQuestion (recommended option first). A row with buttons is done \
                    with its button on Needs you in the app, never with a command.";

/// One row on one line: what to do, how long, what it unblocks, what waiting costs, and its state or answers.
fn line(row: &Row) -> String {
    let mut s = format!("[{}] {}", row.id, row.what);
    if let Some(m) = row.minutes {
        let _ = write!(s, " | {m} min");
    }
    let _ = write!(s, " | unblocks: {} | if it waits: {}", row.unblocks, row.if_waits);
    match row.state {
        RowState::OnHold => {
            let _ = write!(s, " | on hold: {}", row.hold.as_deref().unwrap_or(""));
        }
        RowState::NotReady => {
            let _ = write!(s, " | not ready: {}", row.missing.join("; "));
        }
        RowState::Confirm => {
            let _ =
                write!(s, " | answered in chat \"{}\": confirm on Needs you", row.chat_answer.as_deref().unwrap_or(""));
        }
        RowState::Ready => {
            let labels: Vec<&str> = row.actions.iter().map(|a| a.label.as_str()).collect();
            if !labels.is_empty() {
                let _ = write!(s, " | buttons: {}", labels.join(" / "));
            }
        }
    }
    s
}

/// The numbered lines, a nested row under its row with what it waits on.
fn lines(list: &NeedsYou) -> Vec<String> {
    let mut out = Vec::new();
    for (i, top) in list.rows.iter().enumerate() {
        out.push(format!("{}. {}", i + 1, line(top)));
        nested(top, &mut out);
    }
    out
}

/// The rows waiting on `top` and the asks folded into it by subject, each on its own line: every ask the count
/// includes is relayed.
fn nested(top: &Row, out: &mut Vec<String>) {
    for child in &top.under {
        out.push(format!("   after {}: {}", child.after.as_deref().unwrap_or(&top.id), line(child)));
        nested(child, out);
    }
    for same in &top.same {
        out.push(format!("   same subject as {}: {}", top.id, line(same)));
        nested(same, out);
    }
}

/// The text for `list`, at most `cap` bytes: the head, then whole lines while they fit, then how many are left. Empty
/// when nothing needs the owner.
pub fn block(list: &NeedsYou, cap: usize) -> String {
    let all = lines(list);
    if all.is_empty() {
        return String::new();
    }
    let mut s = format!("{HEAD} {} open:", list.count);
    for (shown, l) in all.iter().enumerate() {
        let left = all.len() - shown;
        let tail = format!("\n… {left} more on the board");
        let room = cap.saturating_sub(tail.len());
        if s.len() + 1 + l.len() > room {
            let mut cut = l.clone();
            // A first line too long for the cap is cut, never dropped.
            // The line break and the ellipsis take 4 bytes.
            if shown == 0 && s.len() + 4 < room {
                let mut end = room - s.len() - 4;
                while !cut.is_char_boundary(end) {
                    end -= 1;
                }
                cut.truncate(end);
                s.push('\n');
                s.push_str(&cut);
                s.push('…');
                if left > 1 {
                    let _ = write!(s, "\n… {} more on the board", left - 1);
                }
                return s;
            }
            s.push_str(&tail);
            return s;
        }
        s.push('\n');
        s.push_str(l);
    }
    s
}

/// What the Stop hook says when a reply left the changed list out.
pub fn stop_reason(list: &NeedsYou) -> String {
    let lead = format!(
        "The owner's Needs-you list changed ({} open) and your message doesn't show it. Add it, one line each:",
        list.count
    );
    let body = block(list, BLOCK_CAP);
    let body = body.split_once('\n').map(|(_, rest)| rest).unwrap_or_default();
    format!("{lead}\n{body}")
}

/// What identifies the open list a session saw: each row's id and state, sorted, so a reorder alone is no change.
/// Empty with none.
pub fn fingerprint(list: &NeedsYou) -> String {
    let state = |r: &Row| match r.state {
        RowState::Ready => "ready",
        RowState::OnHold => "hold",
        RowState::Confirm => "confirm",
        RowState::NotReady => "not_ready",
    };
    let mut ids: Vec<String> = list.flat().map(|r| format!("{}:{}", r.id, state(r))).collect();
    ids.sort();
    ids.join(",")
}
