//! Letters: every message to a resident, and where it is now, read from loom's own delivery facts. Queued until a
//! hook puts it in the recipient's context (offered), confirmed once the recipient's transcript shows it there,
//! answered by a reply. A letter routed to the session of a helper that wasn't running waits on its doorstep, and
//! its session reads it for it.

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
/// The most letters of the day the town reads at once.
const MOST: usize = 500;
/// A letter still waiting to be read stays in the town this long, past the day's window.
const WAITING: Duration = Duration::from_secs(7 * 24 * 3600);
/// The most of a transcript read in one probe.
const PROBE_MAX: u64 = 8 * 1024 * 1024;
/// How a hook's words are stored in a transcript.
const HOOK_RECORD: &str = "hook_additional_context";

/// Which letters each transcript shows a hook put in context, read forward from where the last probe stopped, and
/// the answered letters, which never change again, by their `msg.received` seq.
#[derive(Clone, Debug, Default)]
pub struct Transcripts {
    seen: BTreeMap<String, (u64, BTreeSet<String>)>,
    answered: BTreeMap<i64, LetterView>,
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

    /// Forgets the transcripts and letters no longer in the town; where each kept transcript was read to stays.
    fn keep(&mut self, paths: &BTreeSet<String>, letters: &BTreeSet<String>) {
        self.seen.retain(|path, _| paths.contains(path));
        for (_, ids) in self.seen.values_mut() {
            ids.retain(|id| letters.contains(id));
        }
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

/// What one read of the letters looks up once and shares: each session's handle and end, each member's
/// transcript, and the replies to the letters read.
#[derive(Default)]
struct Lookups {
    handles: BTreeMap<String, String>,
    ended: BTreeMap<String, bool>,
    agents_ended: BTreeMap<String, bool>,
    transcripts: BTreeMap<String, Option<String>>,
    replies: BTreeMap<String, Vec<(Member, Ts)>>,
}

impl Lookups {
    /// The replies to `ids`, read in one query.
    fn with_replies(r: &dyn Reader, ids: Vec<String>) -> Result<Lookups> {
        let mut look = Lookups::default();
        if ids.is_empty() {
            return Ok(look);
        }
        let q = EventQuery { kinds: vec![ty::MSG_SENT.into()], reply_to: ids, ..Default::default() };
        for e in r.events(&q)? {
            if let (Some(to), Some(by)) = (data(&e, "reply_to"), msg::sender(&e)) {
                look.replies.entry(to.to_string()).or_default().push((by, e.ts));
            }
        }
        Ok(look)
    }

    fn handle(&mut self, r: &dyn Reader, session: &str) -> Result<String> {
        if let Some(h) = self.handles.get(session) {
            return Ok(h.clone());
        }
        let h = msg::handle(r, &Member::main(session))?;
        self.handles.insert(session.to_string(), h.clone());
        Ok(h)
    }

    /// Whether a helper's run is over: a fact of its past, recorded when it ended.
    fn agent_ended(&mut self, r: &dyn Reader, agent: &str) -> Result<bool> {
        if let Some(e) = self.agents_ended.get(agent) {
            return Ok(*e);
        }
        let e = r.run_by_agent(agent)?.is_some_and(|run| !run.exec_state.is_live());
        self.agents_ended.insert(agent.to_string(), e);
        Ok(e)
    }

    fn ended(&mut self, r: &dyn Reader, session: &str) -> Result<bool> {
        if let Some(e) = self.ended.get(session) {
            return Ok(*e);
        }
        let e = r.session(session)?.is_some_and(|s| s.ended_at.is_some());
        self.ended.insert(session.to_string(), e);
        Ok(e)
    }

    /// The transcript a member's context is written to.
    fn transcript(&mut self, r: &dyn Reader, m: &Member) -> Result<Option<String>> {
        let key = resident_id(m);
        if let Some(t) = self.transcripts.get(&key) {
            return Ok(t.clone());
        }
        let t = match &m.agent {
            Some(a) => r.run_by_agent(a)?.and_then(|run| run.transcript_path),
            None => {
                let q = RunQuery { session_id: Some(m.session.clone()), ..Default::default() };
                let mut runs: Vec<_> = r.runs(&q)?.into_iter().filter(|run| run.kind == RunKind::Session).collect();
                runs.sort_by_key(|run| run.started_at);
                runs.pop().and_then(|run| run.transcript_path)
            }
        };
        self.transcripts.insert(key, t.clone());
        Ok(t)
    }

    /// When `to` answered letter `id`, if it did.
    fn answer(&self, id: &str, to: &Member) -> Option<Ts> {
        self.replies.get(id)?.iter().find(|(by, _)| by == to).map(|(_, at)| *at)
    }
}

/// One letter for one recipient, from its `msg.received`.
fn letter(r: &dyn Reader, e: &Event, probe: &mut Transcripts, look: &mut Lookups) -> Result<Option<LetterView>> {
    let (Some(id), Some(session)) = (data(e, "msg"), e.to_session.clone()) else { return Ok(None) };
    if let Some(done) = probe.answered.get(&e.seq) {
        return Ok(Some(done.clone()));
    }
    // A helper's letter stays the helper's; who read it is recorded at delivery (`delivered_to`: the helper, or
    // null when its session read it), and a letter routed to its session at send time says so (`for_agent`).
    let for_agent = data(e, "for_agent");
    let helper = data(e, "to_agent").or(for_agent);
    let to = Member { session: session.clone(), agent: helper.map(str::to_string) };
    let read_by_session = match e.data.get("delivered_to") {
        Some(v) => v.is_null(),
        None => for_agent.is_some(),
    };
    let proxied = helper.is_some() && read_by_session;
    let parked = match helper {
        Some(a) => for_agent.is_some() || look.agent_ended(r, a)?,
        None => false,
    };
    let from = match (data(e, "from_session"), data(e, "from_agent")) {
        (Some(s), a) => resident_id(&Member { session: s.into(), agent: a.map(str::to_string) }),
        (None, _) => "owner".into(),
    };
    let (state, at, via) = match (look.answer(id, &to), e.delivered_at) {
        (Some(at), _) => (LetterState::Answered, at, None),
        (None, Some(at)) if proxied => {
            (LetterState::Proxied, at, Some(format!("{} read it for it", look.handle(r, &session)?)))
        }
        (None, Some(at)) => {
            let confirmed = look.transcript(r, &to)?.is_some_and(|p| probe.shows(&p, id));
            let state = if confirmed { LetterState::Confirmed } else { LetterState::Offered };
            (state, at, Some("after its next tool call".to_string()))
        }
        (None, None) if look.ended(r, &session)? => {
            (LetterState::Returned, e.ts, Some("its session ended".to_string()))
        }
        (None, None) if parked => {
            (LetterState::Parked, e.ts, Some(format!("on its doorstep; {} reads it", look.handle(r, &session)?)))
        }
        (None, None) => (LetterState::Queued, e.ts, None),
    };
    let text = super::bubble(data(e, "text").unwrap_or_default());
    let view = LetterView { id: id.to_string(), to: resident_id(&to), from, state, at, via, text };
    // An answer is final: the letter is never read again.
    if state == LetterState::Answered {
        probe.answered.insert(e.seq, view.clone());
    }
    Ok(Some(view))
}

/// The letters of the last day not settled, those settled in the last 15 minutes, and every letter of the last
/// week still waiting to be read, however busy the day: a waiting letter never leaves the town unread.
pub fn open(r: &dyn Reader, ctx: &Ctx, probe: &mut Transcripts) -> Result<BTreeMap<(String, String), LetterView>> {
    let recent = EventQuery {
        kinds: vec![ty::MSG_RECEIVED.into()],
        since: Some(ctx.now.minus(WINDOW)),
        newest_first: true,
        limit: Some(MOST),
        ..Default::default()
    };
    let waiting = EventQuery {
        kinds: vec![ty::MSG_RECEIVED.into()],
        since: Some(ctx.now.minus(WAITING)),
        undelivered: true,
        ..Default::default()
    };
    let mut events = r.events(&recent)?;
    let seen: BTreeSet<i64> = events.iter().map(|e| e.seq).collect();
    events.extend(r.events(&waiting)?.into_iter().filter(|e| !seen.contains(&e.seq)));
    let ids: BTreeSet<String> = events.iter().filter_map(|e| data(e, "msg").map(str::to_string)).collect();
    let mut look = Lookups::with_replies(r, ids.into_iter().collect())?;
    let read: BTreeSet<i64> = events.iter().map(|e| e.seq).collect();
    probe.answered.retain(|seq, _| read.contains(seq));
    let mut out = BTreeMap::new();
    for e in &events {
        let l = letter(r, e, probe, &mut look)?;
        if let Some(l) = l.filter(|l| !l.state.settled() || l.at >= ctx.now.minus(SETTLED_FOR)) {
            out.entry((l.id.clone(), l.to.clone())).or_insert(l);
        }
    }
    let paths: BTreeSet<String> = look.transcripts.values().flatten().cloned().collect();
    probe.keep(&paths, &out.keys().map(|(id, _)| id.clone()).collect());
    Ok(out)
}

/// `town.receipts`: one letter's state for each recipient.
pub fn receipts(r: &dyn Reader, id: &str, probe: &mut Transcripts) -> Result<Vec<LetterView>> {
    let sent = msg::original(r, id)?;
    let q = EventQuery { kinds: vec![ty::MSG_RECEIVED.into()], after_seq: Some(sent.seq - 1), ..Default::default() };
    let mut look = Lookups::with_replies(r, vec![id.to_string()])?;
    let mut out = Vec::new();
    for e in r.events(&q)?.into_iter().filter(|e| data(e, "msg") == Some(id)) {
        out.extend(letter(r, &e, probe, &mut look)?);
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
