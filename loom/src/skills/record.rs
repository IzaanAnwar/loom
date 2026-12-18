//! What loom itself recorded that the audit reads: `skill.invoked` events (the hooks write one per Skill call, so
//! they reach back past transcripts Claude Code has deleted, and fill in calls a transcript lacks), mistakes with the skills loaded when they happened,
//! and `skill.changed`, what an earlier audit changed and why. Writing `skill.changed` lives here too.

use serde::Serialize;
use serde_json::json;

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::history::{Log, Prompt, Session, Sessions, Use, UseHow};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Outcome, Provenance};
use crate::domain::ops::{Ctx, emit};
use crate::error::Result;
use crate::store::search::SearchDb;
use crate::store::{EventQuery, MistakeQuery, Reader, Tx};

/// A mistake as the audit uses it: when, what kind, and the skills loaded at that moment.
#[derive(Clone, Debug)]
pub struct MistakeFact {
    pub id: String,
    pub at: Ts,
    pub kind: String,
    pub session: Option<String>,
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

/// Whose prompts loom's search index holds as the owner's: his id, and the Claude account folders he chose
/// (their names, `.claude`), the only ones whose sessions' prompts are read.
#[derive(Clone, Debug, Default)]
pub struct Owner {
    pub id: Option<String>,
    pub accounts: Vec<String>,
}

/// A loom `skill.invoked` event this close to a transcript's call of the same skill in the same session is that call.
const SAME_CALL_MS: i64 = 60_000;

/// What loom recorded beside the transcripts. Its `skill.invoked` events join the sessions' uses one for one: an
/// event matching a transcript's call (same session and skill, within `SAME_CALL_MS`) is that call, any other is a
/// use the transcript lacks (cut short, or deleted). For sessions with no prompt in a transcript, the owner's prompts
/// search indexed (masked when indexed) from the first recorded invocation on, since before it an ask could not be
/// answered from loom's record; only prompts indexed as his, from the accounts he chose.
pub fn add_loom_records(
    r: &dyn Reader,
    search: Option<&SearchDb>,
    since: Option<Ts>,
    owner: &Owner,
    sessions: &mut Sessions,
) -> Result<()> {
    let q = EventQuery { kinds: vec![ty::SKILL_INVOKED.into()], since, ..Default::default() };
    let prompted: BTreeSet<String> =
        sessions.iter().filter(|(_, s)| !s.prompts.is_empty()).map(|(k, _)| k.clone()).collect();
    let events = r.events(&q)?;
    let Some(first) = events.iter().map(|e| e.ts).min() else { return Ok(()) };
    let mut matched: BTreeSet<(String, usize)> = BTreeSet::new();
    for e in events {
        let (Some(session), Some(skill)) = (e.session_id, e.subject) else { continue };
        let skill = skill.trim_start_matches('/').to_string();
        let s = loom_session(r, sessions, &session)?;
        let same = s.uses.iter().enumerate().position(|(i, u)| {
            u.how == UseHow::Tool
                && u.skill == skill
                && (u.at.unix_ms() - e.ts.unix_ms()).abs() <= SAME_CALL_MS
                && !matched.contains(&(session.clone(), i))
        });
        let at = match same {
            Some(i) => i,
            None => {
                s.uses.push(Use { at: e.ts, skill, how: UseHow::Tool });
                s.uses.len() - 1
            }
        };
        matched.insert((session, at));
    }
    let (Some(search), Some(me)) = (search, owner.id.as_deref()) else { return Ok(()) };
    for doc in search.newest(PROMPT_KIND, usize::MAX)? {
        let (Some(session), Ok(at)) = (doc.session_id.clone(), doc.at.parse::<Ts>()) else { continue };
        if prompted.contains(&session) || at < first || since.is_some_and(|s| at < s) {
            continue;
        }
        if doc.actor_id.as_deref() != Some(me) || !chosen_account(r, owner, &session)? {
            continue;
        }
        let text = doc_text(search, doc.id)?;
        loom_session(r, sessions, &session)?.prompts.push(Prompt { at, text });
    }
    Ok(())
}

const PROMPT_KIND: &str = "prompt";

/// The session ran in one of the accounts the owner chose; one whose account loom never learned is not his to quote.
fn chosen_account(r: &dyn Reader, owner: &Owner, session: &str) -> Result<bool> {
    let account = r.session(session)?.and_then(|s| s.account);
    Ok(account.is_some_and(|a| owner.accounts.contains(&a)))
}

fn loom_session<'a>(r: &dyn Reader, sessions: &'a mut Sessions, id: &str) -> Result<&'a mut Session> {
    if !sessions.contains_key(id) {
        let mut s = Session::new(id, Log::Loom);
        s.cwd = r.session(id)?.and_then(|x| x.cwd).map(PathBuf::from);
        sessions.insert(id.to_string(), s);
    }
    Ok(sessions.get_mut(id).expect("inserted above"))
}

/// A doc's text from its chunks, which may overlap: each adds what lies past the text so far.
fn doc_text(search: &SearchDb, doc: i64) -> Result<String> {
    let mut out = String::new();
    for c in search.chunks_of(doc)? {
        let (Some(text), Some(from)) = (c.text, c.src_from) else { continue };
        let skip = out.len().saturating_sub(from as usize);
        if let Some(rest) = text.get(skip..) {
            out.push_str(rest);
        }
    }
    Ok(out)
}

/// Observed and owner-recorded mistakes (an agent's own claims left out, as loom's default reads do), without guard
/// hits: a guard that stopped a call worked.
pub fn mistakes(r: &dyn Reader, since: Option<Ts>) -> Result<Vec<MistakeFact>> {
    let q = MistakeQuery { provenances: vec![Provenance::Observed, Provenance::Human], since, ..Default::default() };
    Ok(r.mistakes(&q)?
        .into_iter()
        .filter(|m| m.outcome != Outcome::Prevented)
        .map(|m| MistakeFact {
            id: m.id,
            at: m.at,
            kind: m.kind.as_str().to_string(),
            session: m.session_id,
            skills: m.loaded.iter().filter_map(|l| l.strip_prefix("skill:")).map(str::to_string).collect(),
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
