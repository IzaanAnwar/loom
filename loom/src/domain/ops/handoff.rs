//! The handoff note pinned to each item: where the work stands, the next step, gotchas, the branch and worktree,
//! and the commands to resume. Agents keep it current; the owner may edit it. Each version is a `work.handoff`
//! event, so the note keeps its history.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit, need_work};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Event;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// A handoff is a short note; this is a hard ceiling, not a target.
pub const MAX_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Handoff {
    pub work_id: String,
    pub body_md: String,
    pub updated_at: Ts,
    pub updated_by: String,
    /// 1 for the first version.
    pub version: u32,
}

fn from_event(e: &Event, version: u32) -> Option<Handoff> {
    Some(Handoff {
        work_id: e.work_id.clone()?,
        body_md: e.data.get("body_md")?.as_str()?.to_string(),
        updated_at: e.ts,
        updated_by: e.actor_id.clone(),
        version,
    })
}

/// Every version, oldest first.
pub fn history(r: &dyn Reader, work_id: &str) -> Result<Vec<Handoff>> {
    need_work(r, work_id)?;
    let evs = r.events(&EventQuery {
        kinds: vec![ty::WORK_HANDOFF.to_string()],
        work_id: Some(work_id.to_string()),
        ..Default::default()
    })?;
    Ok(evs.iter().enumerate().filter_map(|(i, e)| from_event(e, i as u32 + 1)).collect())
}

pub fn get(r: &dyn Reader, work_id: &str) -> Result<Option<Handoff>> {
    Ok(history(r, work_id)?.pop())
}

/// Replaces the note, or appends `text` to it as a new paragraph. An empty note clears it.
pub fn write(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, text: &str, append: bool) -> Result<Handoff> {
    let current = get(tx, work_id)?;
    let text = text.trim_end();
    let body = match (&current, append) {
        (Some(c), true) if !c.body_md.trim().is_empty() => format!("{}\n\n{text}", c.body_md.trim_end()),
        _ => text.to_string(),
    };
    if body.len() > MAX_BYTES {
        return Err(Error::usage(format!(
            "a handoff is a short note: {} bytes is over {MAX_BYTES}; keep where it stands, the next step and how \
             to resume",
            body.len()
        )));
    }
    if current.as_ref().is_some_and(|c| c.body_md == body) {
        return Ok(current.expect("checked"));
    }
    let mut ev = ctx.event(ty::WORK_HANDOFF).work(Some(work_id)).data(json!({
        "body_md": body,
        "mode": if append { "append" } else { "set" },
    }));
    if ctx.notifies() {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    Ok(get(tx, work_id)?.expect("just written"))
}

/// The note's lead in about `max` characters, never cut mid-sentence: whole paragraphs while they fit, else
/// the first paragraph's whole sentences (at least one), and whether anything was left out.
pub fn lead(h: &Handoff, max: usize) -> (String, bool) {
    lead_of(&h.body_md, max)
}

/// `lead` over any note's text.
pub fn lead_of(body: &str, max: usize) -> (String, bool) {
    let flat = |p: &str| p.split_whitespace().collect::<Vec<_>>().join(" ");
    let paras: Vec<String> = body.split("\n\n").map(flat).filter(|p| !p.is_empty()).collect();
    let mut out: Vec<String> = Vec::new();
    let mut used = 0;
    for p in &paras {
        let n = p.chars().count();
        if !out.is_empty() && used + n > max {
            break;
        }
        if out.is_empty() && n > max {
            out.push(sentences(p, max));
            break;
        }
        used += n + 1;
        out.push(p.clone());
    }
    let text = out.join(" ");
    let cut = text.chars().count() < paras.join(" ").chars().count();
    (text, cut)
}

/// Whole sentences from the start of `p` within `max` characters; the first one even when it is longer.
fn sentences(p: &str, max: usize) -> String {
    let mut end = 0;
    for (i, c) in p.char_indices() {
        if i > 0 && matches!(c, '.' | '!' | '?' | ';') && p[i + c.len_utf8()..].starts_with(' ') {
            let at = i + c.len_utf8();
            if p[..at].chars().count() > max && end > 0 {
                break;
            }
            end = at;
            if p[..at].chars().count() > max {
                break;
            }
        }
    }
    if end == 0 { p.to_string() } else { p[..end].to_string() }
}

/// The note's lead (`lead`), "…" marking what was left out.
pub fn excerpt(h: &Handoff, max: usize) -> String {
    excerpt_of(&h.body_md, max)
}

pub fn excerpt_of(body: &str, max: usize) -> String {
    match lead_of(body, max) {
        (text, true) => format!("{text} …"),
        (text, false) => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(body: &str) -> Handoff {
        Handoff {
            work_id: "CER-1".into(),
            body_md: body.into(),
            updated_at: Ts::from_unix_ms(0),
            updated_by: "a".into(),
            version: 1,
        }
    }

    #[test]
    fn the_lead_keeps_whole_paragraphs_and_sentences() {
        let h = note("Where: PR open.\n\nNext: review it. Then merge.\n\nGotchas: a long tail here.");
        assert_eq!(lead(&h, 45), ("Where: PR open. Next: review it. Then merge.".into(), true));
        assert!(!lead(&h, 500).1);
        let one = note("First sentence is here. Second one is longer than the budget allows.");
        assert_eq!(lead(&one, 30), ("First sentence is here.".into(), true));
        let run_on = note("no sentence end at all in this paragraph");
        assert_eq!(lead(&run_on, 10).0, "no sentence end at all in this paragraph");
    }
}
