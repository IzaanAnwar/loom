//! Letters: every message to a resident, and where it is now, read from loom's own delivery facts. Queued until a
//! hook puts it in the recipient's context (offered), confirmed once the recipient's transcript shows it there,
//! answered by a reply. A letter for an ended helper waits on its doorstep while its session reads it for it.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use super::view::{Choice, LetterState, LetterView, RoutePlan};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::{Event, RunKind};
use crate::domain::ops::msg::{self, Member, To};
use crate::domain::ops::resident;
use crate::domain::ops::{Ctx, room};
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery};

/// Letters of this window are on the map.
const WINDOW: Duration = Duration::from_secs(24 * 3600);
/// A settled letter stays shown this long, with its receipt.
const SETTLED_FOR: Duration = Duration::from_secs(15 * 60);
/// The most letters the town reads at once.
const MOST: usize = 500;
/// The most of a transcript read in one probe.
const PROBE_MAX: u64 = 8 * 1024 * 1024;
/// How a hook's words are stored in a transcript.
const HOOK_RECORD: &str = "hook_additional_context";

/// Which letters each transcript shows a hook put in context, read forward from where the last probe stopped.
#[derive(Clone, Debug, Default)]
pub struct Transcripts {
    seen: BTreeMap<String, (u64, BTreeSet<String>)>,
}

impl Transcripts {
    /// Whether `path`'s hook records name `letter`.
    pub fn shows(&mut self, path: &str, letter: &str) -> bool {
        let (offset, ids) = self.seen.entry(path.to_string()).or_default();
        if !ids.contains(letter)
            && let Ok(mut f) = std::fs::File::open(path)
            && f.seek(SeekFrom::Start(*offset)).is_ok()
        {
            let mut buf = Vec::new();
            if f.take(PROBE_MAX).read_to_end(&mut buf).is_ok() {
                let whole = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
                for line in String::from_utf8_lossy(&buf[..whole]).lines().filter(|l| l.contains(HOOK_RECORD)) {
                    ids.extend(letter_ids(line));
                }
                *offset += whole as u64;
            }
        }
        ids.contains(letter)
    }
}

/// Every `M-<digits>` in a line.
fn letter_ids(line: &str) -> Vec<String> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < b.len() {
        if b[i] == b'M' && b[i + 1] == b'-' && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let digits = b[i + 2..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0 {
                out.push(line[i..i + 2 + digits].to_string());
                i += 2 + digits;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// The resident a member is, by id.
pub fn resident_id(m: &Member) -> String {
    match &m.agent {
        Some(a) => resident::helper_id(a),
        None => resident::session_id(&m.session),
    }
}

fn data<'a>(e: &'a Event, k: &str) -> Option<&'a str> {
    e.data.get(k).and_then(serde_json::Value::as_str)
}

/// The transcript a member's context is written to.
fn transcript(r: &dyn Reader, m: &Member) -> Result<Option<String>> {
    Ok(match &m.agent {
        Some(a) => r.run_by_agent(a)?.and_then(|run| run.transcript_path),
        None => {
            let q = RunQuery { session_id: Some(m.session.clone()), ..Default::default() };
            let mut runs: Vec<_> = r.runs(&q)?.into_iter().filter(|run| run.kind == RunKind::Session).collect();
            runs.sort_by_key(|run| run.started_at);
            runs.pop().and_then(|run| run.transcript_path)
        }
    })
}

/// One letter for one recipient, from its `msg.received`.
pub fn letter(r: &dyn Reader, e: &Event, probe: &mut Transcripts) -> Result<Option<LetterView>> {
    let (Some(id), Some(session)) = (data(e, "msg"), e.to_session.clone()) else { return Ok(None) };
    // A letter for a helper that had ended goes to its session as `for_agent`: still the helper's letter.
    let for_agent = data(e, "for_agent");
    let to = Member { session: session.clone(), agent: data(e, "to_agent").or(for_agent).map(str::to_string) };
    let from = match (data(e, "from_session"), data(e, "from_agent")) {
        (Some(s), a) => resident_id(&Member { session: s.into(), agent: a.map(str::to_string) }),
        (None, _) => "owner".into(),
    };
    let parent = msg::handle(r, &Member::main(&session))?;
    let session_ended = r.session(&session)?.is_some_and(|s| s.ended_at.is_some());
    let helper_live = for_agent.is_none() && to.agent.as_deref().is_none_or(|a| msg::live_agent(r, a));
    let answered = answer(r, id, &to)?;
    let (state, at, via) = match (answered, e.delivered_at) {
        (Some(at), _) => (LetterState::Answered, at, None),
        (None, Some(at)) if !helper_live => (LetterState::Proxied, at, Some(format!("{parent} read it for it"))),
        (None, Some(at)) => {
            let confirmed = transcript(r, &to)?.is_some_and(|p| probe.shows(&p, id));
            let state = if confirmed { LetterState::Confirmed } else { LetterState::Offered };
            (state, at, Some("after its next tool call".to_string()))
        }
        (None, None) if session_ended => (LetterState::Returned, e.ts, Some("its session ended".to_string())),
        (None, None) if !helper_live => {
            (LetterState::Parked, e.ts, Some(format!("on its doorstep; {parent} reads it")))
        }
        (None, None) => (LetterState::Queued, e.ts, None),
    };
    let text = super::bubble(data(e, "text").unwrap_or_default());
    Ok(Some(LetterView { id: id.to_string(), to: resident_id(&to), from, state, at, via, text }))
}

/// When `to` answered letter `id`, if it did.
fn answer(r: &dyn Reader, id: &str, to: &Member) -> Result<Option<Ts>> {
    let q = EventQuery { kinds: vec![ty::MSG_SENT.into()], reply_to: vec![id.to_string()], ..Default::default() };
    Ok(r.events(&q)?.into_iter().find(|e| msg::sender(e).as_ref() == Some(to)).map(|e| e.ts))
}

/// The letters of the last day not settled, and those settled in the last 15 minutes.
pub fn open(r: &dyn Reader, ctx: &Ctx, probe: &mut Transcripts) -> Result<BTreeMap<(String, String), LetterView>> {
    let q = EventQuery {
        kinds: vec![ty::MSG_RECEIVED.into()],
        since: Some(ctx.now.minus(WINDOW)),
        newest_first: true,
        limit: Some(MOST),
        ..Default::default()
    };
    let mut out = BTreeMap::new();
    for e in r.events(&q)? {
        if let Some(l) = letter(r, &e, probe)?.filter(|l| !l.state.settled() || l.at >= ctx.now.minus(SETTLED_FOR)) {
            out.entry((l.id.clone(), l.to.clone())).or_insert(l);
        }
    }
    Ok(out)
}

/// `town.receipts`: one letter's state for each recipient.
pub fn receipts(r: &dyn Reader, id: &str, probe: &mut Transcripts) -> Result<Vec<LetterView>> {
    let sent = msg::original(r, id)?;
    let q = EventQuery { kinds: vec![ty::MSG_RECEIVED.into()], after_seq: Some(sent.seq - 1), ..Default::default() };
    let mut out = Vec::new();
    for e in r.events(&q)?.into_iter().filter(|e| data(e, "msg") == Some(id)) {
        out.extend(letter(r, &e, probe)?);
    }
    Ok(out)
}

/// The address loom's messages take for a town address: a resident id (`a_…`, `s_…`) as its name, anything else
/// as given (a name, a handle, `all`).
pub fn address(r: &dyn Reader, to: &str) -> Result<String> {
    if let Some(agent) = to.strip_prefix("a_")
        && let Some(res) = r.resident_by_agent(agent)?
    {
        return Ok(res.full_name);
    }
    if let Some(session) = to.strip_prefix("s_")
        && r.session(session)?.is_some()
    {
        return msg::handle(r, &Member::main(session));
    }
    Ok(to.to_string())
}

/// `town.route`: how a letter to `to` would travel and what it costs, before it is sent. A pure read.
pub fn route(r: &dyn Reader, ctx: &Ctx, to: &str) -> Result<RoutePlan> {
    use LetterState::*;
    let spec = address(r, to)?;
    let to = To::parse(r, ctx, &spec)?;
    let plan = |to: String, path: Vec<LetterState>, wakes: Vec<String>, turns: u32, note: String| RoutePlan {
        to,
        path,
        wakes,
        turns,
        note,
        choices: Vec::<Choice>::new(),
    };
    Ok(match to {
        To::Agent(m) => {
            let id = resident_id(&m);
            let parent = Member::main(&m.session);
            let parent_name = msg::handle(r, &parent)?;
            if m.agent.as_deref().is_some_and(|a| msg::live_agent(r, a)) {
                plan(id, vec![Queued, Offered, Confirmed], vec![], 0, "at its next tool call".into())
            } else if r.session(&m.session)?.is_some_and(|s| s.ended_at.is_none()) {
                let (wakes, turns) = session_cost(r, &parent)?;
                let note = format!(
                    "it has ended: {parent_name} reads it at its next prompt or tool call and decides whether to resume it"
                );
                plan(id, vec![Parked, Proxied], wakes, turns, note)
            } else {
                plan(id, vec![Returned], vec![], 0, format!("it and {parent_name} have ended: it comes back to you"))
            }
        }
        To::Session(s) => {
            let m = Member::main(&s);
            let id = resident_id(&m);
            if r.session(&s)?.is_none_or(|x| x.ended_at.is_some()) {
                return Ok(plan(id, vec![Returned], vec![], 0, "the session has ended: it comes back to you".into()));
            }
            let (wakes, turns) = session_cost(r, &m)?;
            let note = match (turns, runtime_is_codex(r, &s)?) {
                (_, true) => "Codex sessions read mail at their next prompt".to_string(),
                (0, _) => "at its next tool call".to_string(),
                _ => format!("wakes {} (1 turn)", msg::handle(r, &m)?),
            };
            plan(id, vec![Queued, Offered, Confirmed], wakes, turns, note)
        }
        To::Mailbox(name) => {
            plan(name.clone(), vec![Held], vec![], 0, format!("nobody is called {name} yet: it waits"))
        }
        To::All => {
            let mut wakes = Vec::new();
            for s in r.live_sessions()? {
                let m = Member::main(&s.id);
                wakes.extend(session_cost(r, &m)?.0);
            }
            let turns = wakes.len() as u32;
            plan("all".into(), vec![Queued, Offered], wakes, turns, "everyone, on the plaza".into())
        }
        other => {
            let label = other.label(r)?;
            plan(label, vec![Queued, Offered], vec![], 0, "outside the town: as `room say` sends it".into())
        }
    })
}

/// What a letter costs a live session: nothing extra while it is busy (it rides the next tool call), a turn while
/// it is idle (the wake), and nothing for a resting one but a direct letter's wake.
fn session_cost(r: &dyn Reader, m: &Member) -> Result<(Vec<String>, u32)> {
    let busy = room::presence(r, &m.session)?.is_some_and(|(s, _)| s == "busy");
    Ok(if busy { (vec![], 0) } else { (vec![resident_id(m)], 1) })
}

fn runtime_is_codex(r: &dyn Reader, session: &str) -> Result<bool> {
    let q = EventQuery {
        session_id: Some(session.to_string()),
        kinds: vec![ty::SESSION_PROCESS.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    Ok(r.events(&q)?.pop().is_some_and(|e| {
        ["runtime", "comm"].iter().any(|k| e.data.get(*k).and_then(serde_json::Value::as_str) == Some("codex"))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letter_ids_are_whole_tokens() {
        assert_eq!(letter_ids("- M-12 reply from \"Haru\" (re M-7)"), vec!["M-12", "M-7"]);
        assert!(letter_ids("XM-12 M- M-x").is_empty());
    }

    #[test]
    fn a_transcript_is_read_forward_once() {
        let dir = std::env::temp_dir().join(format!("loom-town-probe-{:?}", std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        std::fs::write(
            &path,
            "{\"type\":\"user\",\"text\":\"M-1\"}\n{\"type\":\"hook_additional_context\",\"text\":\"M-2\"}\n",
        )
        .unwrap();
        let p = path.to_string_lossy().to_string();
        let mut probe = Transcripts::default();
        assert!(!probe.shows(&p, "M-1"), "only a hook's own record counts");
        assert!(probe.shows(&p, "M-2"));
        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        std::io::Write::write_all(&mut f, b"{\"type\":\"hook_additional_context\",\"text\":\"M-3\"}\n{\"partial")
            .unwrap();
        assert!(probe.shows(&p, "M-3"), "appended records are read from the last offset");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
