//! CER-632: a hand-over to a teammate carries its context, so the receiving session starts where the sender
//! stopped: the item's handoff note, its branches and PRs, a worktree hint (the sender's worktree folder name, never a
//! path) and the item's open asks. On accept it becomes the item's handoff note on the receiver's board, which the
//! brief shows. Every string is checked like a message's text; one that looks like a credential is withheld.

use serde_json::{Value, json};

use super::Ctx;
use super::msg::Kind;
use super::request::Status;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::team::envelope::{HandoffShape, MAX_TEXT};
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

pub const CONTEXT: &str = "team.handoff_context";
/// The most open asks one hand-over carries.
const ASKS: usize = 5;
const ASK_CHARS: usize = 300;

/// Text with control characters other than newlines and tabs removed.
fn plain(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect()
}

fn clean(s: &str, max: usize) -> Option<String> {
    let s = plain(s.trim());
    if s.is_empty() || crate::domain::mask::credential_in(&s).is_some() {
        return None;
    }
    Some(s.chars().take(max).collect())
}

/// A handoff note as it leaves the laptop: the home folder and absolute paths become their last folder name, so no
/// local path (or user name) leaves with it.
fn without_paths(note: &str) -> String {
    let home = std::env::var("HOME").ok().filter(|h| h.len() > 1);
    note.lines()
        .map(|line| {
            line.split(' ')
                .map(|w| {
                    let w = match &home {
                        Some(h) => w.replace(h.as_str(), "~"),
                        None => w.to_string(),
                    };
                    let core = w.trim_matches(|c: char| "`'\"()[]<>,;".contains(c));
                    let pathy = (core.starts_with('/') || core.starts_with("~/")) && core.len() > 1;
                    match core.trim_end_matches('/').rsplit('/').next().filter(|_| pathy) {
                        Some(last) => w.replacen(core, &format!("…/{last}"), 1),
                        None => w,
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The hand-over's detail with its context added (`team.handoff_context` on), from this laptop's record of `work`.
pub fn context(r: &dyn Reader, ctx: &Ctx, work: Option<&str>, detail: Option<Value>) -> Result<Option<Value>> {
    let (Some(work), true) = (work, super::settings::flag(r, ctx.cfg, CONTEXT)?) else { return Ok(detail) };
    let mut d = detail.unwrap_or_else(|| json!({}));
    if let Some(h) = super::handoff::get(r, work)? {
        let note = clean(&without_paths(&h.body_md), MAX_TEXT)
            .unwrap_or_else(|| "(the handoff note was withheld: it looks like it carries a credential)".into());
        d["note"] = json!(note);
    }
    let cwd = match &ctx.session_id {
        Some(s) => r.session(s)?.and_then(|s| s.cwd),
        None => None,
    };
    let home = std::env::var("HOME").ok();
    let in_home = |c: &str| home.as_deref().is_some_and(|h| c.trim_end_matches('/') == h.trim_end_matches('/'));
    if let Some(folder) = cwd
        .as_deref()
        .filter(|c| !in_home(c))
        .and_then(|c| c.trim_end_matches('/').rsplit('/').next())
        .and_then(|f| clean(f, 120))
    {
        d["worktree"] = json!(folder);
    }
    let mut asks = Vec::new();
    let q = EventQuery { kinds: vec![ty::MSG_SENT.into()], work_id: Some(work.to_string()), ..Default::default() };
    let mut desks = super::desk::Memo::default();
    for e in r.events(&q)? {
        if Kind::of(e.data.get("kind")) != Kind::Request || super::request::status(r, &e)? != Status::Open {
            continue;
        }
        // Only asks between sessions that the sending session may read: never one to or from the owner, one in a
        // desk thread, or a teammate's words.
        let between_sessions = e.session_id.is_some()
            && e.data.get("to_owner").is_none()
            && e.data.get("desk").is_none()
            && e.data.get("team").is_none()
            && e.actor_id != super::team::ACTOR;
        if !between_sessions || super::room::readable(r, ctx, &format!("M-{}", e.seq), &mut desks).is_err() {
            continue;
        }
        if let Some(text) = e.data.get("text").and_then(Value::as_str).and_then(|t| clean(t, ASK_CHARS)) {
            asks.push(format!("M-{}: {text}", e.seq));
        }
    }
    let skip = asks.len().saturating_sub(ASKS);
    d["asks"] = json!(asks.into_iter().skip(skip).collect::<Vec<_>>());
    Ok(Some(d))
}

/// The note a teammate's hand-over leaves on the item it lands on here.
pub fn note_of(from: &str, theirs: Option<&str>, h: &HandoffShape) -> String {
    let mut lines =
        vec![format!("Handed over by {from}{}.", theirs.map(|w| format!(" (their {w})")).unwrap_or_default())];
    let mut facts = Vec::new();
    if !h.branches.is_empty() {
        facts.push(format!("branch {}", h.branches.join(", ")));
    }
    if !h.prs.is_empty() {
        facts.push(format!("PR {}", h.prs.join(", ")));
    }
    if let Some(w) = &h.worktree {
        facts.push(format!("their worktree folder {w}"));
    }
    if !facts.is_empty() {
        lines.push(format!("Where it is: {}.", facts.join(" · ")));
    }
    if !h.asks.is_empty() {
        lines.push(format!("Open asks on their side: {}", h.asks.join(" | ")));
    }
    let mut out = lines.join("\n");
    if let Some(n) = &h.note {
        out.push_str(&format!("\n\nTheir handoff note:\n{n}"));
    }
    out
}

/// A teammate's hand-over (`orig`, the local message it arrived as) was accepted onto `work` here: its context
/// becomes the item's handoff note, appended to what the item already has.
pub fn on_accept(tx: &mut dyn Tx, ctx: &Ctx, orig: &Event, work: &str) -> Result<()> {
    let Some((_, from, _)) = super::team::origin(orig) else { return Ok(()) };
    if !super::settings::flag(&*tx, ctx.cfg, CONTEXT)? {
        return Ok(());
    }
    let d = orig.data.get("detail").cloned().unwrap_or_default();
    let strs = |k: &str| -> Vec<String> {
        d.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(plain).collect()
    };
    let one = |k: &str| d.get(k).and_then(Value::as_str).map(plain);
    let h = HandoffShape {
        branches: strs("branches"),
        prs: strs("prs"),
        note: one("note"),
        worktree: one("worktree"),
        asks: strs("asks"),
        ..Default::default()
    };
    let theirs = orig.data.get("team").and_then(|t| t.get("work")).and_then(Value::as_str);
    super::handoff::write(tx, ctx, work, &note_of(&from.label(), theirs, &h), true)?;
    Ok(())
}
