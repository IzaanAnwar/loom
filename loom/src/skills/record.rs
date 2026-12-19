//! What loom itself recorded that the audit reads, joined only to the sessions whose transcripts the owner chose:
//! `skill.invoked` events (a hook writes one per Skill call that worked, with its tool-use id), mistakes with the
//! skills loaded when they happened, and `skill.changed`, what an earlier audit changed and why. Writing
//! `skill.changed` lives here too.

use serde::Serialize;
use serde_json::json;

use super::history::{Sessions, Use, UseHow};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Outcome, Provenance};
use crate::domain::ops::{Ctx, emit};
use crate::error::Result;
use crate::store::{EventQuery, MistakeQuery, Reader, Tx};

/// A mistake as the audit uses it: when, what kind, its session, and the skills loaded at that moment.
#[derive(Clone, Debug)]
pub struct MistakeFact {
    pub id: String,
    pub at: Ts,
    pub kind: String,
    pub session: String,
    pub skills: Vec<String>,
}

/// One change an audit made to a skill.
#[derive(Clone, Debug, Serialize)]
pub struct Change {
    pub skill: String,
    pub at: Ts,
    /// `update`, `merge`, `archive`, `restore`, `always_on`, `keep`.
    pub change: String,
    pub why: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

/// The key of a `skill.invoked` event's tool-use id.
pub const CALL_KEY: &str = "call";

/// Adds the Skill calls loom recorded that a session's transcript lacks (it was cut short): an event whose tool-use
/// id the transcript holds is that call, worked or not. An event without an id, or for a session no chosen
/// transcript holds, says nothing that can be tied to the owner's history, and is left out.
pub fn add_invocations(r: &dyn Reader, since: Option<Ts>, sessions: &mut Sessions) -> Result<()> {
    let q = EventQuery { kinds: vec![ty::SKILL_INVOKED.into()], since, ..Default::default() };
    for e in r.events(&q)? {
        let (Some(session), Some(skill)) = (e.session_id.as_deref(), e.subject.as_deref()) else { continue };
        let Some(call) = e.data.get(CALL_KEY).and_then(|c| c.as_str()) else { continue };
        let Some(s) = sessions.get_mut(session) else { continue };
        if s.skill_calls.insert(call.to_string()) {
            s.uses.push(Use { at: e.ts, skill: skill.trim_start_matches('/').to_string(), how: UseHow::Event });
        }
    }
    Ok(())
}

/// Observed and owner-recorded mistakes (an agent's own claims left out, as loom's default reads do), without guard
/// hits (a guard that stopped a call worked), in the sessions read.
pub fn mistakes(r: &dyn Reader, since: Option<Ts>, sessions: &Sessions) -> Result<Vec<MistakeFact>> {
    let q = MistakeQuery { provenances: vec![Provenance::Observed, Provenance::Human], since, ..Default::default() };
    Ok(r.mistakes(&q)?
        .into_iter()
        .filter(|m| m.outcome != Outcome::Prevented)
        .filter_map(|m| {
            let session = m.session_id.filter(|s| sessions.contains_key(s))?;
            Some(MistakeFact {
                id: m.id,
                at: m.at,
                kind: m.kind.as_str().to_string(),
                session,
                skills: m.loaded.iter().filter_map(|l| l.strip_prefix("skill:")).map(str::to_string).collect(),
            })
        })
        .collect())
}

pub fn changes(r: &dyn Reader) -> Result<Vec<Change>> {
    let q = EventQuery { kinds: vec![ty::SKILL_CHANGED.into()], ..Default::default() };
    Ok(r.events(&q)?
        .into_iter()
        .map(|e| {
            let s = |k: &str| e.data.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            let files = e.data.get("files").and_then(|f| f.as_array()).into_iter().flatten();
            Change {
                skill: e.subject.clone().unwrap_or_default(),
                at: e.ts,
                change: s("change"),
                why: s("why"),
                files: files.filter_map(|f| f.as_str().map(str::to_string)).collect(),
            }
        })
        .collect())
}

/// Records a change to a skill so the next audit can compare before and after it.
pub fn record_change(tx: &mut dyn Tx, ctx: &Ctx, skill: &str, change: &str, why: &str, files: &[String]) -> Result<()> {
    let data = json!({"change": change, "why": why, "files": files});
    emit(tx, ctx, ctx.event(ty::SKILL_CHANGED).subject(skill.to_string()).data(data))?;
    Ok(())
}
