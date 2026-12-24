//! The room around the messages: who is here and what each member is doing and waiting on (presence), a
//! handoff's acceptance (its claims move in the same transaction), one message with its replies and receipts,
//! a work item's thread, and the owner-paste path for secrets.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::msg::{self, HandoffDetail, Kind, Member, Message, Post, Sent, To};
use super::{Ctx, artefact, call, claim, decide, emit, live_states, pin};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::input::DecisionAsk;
use crate::domain::mask::credential_in;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, EventQuery, PrQuery, Reader, RunActivity, RunQuery, Tx};

const PRESENCE: &str = "presence.";
const DOING_CHARS: usize = 70;
const ROOM_MESSAGES: usize = 60;

/// A main agent's turn state: `busy` from its prompt or a tool call until its turn stops, then `idle`.
/// Operational state in meta (like the brief's cursor): one row per session, written only when it changes.
pub fn set_presence(tx: &mut dyn Tx, session: &str, state: &str, now: Ts) -> Result<()> {
    if presence(&*tx, session)?.is_some_and(|(s, _)| s == state) {
        return Ok(());
    }
    tx.set_meta(&format!("{PRESENCE}{session}"), &format!("{state} {now}"))
}

/// `set_presence` that also records the time when the state stays: a guest's every call is its sign of life.
pub fn touch_presence(tx: &mut dyn Tx, session: &str, state: &str, now: Ts) -> Result<()> {
    tx.set_meta(&format!("{PRESENCE}{session}"), &format!("{state} {now}"))
}

pub fn presence(r: &dyn Reader, session: &str) -> Result<Option<(String, Ts)>> {
    Ok(r.meta(&format!("{PRESENCE}{session}"))?.and_then(|v| {
        let (state, since) = v.split_once(' ')?;
        Some((state.to_string(), since.parse().ok()?))
    }))
}

/// What a member waits on, by kind and id: an owner decision (`D-n`), a reply to its message (`M-n`), a lock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Waiting {
    Owner(String),
    Reply(String),
    Lock(String),
}

/// One member as `loom room who` and the board's Room page show it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoomMember {
    /// How to address it (`--to`): the session's name or id prefix, `session/agent` for a subagent.
    pub handle: String,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The parent session's handle, for a subagent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// `session`, or the subagent run's kind.
    pub kind: String,
    /// `busy` (in a turn), `idle` (between turns; a message wakes it), `live` (no turn seen yet), `quiet`
    /// (no sign of life for `runs.lost_after`), or a subagent run's state.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Ts>,
    pub last_seen_at: Ts,
    pub is_orchestrator: bool,
    /// The items it works on.
    pub work: Vec<String>,
    /// Its newest recorded action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// The Bash command it is running now, when one has run for a few seconds, and since when.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running: Option<Running>,
    /// Its open owner decisions and its requests nobody answered yet.
    pub waiting_on: Vec<String>,
    /// The same, typed and by id only, for views that must not repeat an ask's words (`room.now`).
    #[serde(skip)]
    pub waiting: Vec<Waiting>,
    /// The lease it is queued for ("the heavy lock"); its place in the queue is in `waiting_on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<String>,
    /// Requests to it it hasn't answered.
    pub owes: Vec<String>,
    pub unread: usize,
    pub claims: usize,
    /// What the session says it is on, when someone wrote or refreshed it (`session describe`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub described: Option<String>,
    /// The agent runtime it runs under (`claude`, `codex`), when its process was recorded; a subagent's is its
    /// session's. Filled by `near::view::map`, as are the fields below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    /// What it is doing in plain words, as the text output says it; never a raw command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_at: Option<Ts>,
    /// A session's desk on the room map (a subagent sits at its session's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<super::near::Desk>,
    /// A session's room mates, the one it hears first first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub near: Vec<String>,
    /// Its questions for the owner still open, by id: the decisions it waits on and its requests to the owner.
    #[serde(skip)]
    pub owner_asks: Vec<String>,
    /// For a session on the room map: how many questions it and its subagents have open for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_you: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Running {
    pub command: String,
    pub since: Ts,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Room {
    /// The caller's handle, when it is in the room.
    pub me: Option<String>,
    pub members: Vec<RoomMember>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub teammates: Vec<super::team_chat::TeammateSession>,
    /// Who takes the owner's questions while the owner is away.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<Supervisor>,
    /// The room's traffic of the last day, oldest first (only with `messages`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<Message>,
}

struct Open {
    id: String,
    at: Ts,
    from: Option<Member>,
    from_label: String,
    to_label: String,
    to: Vec<String>,
    by: Option<Ts>,
    /// Accepted or running requests still wait on their result, but nobody is reminded about them.
    status: super::request::Status,
    /// The decision this request says is the same question (`room ask --covered-by D-n`).
    covered_by: Option<String>,
}

/// Requests of the last week that are not done or cancelled (a reply from someone else is done; accepted
/// and running ones stay, with their status).
fn open_requests(r: &dyn Reader, now: Ts) -> Result<Vec<Open>> {
    let recent = super::request::recent(r, now)?;
    let mut gone: BTreeMap<String, bool> = BTreeMap::new();
    let mut asker_gone = |m: &Message| -> Result<bool> {
        let key = format!("{}/{}", m.from_session.as_deref().unwrap_or(""), m.from_agent.as_deref().unwrap_or(""));
        if let Some(g) = gone.get(&key) {
            return Ok(*g);
        }
        let g = match (&m.from_session, &m.from_agent) {
            (_, Some(agent)) => r.run_by_agent(agent)?.is_none_or(|run| run.exec_state.is_ended()),
            (Some(session), None) => claim::session_live(r, session, now)?.is_none(),
            (None, None) => false,
        };
        gone.insert(key, g);
        Ok(g)
    };
    let mut open = Vec::new();
    for (e, _, status) in &recent {
        let m = msg::outgoing(e);
        // Nobody waits on the reply to an asker that is gone.
        if !status.is_final() && !asker_gone(&m)? {
            let covered = e.data.get("covered_by").and_then(Value::as_str).map(str::to_string);
            open.push((m, *status, covered));
        }
    }
    Ok(open
        .into_iter()
        .map(|(m, status, covered_by)| Open {
            status,
            at: m.at,
            from: m.from_session.clone().map(|session| Member { session, agent: m.from_agent.clone() }),
            from_label: m.from_name.clone().unwrap_or_else(|| m.from_actor.clone()),
            to_label: m.to.clone(),
            to: m.recipients.clone(),
            by: m.by,
            covered_by,
            id: m.id,
        })
        .collect())
}

fn due(by: Option<Ts>, now: Ts) -> String {
    match by {
        Some(b) if b < now => format!(", overdue since {b}"),
        Some(b) => format!(", due {b}"),
        None => String::new(),
    }
}

/// A loom call as the agent wrote it, without the `export LOOM_SESSION=…;` the PreToolUse hook prefixes.
fn unattributed(command: &str) -> &str {
    match command.strip_prefix("export LOOM_SESSION=").and_then(|rest| rest.split_once("; ")) {
        Some((_, cmd)) => cmd,
        None => command,
    }
}

/// A call shorter than this is not worth showing as what a member runs.
const RUNNING_AFTER: i64 = 3;

/// The Bash call a member is running: its newest call in flight, unless the member acted since it began (a call cut
/// off or denied never reaches PostToolUse, so its row would show "running since this morning").
fn running(calls: &[call::Call], m: &Member, now: Ts, acted: Option<Ts>) -> Option<Running> {
    calls
        .iter()
        .rev()
        .find(|c| c.session == m.session && c.agent == m.agent)
        .filter(|c| now.secs_since(c.at) >= RUNNING_AFTER && acted.is_none_or(|a| a <= c.at))
        .map(|c| {
            let mut command: String = c.command.chars().take(DOING_CHARS).collect();
            if c.command.chars().count() > DOING_CHARS {
                command.push('…');
            }
            Running { command, since: c.at }
        })
}

/// What a run is doing (its `run_activity` row): its newest event that is about the work, clipped.
fn doing(a: &RunActivity) -> Option<String> {
    let kind = a.doing_kind.as_deref()?;
    // A row an older writer kept (a desk file's name) is still never shown.
    if crate::domain::rollup::BOOKKEEPING.iter().any(|p| kind.starts_with(p)) {
        return None;
    }
    let what = match (kind, a.doing_subject.as_deref()) {
        (ty::TOOL_BASH, Some(s)) => unattributed(s).to_string(),
        (k, Some(s)) => format!("{k} {s}"),
        (k, None) => k.to_string(),
    };
    let mut s: String = what.chars().take(DOING_CHARS).collect();
    if what.chars().count() > DOING_CHARS {
        s.push('…');
    }
    Some(s)
}

/// A session silent this long is gone (two sessions quiet for 13 days, 96 and 97 unread, sat in every
/// `room who`): counted, not listed, unless asked for.
pub const GONE_AFTER: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// A session last seen `GONE_AFTER` ago or longer, with nothing of it waiting on the owner (an open question, or
/// words the owner hasn't read): `room who` counts it, the owner's desk folds it away.
pub fn gone(last_seen_at: Ts, now: Ts, waits_on_owner: bool) -> bool {
    !waits_on_owner && now.secs_since(last_seen_at) >= GONE_AFTER.as_secs() as i64
}

impl RoomMember {
    /// A session (never a subagent) quiet for longer than `GONE_AFTER` that asks the owner nothing.
    pub fn gone(&self, now: Ts) -> bool {
        let asks = self.waiting_on.iter().any(|w| w.contains("(owner)"));
        self.parent.is_none() && self.status == "quiet" && gone(self.last_seen_at, now, asks)
    }
}

/// Everyone in the room now: live sessions (orchestrator first, then by last sign of life) each followed by its
/// live subagents; with `messages`, the last day's traffic too.
pub fn who(r: &dyn Reader, ctx: &Ctx, messages: bool) -> Result<Room> {
    let quiet_after = ctx.cfg.lost_after()?.as_secs() as i64;
    let waits = Waits::read(r, ctx)?;
    let me = msg::me(r, ctx)?;
    let calls = call::in_flight(r, None)?;
    let mut sessions = r.live_sessions()?;
    sessions.sort_by_key(|s| (!s.is_orchestrator, std::cmp::Reverse(s.last_seen_at)));
    // The live runs and the claims are read once for the whole room, not once per session.
    let mut live_runs: BTreeMap<String, Vec<Run>> = BTreeMap::new();
    for run in r.runs(&RunQuery { states: live_states(), ..Default::default() })? {
        if let Some(sid) = run.session_id.clone() {
            live_runs.entry(sid).or_default().push(run);
        }
    }
    let work_claims = r.claims(None)?;
    let mut all_claims: BTreeMap<String, Vec<Claim>> = BTreeMap::new();
    for c in work_claims {
        all_claims.entry(c.session_id.clone()).or_default().push(c);
    }
    let on = OnItems::read(r, &all_claims);
    let mut members = Vec::new();
    for s in &sessions {
        let main = Member::main(&s.id);
        let label = msg::session_label(s);
        let runs = live_runs.remove(&s.id).unwrap_or_default();
        let session_run = runs.iter().find(|run| run.kind == RunKind::Session);
        let claims = all_claims.remove(&s.id).unwrap_or_default();
        // The inbox and each run's newest action come from rollups, not from the session's log.
        let inbox = r.inbox_counts(&s.id)?;
        let run_ids: Vec<String> = runs.iter().map(|run| run.id.clone()).collect();
        let activity: BTreeMap<String, RunActivity> =
            r.run_activity(&run_ids)?.into_iter().map(|a| (a.run_id.clone(), a)).collect();
        let session_act = session_run.and_then(|run| activity.get(&run.id));
        let claimed: BTreeSet<String> =
            claims.iter().filter(|c| c.kind == ClaimKind::Work).map(|c| c.target.clone()).collect();
        let work =
            on.of_session(claimed.into_iter().collect(), session_run.and_then(|run| run.work_id.clone()), &s.id)?;
        let (status, since) = match presence(r, &s.id)? {
            _ if ctx.now.secs_since(s.last_seen_at) > quiet_after => ("quiet".to_string(), Some(s.last_seen_at)),
            Some((state, since)) => (state, Some(since)),
            None => ("live".to_string(), None),
        };
        let mut row = RoomMember {
            handle: label.clone(),
            session_id: s.id.clone(),
            agent_id: None,
            parent: None,
            run_id: session_run.map(|run| run.id.clone()),
            kind: if s.is_guest() { "guest" } else { "session" }.into(),
            status,
            since,
            last_seen_at: s.last_seen_at,
            is_orchestrator: s.is_orchestrator,
            work,
            doing: session_act.and_then(doing),
            running: running(&calls, &main, ctx.now, session_act.and_then(|a| a.action_at)),
            waiting_on: Vec::new(),
            waiting: Vec::new(),
            queued: None,
            owes: Vec::new(),
            unread: msg::unread_of(r, &main, &inbox),
            claims: claims.len(),
            described: super::describe::written(r, &s.id)?,
            runtime: None,
            action: None,
            action_at: None,
            desk: None,
            near: Vec::new(),
            owner_asks: Vec::new(),
            needs_you: None,
        };
        waits.fill(&mut row, &main, session_run.map(|run| run.id.as_str()));
        members.push(row);
        let agents: Vec<&Run> =
            runs.iter().filter(|run| run.kind != RunKind::Session && run.agent_id.is_some()).collect();
        let session_runs = match agents.is_empty() {
            true => Vec::new(),
            false => r.runs(&RunQuery {
                session_id: Some(s.id.clone()),
                states: ExecState::ALL.to_vec(),
                ..Default::default()
            })?,
        };
        for run in agents {
            let m = Member { session: s.id.clone(), agent: run.agent_id.clone() };
            let act = activity.get(&run.id);
            let mut row = RoomMember {
                handle: format!("{label}/{}", super::names::agent_name_among(r, run, &session_runs)?),
                session_id: s.id.clone(),
                agent_id: run.agent_id.clone(),
                parent: Some(label.clone()),
                run_id: Some(run.id.clone()),
                kind: run.kind.as_str().to_string(),
                status: if run.exec_state == ExecState::Running {
                    "busy".into()
                } else {
                    run.exec_state.as_str().into()
                },
                since: Some(run.started_at),
                last_seen_at: run.last_seen_at,
                is_orchestrator: false,
                work: on.open(run.work_id.clone())?,
                doing: act.and_then(doing),
                running: running(&calls, &m, ctx.now, act.and_then(|a| a.action_at)),
                waiting_on: Vec::new(),
                waiting: Vec::new(),
                queued: None,
                owes: Vec::new(),
                unread: msg::unread_of(r, &m, &inbox),
                claims: 0,
                described: None,
                runtime: None,
                action: None,
                action_at: None,
                desk: None,
                near: Vec::new(),
                owner_asks: Vec::new(),
                needs_you: None,
            };
            waits.fill(&mut row, &m, Some(run.id.as_str()));
            members.push(row);
        }
    }
    let me = match &me {
        Some(m) => Some(msg::handle(r, m)?),
        None => None,
    };
    let messages = if messages {
        let mut all: Vec<Message> = r
            .events(&EventQuery {
                kinds: vec![ty::MSG_SENT.to_string()],
                since: Some(ctx.now.minus(msg::BROADCAST_FOR)),
                newest_first: true,
                limit: Some(ROOM_MESSAGES),
                ..Default::default()
            })?
            .iter()
            .map(msg::outgoing)
            .collect();
        all.reverse();
        all
    } else {
        Vec::new()
    };
    let teammates = super::team_chat::teammates(r, ctx)?;
    Ok(Room { me, members, teammates, supervisor: supervisor(r, ctx.now)?, messages })
}

/// Which items a member is on. A finished item (done or cancelled) is on nobody, and a session's own run
/// names an item another session claims only because a handoff moved the claim: the item is the receiver's.
struct OnItems<'a> {
    r: &'a dyn Reader,
    /// Each claimed item's session.
    claimed: BTreeMap<String, String>,
}

impl<'a> OnItems<'a> {
    fn read(r: &'a dyn Reader, claims: &BTreeMap<String, Vec<Claim>>) -> OnItems<'a> {
        let claimed = claims
            .values()
            .flatten()
            .filter(|c| c.kind == ClaimKind::Work)
            .map(|c| (c.target.clone(), c.session_id.clone()))
            .collect();
        OnItems { r, claimed }
    }

    /// The items still open.
    fn open(&self, items: impl IntoIterator<Item = String>) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for w in items {
            if !self.r.work(&w)?.is_some_and(|w| matches!(w.state, WorkState::Done | WorkState::Cancelled)) {
                out.push(w);
            }
        }
        Ok(out)
    }

    /// The open items `session` claims, and its own run's item unless another session claims that one.
    fn of_session(&self, claimed: Vec<String>, run: Option<String>, session: &str) -> Result<Vec<String>> {
        let run = run.filter(|w| self.claimed.get(w).is_none_or(|s| s == session) && !claimed.contains(w));
        self.open(claimed.into_iter().chain(run))
    }
}

/// What members wait on, read once for the whole room, every wait from a recorded fact: an owner decision it asked,
/// joined or waits on, a request nobody answered, a lease queue it is in.
struct Waits {
    open: Vec<Open>,
    decisions: Vec<Decision>,
    /// (session, run, decision) of each `decision.joined` / `decision.waiting` on an open decision.
    waited: Vec<(String, Option<String>, String)>,
    queued: Vec<(LockWait, usize, usize)>,
    now: Ts,
    fresh: std::time::Duration,
    /// The owner's id: a request to the owner names it in `to`.
    owner: String,
}

impl Waits {
    fn read(r: &dyn Reader, ctx: &Ctx) -> Result<Waits> {
        let decisions = r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })?;
        let waited = match decisions.iter().map(|d| d.opened_at).min() {
            Some(since) => r
                .events(&EventQuery {
                    kinds: vec![ty::DECISION_JOINED.into(), ty::DECISION_WAITING.into()],
                    since: Some(since),
                    ..Default::default()
                })?
                .into_iter()
                .filter_map(|e| Some((e.session_id?, e.run_id, e.decision_id?)))
                .collect(),
            None => Vec::new(),
        };
        Ok(Waits {
            open: open_requests(r, ctx.now)?,
            decisions,
            waited,
            queued: super::lock::queued(r, ctx.now)?,
            now: ctx.now,
            fresh: super::settings::duration(r, ctx.cfg, super::cards::FRESH_KEY)?,
            owner: ctx.cfg.me.id.clone(),
        })
    }

    /// A main agent (`m.agent` none) takes what its session did outside any subagent run. Requests show in
    /// `waiting_on` only while current: asked within `fresh`, due later, or while the member blocks on the reply
    /// (`room ask --wait`, `room wait`). Older ones were escalated or answered some other way, and a card naming
    /// them sends the reader after a wait nobody has. `owner_asks` has no such window: it is every question the
    /// owner has not answered yet.
    fn fill(&self, row: &mut RoomMember, m: &Member, run: Option<&str>) {
        let main = m.agent.is_none();
        let mine = |session: Option<&str>, by: Option<&str>| {
            session == Some(m.session.as_str()) && ((by.is_some() && by == run) || (main && by.is_none()))
        };
        // A lead's hand also counts what any run of its session asked or joined, so a subagent that ended
        // before the owner answered still raises it.
        let session = |s: Option<&str>| main && s == Some(m.session.as_str());
        for d in self.decisions.iter().filter(|d| d.kind != DecisionKind::Note) {
            let joined = |own: &dyn Fn(Option<&str>, Option<&str>) -> bool| {
                self.waited.iter().any(|(s, r, id)| *id == d.id && own(Some(s), r.as_deref()))
            };
            if mine(d.asked_by_session.as_deref(), d.run_id.as_deref()) || joined(&mine) {
                row.waiting_on.push(format!("{} (owner): {}", d.id, d.what));
                row.waiting.push(Waiting::Owner(d.id.clone()));
                row.owner_asks.push(d.id.clone());
            } else if session(d.asked_by_session.as_deref()) || joined(&|s, _| session(s)) {
                row.owner_asks.push(d.id.clone());
            }
        }
        let blocked = row.running.as_ref().is_some_and(|x| awaits_reply(&x.command));
        for o in &self.open {
            let current = blocked || o.at >= self.now.minus(self.fresh) || o.by.is_some_and(|b| b > self.now);
            let status = match o.status {
                super::request::Status::Open => String::new(),
                s => format!(" ({})", s.as_str()),
            };
            if o.from.as_ref() == Some(m) && current {
                row.waiting_on.push(format!("reply to {} from {}{status}{}", o.id, o.to_label, due(o.by, self.now)));
                row.waiting.push(Waiting::Reply(o.id.clone()));
            }
            // Unanswered is unanswered: no freshness window. A request covered by a decision is that question,
            // and is settled once the decision is.
            if o.from.as_ref() == Some(m) && o.to_label == self.owner {
                match &o.covered_by {
                    Some(d) if self.decisions.iter().any(|x| &x.id == d) => row.owner_asks.push(d.clone()),
                    Some(_) => {}
                    None => row.owner_asks.push(o.id.clone()),
                }
            }
            if o.to.contains(&m.key()) {
                row.owes.push(format!("{} from {}{status}{}", o.id, o.from_label, due(o.by, self.now)));
            }
        }
        if let Some((w, at, of)) =
            self.queued.iter().find(|(w, _, _)| mine(w.session_id.as_deref(), w.run_id.as_deref()))
        {
            let lock = format!("the {} lock", w.domain);
            row.waiting_on.push(format!("{lock} ({at} of {of} in the queue)"));
            row.waiting.push(Waiting::Lock(lock.clone()));
            row.queued = Some(lock);
        }
    }
}

/// Each session's open questions for the owner, its subagents' included, each id once: the hand at the owner's door.
pub fn owner_asks_by_session(room: &Room) -> std::collections::BTreeMap<String, std::collections::BTreeSet<String>> {
    let mut asks: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> = Default::default();
    for m in &room.members {
        asks.entry(m.session_id.clone()).or_default().extend(m.owner_asks.iter().cloned());
    }
    asks
}

/// A call that blocks until a room request is answered.
fn awaits_reply(command: &str) -> bool {
    command.contains("loom room wait")
        || (command.contains("loom room ask") && command.split_whitespace().any(|w| w.starts_with("--wait")))
}

/// `loom room ack`: what was posted, and for a handoff what moved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Acked {
    #[serde(flatten)]
    pub sent: Sent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer: Option<claim::Transfer>,
}

pub(super) fn addressed_to(r: &dyn Reader, orig: &Event, m: &Member) -> Result<bool> {
    let key = |m: &Member| format!("msg:{}:{}", orig.seq, m.key());
    Ok(r.has_dedupe(&key(m))? || (m.agent.is_some() && r.has_dedupe(&key(&Member::main(&m.session)))?))
}

/// The claims a handoff covers: its item, the item's open PRs and the PRs it names, their branches, the branches
/// it names, and the branches of the sender's runs on the item.
fn handoff_targets(r: &dyn Reader, orig: &Event, work: &str) -> Result<Vec<(ClaimKind, String)>> {
    let detail: HandoffDetail =
        orig.data.get("detail").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let mut out = vec![(ClaimKind::Work, work.to_string())];
    let mut prs: Vec<Pr> = r.prs(&PrQuery {
        work_id: Some(work.to_string()),
        states: vec![PrState::Open, PrState::Draft],
        ..Default::default()
    })?;
    for url in &detail.prs {
        match r.pr(url)? {
            Some(p) => prs.push(p),
            None => out.push((ClaimKind::Pr, url.clone())),
        }
    }
    for p in prs {
        out.extend(p.branch.clone().map(|b| (ClaimKind::Branch, b)));
        out.push((ClaimKind::Pr, p.url));
    }
    out.extend(detail.branches.iter().map(|b| (ClaimKind::Branch, b.clone())));
    if let Some(from) = &orig.session_id {
        let runs = r.runs(&RunQuery {
            session_id: Some(from.clone()),
            work_id: Some(work.to_string()),
            ..Default::default()
        })?;
        out.extend(runs.into_iter().filter_map(|run| run.branch).map(|b| (ClaimKind::Branch, b)));
    }
    Ok(out)
}

/// Acknowledges `M-n` for the caller, who must be one it reached. An ack of a handoff accepts it: every claim on
/// its item, PRs and branches moves to the caller's session in the same transaction, once (a second accept is
/// refused).
pub fn ack(tx: &mut dyn Tx, ctx: &Ctx, id: &str, text: Option<&str>) -> Result<Acked> {
    let orig = msg::original(&*tx, id)?;
    let id = format!("M-{}", orig.seq);
    let me = msg::me(&*tx, ctx)?.ok_or_else(|| Error::usage("ack from inside a session"))?;
    if !addressed_to(&*tx, &orig, &me)? {
        return Err(Error::refused(format!("{id} wasn't addressed to this session; only a recipient acks it")));
    }
    let kind: Kind = orig.data.get("kind").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    if kind != Kind::Handoff {
        return Err(Error::refused(format!(
            "{id} needs no ack: its receipt already says you saw it (`loom room show {id}`). Reply only with \
             something to add (`loom room reply --to {id} \"...\"`); ack is for accepting a handoff"
        )));
    }
    let mut transfer = None;
    let mut transfer_work: Option<String> = None;
    let mut detail = None;
    let mut default_text = "ack".to_string();
    if kind == Kind::Handoff {
        let accepted = replies(&*tx, &orig)?.into_iter().find(|m| m.kind == Kind::Ack && accepted(m));
        if let Some(a) = accepted {
            return Err(Error::refused(format!(
                "{id} was already accepted by {} ({})",
                a.from_name.unwrap_or(a.from_actor),
                a.id
            )));
        }
        let work = match orig.data.get("work").and_then(Value::as_str) {
            Some(w) => w.to_string(),
            None => took_over(tx, ctx, &orig)?,
        };
        let work = work.as_str();
        let targets = handoff_targets(&*tx, &orig, work)?;
        let t = claim::transfer(tx, ctx, orig.session_id.as_deref(), &me.session, &targets, &id)?;
        if let Some(sender) = orig.session_id.as_deref() {
            super::queue::drop_for_handoff(tx, ctx, sender, work)?;
        }
        super::team_handoff::on_accept(tx, ctx, &orig, work)?;
        default_text = format!("accepted {work}: {} claim(s) moved to me", t.moved.len());
        transfer_work = Some(work.to_string());
        if !t.kept.is_empty() {
            default_text.push_str(&format!("; {} held by another live session", t.kept.len()));
        }
        detail = Some(json!({
            "accepted": true,
            "moved": t.moved.iter().map(|c| format!("{} {}", c.kind.as_str(), c.target)).collect::<Vec<_>>(),
            "kept": t.kept.iter().map(|o| format!("{} {} ({})", o.claim.kind.as_str(), o.claim.target, o.claim.session_id)).collect::<Vec<_>>(),
        }));
        transfer = Some(t);
    }
    let text = text.map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).unwrap_or(default_text);
    let work = transfer_work.or_else(|| orig.data.get("work").and_then(Value::as_str).map(str::to_string));
    let sent = msg::post(
        tx,
        ctx,
        &Post { kind: Kind::Ack, text, reply_to: Some(id.clone()), work, detail, ..Default::default() },
    )?;
    msg::mark_seen(tx, ctx, &me, &[id])?;
    Ok(Acked { sent, transfer })
}

/// A teammate's hand-over of an item this board doesn't have: accepting it makes the item here.
fn took_over(tx: &mut dyn Tx, ctx: &Ctx, orig: &Event) -> Result<String> {
    let Some((_, from, _)) = super::team::origin(orig) else {
        return Err(Error::internal("handoff without work"));
    };
    let detail: msg::HandoffDetail =
        orig.data.get("detail").cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let theirs = detail.team_work.ok_or_else(|| Error::internal("a teammate's handoff without their item"))?;
    let note = orig.data.get("text").and_then(Value::as_str).unwrap_or_default();
    let label = detail.team_work_label.as_deref();
    super::team::take_over(tx, ctx, &theirs, label, &from.person, detail.title.as_deref(), note)
}

fn accepted(m: &Message) -> bool {
    m.detail.as_ref().and_then(|d| d.get("accepted")).and_then(Value::as_bool).unwrap_or(false)
}

/// Replies and acks to `orig`, oldest first.
pub fn replies(r: &dyn Reader, orig: &Event) -> Result<Vec<Message>> {
    Ok(replies_of(r, orig)?.iter().map(msg::outgoing).collect())
}

/// Replies and acks to `orig`, oldest first, found by their reply target (`event_reply_to`).
pub(super) fn replies_of(r: &dyn Reader, orig: &Event) -> Result<Vec<Event>> {
    r.events(&EventQuery {
        kinds: vec![ty::MSG_SENT.to_string()],
        after_seq: Some(orig.seq),
        reply_to: vec![format!("M-{}", orig.seq)],
        ..Default::default()
    })
}

/// The first reply or ack to `M-n` from someone other than the caller, if one arrived; it is marked seen for the
/// caller, so its hooks don't show it again. A reply that only says the request was accepted or is running,
/// or the asker's own follow-up (a cancel), is no answer to wait for.
pub fn take_reply(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Option<Message>> {
    let mut desks = super::desk::Memo::default();
    let orig = readable(&*tx, ctx, id, &mut desks)?;
    let me = msg::me(&*tx, ctx)?;
    let Some(reply) = answer_in(&orig, readable_replies(&*tx, ctx, &orig, &mut desks)?) else {
        return Ok(None);
    };
    if let Some(m) = &me {
        msg::mark_seen(tx, ctx, m, std::slice::from_ref(&reply.id))?;
    }
    Ok(Some(reply))
}

/// The reply among `replies` (oldest first) that answers `orig`: the first from someone other than its asker that
/// says more than that the request was accepted or is running. `room wait` and `loom wait reply` both wait for it.
pub fn answer_in(orig: &Event, replies: Vec<Message>) -> Option<Message> {
    let asker = msg::sender(orig);
    let by_asker = |m: &Message| {
        asker.as_ref().is_some_and(|a| m.from_session.as_deref() == Some(a.session.as_str()) && m.from_agent == a.agent)
    };
    replies.into_iter().find(|m| !by_asker(m) && !super::request::is_progress(m))
}

/// One delivery of a message: to whom, when it reached the inbox, when the member saw it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub to: String,
    pub delivered_at: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<Ts>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageView {
    pub message: Message,
    pub receipts: Vec<Receipt>,
    pub replies: Vec<Message>,
    /// A request's status: open, accepted, running, done or cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<super::request::Status>,
    /// How far it got on teammates' laptops, when it went to any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub team: Vec<super::team_receipts::Delivery>,
}

/// One message, its receipts and the replies the caller may read; a message the caller may not read is not found
/// (another session's desk thread, an unresolved ancestry).
pub fn show(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<MessageView> {
    let mut desks = super::desk::Memo::default();
    let orig = readable(r, ctx, id, &mut desks)?;
    let subject = format!("M-{}", orig.seq);
    let mut receipts = Vec::new();
    for e in r.events(&EventQuery {
        kinds: vec![ty::MSG_RECEIVED.to_string()],
        subject: Some(subject),
        ..Default::default()
    })? {
        let Some(session) = e.to_session.clone() else { continue };
        let m = Member { session, agent: e.data.get("to_agent").and_then(Value::as_str).map(str::to_string) };
        receipts.push(Receipt { to: msg::handle(r, &m)?, delivered_at: e.ts, seen_at: e.delivered_at });
    }
    let replies = readable_replies(r, ctx, &orig, &mut desks)?;
    let message = msg::outgoing(&orig);
    let status = match message.kind {
        Kind::Request | Kind::Handoff => Some(super::request::status(r, &orig)?),
        _ => None,
    };
    let team = super::team_receipts::deliveries(r, &format!("M-{}", orig.seq), orig.ts)?;
    Ok(MessageView { message, receipts, replies, status, team })
}

/// `M-n`'s `msg.sent`, when the caller may read it (`desk::visible`); otherwise not found, as if it weren't there.
pub fn readable(r: &dyn Reader, ctx: &Ctx, id: &str, desks: &mut super::desk::Memo) -> Result<Event> {
    let orig = msg::original(r, id)?;
    if super::desk::visible(ctx, super::desk::classify(r, ctx.cfg, &orig, desks)?.as_deref()) {
        Ok(orig)
    } else {
        Err(Error::not_found("message", id))
    }
}

/// The replies to `orig` the caller may read, oldest first.
pub fn readable_replies(
    r: &dyn Reader,
    ctx: &Ctx,
    orig: &Event,
    desks: &mut super::desk::Memo,
) -> Result<Vec<Message>> {
    let reader = MessageReader { agent: ctx.actor.kind == ActorKind::Agent, session: ctx.session_id.as_deref() };
    replies_visible_to(r, ctx.cfg, orig, reader, desks)
}

/// Who reads a message, for its desk: an agent in a session (or none), or a person.
#[derive(Clone, Copy, Debug)]
pub struct MessageReader<'a> {
    pub agent: bool,
    pub session: Option<&'a str>,
}

/// The replies to `orig` that `reader` may read, oldest first: what a service settling someone's wait applies.
pub fn replies_visible_to(
    r: &dyn Reader,
    cfg: &crate::config::Config,
    orig: &Event,
    reader: MessageReader<'_>,
    desks: &mut super::desk::Memo,
) -> Result<Vec<Message>> {
    let mut out = Vec::new();
    for reply in replies_of(r, orig)? {
        let desk = super::desk::classify(r, cfg, &reply, desks)?;
        if super::desk::visible_to(reader.agent, reader.session, desk.as_deref()) {
            out.push(msg::outgoing(&reply));
        }
    }
    Ok(out)
}

/// A work item's thread: every message about it the caller may read, oldest first.
pub fn thread(r: &dyn Reader, ctx: &Ctx, work: &str) -> Result<Vec<Message>> {
    let work = super::need_work(r, work)?.id;
    let mut desks = super::desk::Memo::default();
    let mut out = Vec::new();
    for e in
        r.events(&EventQuery { kinds: vec![ty::MSG_SENT.to_string()], work_id: Some(work), ..Default::default() })?
    {
        if super::desk::visible(ctx, super::desk::classify(r, ctx.cfg, &e, &mut desks)?.as_deref()) {
            out.push(msg::outgoing(&e));
        }
    }
    Ok(out)
}

/// An item's thread as the apps show it, with who a new message would reach.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ItemThread {
    pub work: String,
    pub title: String,
    pub messages: Vec<Message>,
    pub pins: Vec<pin::Pin>,
    pub artefacts: Vec<artefact::Artefact>,
    /// Who a message posted to the thread reaches now.
    pub reaches: super::item_reach::Reach,
}

pub fn item_thread(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<ItemThread> {
    let w = super::need_work(r, id)?;
    Ok(ItemThread {
        messages: thread(r, ctx, &w.id)?,
        pins: pin::list(r, Some(&w.id), false)?,
        artefacts: artefact::list(r, Some(&w.id))?,
        reaches: super::item_reach::preview(r, ctx, &w.id)?,
        work: w.id,
        title: w.title,
    })
}

/// `loom room secret`: the owner is asked (a command decision) to paste `what` into a session themselves, and
/// that session hears it is coming. The secret itself never passes through loom.
pub fn secret(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    for_spec: &str,
    what: &str,
    why: Option<&str>,
    work: Option<&str>,
) -> Result<(Decision, Sent)> {
    let what = what.trim();
    if what.is_empty() || credential_in(what).is_some() {
        return Err(Error::usage("name the secret (\"the QA DB password\"), never its value"));
    }
    let to = To::parse(&*tx, ctx, for_spec)?;
    let session = match &to {
        To::Session(s) => tx
            .session(s)?
            .map(|x| x.id)
            .or_else(|| {
                tx.sessions_since(ctx.now.minus(msg::WAITS_FOR))
                    .ok()?
                    .into_iter()
                    .find(|x| x.name.as_deref() == Some(s.as_str()))
                    .map(|x| x.id)
            })
            .ok_or_else(|| Error::usage(format!("no session {s:?}")))?,
        To::Agent(m) => m.session.clone(),
        _ => return Err(Error::usage("a secret goes to one session (--for <session>)")),
    };
    let label = match tx.session(&session)? {
        Some(s) => msg::session_label(&s),
        None => session.clone(),
    };
    let id8: String = session.chars().take(8).collect();
    let d = decide::ask(
        tx,
        ctx,
        &DecisionAsk {
            kind: DecisionKind::Command,
            what: format!("Paste {what} into session \"{label}\""),
            ask: format!(
                "Open session \"{label}\" ({id8}) and paste {what} into its prompt yourself; it uses it in one \
                 command's environment. loom never carries secrets between sessions."
            ),
            unblocks: why.map(str::trim).filter(|w| !w.is_empty()).unwrap_or("the session waiting on it").to_string(),
            options: vec![],
            gate_for: None,
            work_id: work.map(str::to_string),
        },
    )?;
    let sent = msg::post(
        tx,
        ctx,
        &Post {
            to: Some(for_spec.to_string()),
            text: format!(
                "The owner is asked ({}) to paste {what} into this session. Wait for it there; don't ask other \
                 sessions for it.",
                d.id
            ),
            work: work.map(str::to_string),
            ..Default::default()
        },
    )?;
    Ok((d, sent))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_doing_line_drops_the_hook_prefix() {
        assert_eq!(super::unattributed("export LOOM_SESSION=***; loom room who"), "loom room who");
        assert_eq!(super::unattributed("export LOOM_SESSION=*** LOOM_AGENT=***; loom msg list"), "loom msg list");
        assert_eq!(super::unattributed("cargo test"), "cargo test");
    }

    /// A stored desk file's name from an older writer's row is never what a run is doing.
    #[test]
    fn a_bookkeeping_row_is_never_shown_as_doing() {
        let row = |kind: &str| crate::store::RunActivity {
            run_id: "r1".into(),
            last_seq: 1,
            last_at: None,
            action_at: None,
            doing_kind: Some(kind.into()),
            doing_subject: Some("acme-plan.md".into()),
        };
        assert_eq!(super::doing(&row("artefact.added")), None);
        assert_eq!(super::doing(&row("file.changed")).as_deref(), Some("file.changed acme-plan.md"));
    }
}

/// "Owner away, supervisor X": while set, `--to owner` reaches X and every decision a session asks the owner is also
/// put to X as a request, so a question doesn't sit until the owner is back. It routes questions; it gives X none
/// of the owner's authority (gates stay the owner's).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Supervisor {
    pub session_id: String,
    pub handle: String,
    pub since: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Ts>,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// The supervisor now: the newest set or clear, unexpired, while its session is live.
pub fn supervisor(r: &dyn Reader, now: Ts) -> Result<Option<Supervisor>> {
    let last = r
        .events(&EventQuery {
            kinds: vec![ty::SUPERVISOR_SET.into(), ty::SUPERVISOR_CLEARED.into()],
            newest_first: true,
            limit: Some(1),
            ..Default::default()
        })?
        .pop();
    let Some(e) = last.filter(|e| e.kind == ty::SUPERVISOR_SET) else { return Ok(None) };
    let until: Option<Ts> = e.data.get("until").and_then(Value::as_str).and_then(|t| t.parse().ok());
    let Some(session_id) = e.subject.clone() else { return Ok(None) };
    if until.is_some_and(|u| u <= now) || !r.session(&session_id)?.is_some_and(|s| s.ended_at.is_none()) {
        return Ok(None);
    }
    Ok(Some(Supervisor {
        handle: msg::handle(r, &Member::main(&session_id))?,
        session_id,
        since: e.ts,
        until,
        by: e.actor_id.clone(),
        why: e.data.get("why").and_then(Value::as_str).map(str::to_string),
    }))
}

pub fn set_supervisor(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    spec: &str,
    until: Option<Ts>,
    why: Option<&str>,
) -> Result<Supervisor> {
    let session = match To::parse(&*tx, ctx, spec)? {
        To::Session(s) => tx
            .session(&s)?
            .filter(|x| x.ended_at.is_none())
            .map(|x| x.id)
            .or_else(|| {
                tx.live_sessions()
                    .ok()?
                    .into_iter()
                    .find(|x| x.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(&s)))
                    .map(|x| x.id)
            })
            .ok_or_else(|| Error::usage(format!("no live session {s:?}")))?,
        _ => return Err(Error::usage("a supervisor is one live session (`loom room who`)")),
    };
    let why = why.map(str::trim).filter(|w| !w.is_empty());
    let ev = ctx
        .event(ty::SUPERVISOR_SET)
        .subject(session.clone())
        .data(json!({"until": until.map(|u| u.to_string()), "why": why}));
    emit(tx, ctx, ev)?;
    let sup = supervisor(&*tx, ctx.now)?.ok_or_else(|| Error::internal("supervisor not set"))?;
    let until = sup.until.map(|u| format!(" until {u}")).unwrap_or_default();
    msg::post(
        tx,
        ctx,
        &Post {
            to: Some("all".into()),
            text: format!(
                "The owner is away: \"{}\" supervises{until}. Questions for the owner (`loom decide ask`, `--to owner`) \
                 also go to it; gates and owner-only actions still wait for the owner.",
                sup.handle
            ),
            ..Default::default()
        },
    )?;
    Ok(sup)
}

pub fn clear_supervisor(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Option<Supervisor>> {
    let was = supervisor(&*tx, ctx.now)?;
    if was.is_some() {
        emit(tx, ctx, ctx.event(ty::SUPERVISOR_CLEARED))?;
    }
    Ok(was)
}

/// A decision asked by a session other than the supervisor's is put to the supervisor as a request from the asker,
/// so its reply reaches the asker. Notes and command items (only the owner can run them) are left to the owner.
pub fn route_to_supervisor(tx: &mut dyn Tx, ctx: &Ctx, d: &Decision) -> Result<()> {
    if matches!(d.kind, DecisionKind::Note | DecisionKind::Command) || ctx.session_id.is_none() {
        return Ok(());
    }
    let Some(sup) = supervisor(&*tx, ctx.now)? else { return Ok(()) };
    if ctx.session_id.as_deref() == Some(sup.session_id.as_str()) {
        return Ok(());
    }
    let gate = d.gate_for.map(|g| format!(" It is a {g} gate: only the owner passes it.")).unwrap_or_default();
    let text = format!(
        "{} for the owner, who is away (you supervise): {} | {} | unblocks: {}.{gate} Reply with what the owner's rules \
         say (`loom room reply --to <this message>`), or tell the asker it waits for the owner.",
        d.id, d.what, d.ask, d.unblocks
    );
    let text: String = text.chars().take(msg::MAX_CHARS).collect();
    let post = Post {
        kind: Kind::Request,
        to: Some(sup.session_id.clone()),
        text,
        work: d.work_id.clone(),
        ..Default::default()
    };
    if let Err(e) = msg::post(tx, ctx, &post) {
        crate::errln!("loom: {} not routed to the supervisor: {}", d.id, e.message);
    }
    Ok(())
}

/// What `loom room search` and the board's search find: messages (all of history), pins and artefacts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub query: String,
    pub messages: Vec<Message>,
    pub pins: Vec<pin::Pin>,
    pub artefacts: Vec<artefact::Artefact>,
}

pub const SEARCH_LIMIT: usize = 100;

/// The newest matches judged for visibility: a message is found by its words over the whole history (each word, the
/// last one as a prefix), and the caller sees those it may read (`desk::visible`), newest first.
const SEARCH_SCAN: usize = 2000;

pub fn search(r: &dyn Reader, ctx: &Ctx, q: &str, work: Option<&str>, limit: usize) -> Result<Found> {
    let q = q.trim();
    if q.chars().count() < 2 {
        return Err(Error::usage("search for at least 2 characters"));
    }
    let work = match work {
        Some(w) => Some(super::need_work(r, w)?.id),
        None => None,
    };
    // The words index over every message ever sent (`event_fts`), not a scan of the newest few thousand.
    let mut messages = Vec::new();
    let mut memo = super::desk::Memo::default();
    let seqs = r.search_events(q, &[ty::MSG_SENT.to_string()], work.as_deref(), SEARCH_SCAN)?;
    for seq in seqs {
        let Some(e) = r.event(seq)? else { continue };
        if work.as_ref().is_some_and(|w| e.work_id.as_ref() != Some(w)) {
            continue;
        }
        if super::desk::visible(ctx, super::desk::classify(r, ctx.cfg, &e, &mut memo)?.as_deref()) {
            messages.push(msg::outgoing(&e));
            if messages.len() == limit {
                break;
            }
        }
    }
    let has = |s: &str| s.to_lowercase().contains(&q.to_lowercase());
    let pins = pin::list(r, None, true)?
        .into_iter()
        .filter(|p| work.is_none() || p.work == work)
        .filter(|p| has(&p.text))
        .collect();
    let artefacts = artefact::list(r, work.as_deref())?
        .into_iter()
        .filter(|a| has(&a.name) || a.note.as_deref().is_some_and(has))
        .collect();
    Ok(Found { query: q.to_string(), messages, pins, artefacts })
}

/// One item's conversation in the room.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ThreadSummary {
    pub work: String,
    pub title: String,
    pub messages: usize,
    pub open_requests: usize,
    pub last_at: Ts,
    pub last_from: String,
    pub last_text: String,
}

/// The room's day: traffic per member, the busiest threads, questions nobody answered, pins and artefacts added,
/// owner decisions asked and answered. `loom room digest` and the board's Room page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Digest {
    pub since: Ts,
    pub messages: usize,
    pub by_member: Vec<(String, usize)>,
    pub threads: Vec<ThreadSummary>,
    /// Requests and handoffs nobody answered, oldest first (`M-n from → to`).
    pub unanswered: Vec<String>,
    pub pins: Vec<pin::Pin>,
    pub artefacts: Vec<artefact::Artefact>,
    pub decisions_asked: usize,
    pub decisions_answered: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supervisor: Option<Supervisor>,
}

/// Threads of messages since `since`, busiest first.
pub fn threads(r: &dyn Reader, since: Ts) -> Result<Vec<ThreadSummary>> {
    let sent = r.events(&EventQuery { kinds: vec![ty::MSG_SENT.into()], since: Some(since), ..Default::default() })?;
    let answered: BTreeSet<String> =
        sent.iter().filter_map(|e| e.data.get("reply_to").and_then(Value::as_str).map(str::to_string)).collect();
    let mut by: std::collections::BTreeMap<String, ThreadSummary> = Default::default();
    for e in &sent {
        let Some(w) = e.work_id.clone() else { continue };
        let m = msg::outgoing(e);
        let open = matches!(m.kind, Kind::Request | Kind::Handoff) && !answered.contains(&m.id);
        let t = by.entry(w.clone()).or_insert_with(|| ThreadSummary {
            title: r.work(&w).ok().flatten().map(|x| x.title).unwrap_or_default(),
            work: w,
            messages: 0,
            open_requests: 0,
            last_at: m.at,
            last_from: String::new(),
            last_text: String::new(),
        });
        t.messages += 1;
        t.open_requests += usize::from(open);
        t.last_at = m.at;
        t.last_from = m.from_name.clone().unwrap_or(m.from_actor.clone());
        t.last_text = m.text.chars().take(160).collect();
    }
    let mut out: Vec<ThreadSummary> = by.into_values().collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.last_at));
    Ok(out)
}

pub fn digest(r: &dyn Reader, now: Ts, since: Ts) -> Result<Digest> {
    let sent = r.events(&EventQuery { kinds: vec![ty::MSG_SENT.into()], since: Some(since), ..Default::default() })?;
    let mut by_member: std::collections::BTreeMap<String, usize> = Default::default();
    for e in &sent {
        let m = msg::outgoing(e);
        *by_member.entry(m.from_name.unwrap_or(m.from_actor)).or_default() += 1;
    }
    let mut by_member: Vec<(String, usize)> = by_member.into_iter().collect();
    by_member.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let unanswered = open_requests(r, now)?
        .into_iter()
        .map(|o| format!("{} from {} to {}{}", o.id, o.from_label, o.to_label, due(o.by, now)))
        .collect();
    let decisions = r.events(&EventQuery {
        kinds: vec![ty::DECISION_ASKED.into(), ty::DECISION_ANSWERED.into()],
        since: Some(since),
        ..Default::default()
    })?;
    Ok(Digest {
        since,
        messages: sent.len(),
        by_member,
        threads: threads(r, since)?,
        unanswered,
        pins: pin::list(r, None, true)?.into_iter().filter(|p| p.at >= since).collect(),
        artefacts: artefact::list(r, None)?.into_iter().filter(|a| a.at >= since).collect(),
        decisions_asked: decisions.iter().filter(|e| e.kind == ty::DECISION_ASKED).count(),
        decisions_answered: decisions.iter().filter(|e| e.kind == ty::DECISION_ANSWERED).count(),
        supervisor: supervisor(r, now)?,
    })
}

/// A label someone else chose, as one plain line for a text loom writes.
fn one_line(s: &str) -> String {
    let flat: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    flat.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect()
}

/// What one `chase` pass did.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Chased {
    pub resent: u32,
    pub escalated: u32,
    /// Owner decisions shown to their askers as stuck.
    #[serde(default)]
    pub stuck: u32,
}

/// When an open request is due: its `--by`, else `delivery.reply_by` after it was sent.
fn reply_due(o: &Open, reply_by: std::time::Duration) -> Ts {
    o.by.unwrap_or_else(|| o.at.plus(reply_by))
}

/// Requests nobody answered. Past their reply-by each is sent again once, to each recipient session's
/// inbox, which wakes it (the hooks module prompts on it, busy or idle). Still unanswered `delivery.escalate_after`
/// later, it goes once to the supervisor (else the orchestrator), or to the owner when that is the asker, a
/// recipient, or nobody; Home and Now then show the recipient as not answering (`not_answering`).
pub fn chase(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Chased> {
    let reply_by = super::settings::duration(&*tx, ctx.cfg, "delivery.reply_by")?;
    let after = super::settings::duration(&*tx, ctx.cfg, "delivery.escalate_after")?;
    let loom = Ctx { session_id: None, run_id: None, ..ctx.clone() };
    let mut done = Chased::default();
    for o in open_requests(&*tx, ctx.now)?.into_iter().filter(|o| o.status == super::request::Status::Open) {
        let due = reply_due(&o, reply_by);
        if due > ctx.now {
            continue;
        }
        let split = |key: &str| match key.split_once('/') {
            Some((s, a)) => (s.to_string(), Some(a.to_string())),
            None => (key.to_string(), None),
        };
        let others: Vec<&String> =
            o.to.iter()
                .filter(|key| {
                    let (session, agent) = split(key);
                    !own_request(&*tx, &o, &session, agent.as_deref())
                })
                .collect();
        if others.is_empty() {
            continue;
        }
        if !tx.has_dedupe(&format!("chase:{}", o.id))? {
            for key in others {
                let (session, agent) = split(key);
                let text = format!(
                    "{} from {} is still waiting for your reply (sent {}): answer with `loom room reply --to {} \"...\"`, \
                     or say you can't",
                    o.id,
                    one_line(&o.from_label),
                    super::cards::ago(ctx.now, o.at),
                    o.id
                );
                let mut data = json!({"msg": o.id, "text": text, "from": o.from_label});
                if let Some(a) = &agent {
                    data["to_agent"] = a.as_str().into();
                }
                let ev = loom
                    .event(ty::MSG_CHASED)
                    .subject(o.id.clone())
                    .data(data)
                    .dedupe(format!("chase:{}:{key}", o.id))
                    .notify(Some(&session));
                emit(tx, &loom, ev)?;
            }
            let ev = loom.event(ty::MSG_CHASED).subject(o.id.clone()).data(json!({"to": o.to}));
            emit(tx, &loom, ev.dedupe(format!("chase:{}", o.id)))?;
            done.resent += 1;
            continue;
        }
        // Measured from the chase itself: after a sleep the chase and the escalation are still `after` apart.
        let chased_at = tx
            .events(&EventQuery {
                kinds: vec![ty::MSG_CHASED.to_string()],
                subject: Some(o.id.clone()),
                limit: Some(1),
                ..Default::default()
            })?
            .first()
            .map_or(due, |e| e.ts);
        if chased_at.plus(after) > ctx.now || tx.has_dedupe(&format!("escalate:{}", o.id))? {
            continue;
        }
        let asker = o.from.as_ref().map(|m| m.session.clone());
        let lead = match supervisor(&*tx, ctx.now)? {
            Some(s) => Some(s.session_id),
            None => tx.live_sessions()?.into_iter().find(|s| s.is_orchestrator).map(|s| s.id),
        };
        let to = match lead {
            Some(s) if Some(&s) != asker.as_ref() && !o.to.iter().any(|k| k.split('/').next() == Some(s.as_str())) => s,
            _ => "owner".to_string(),
        };
        let text = format!(
            "{} from {} to {} has had no reply since {}, also after loom sent it again: it needs someone to answer or \
             reroute it",
            o.id,
            one_line(&o.from_label),
            one_line(&o.to_label),
            super::cards::ago(ctx.now, o.at)
        );
        let p = msg::Post { kind: Kind::Fyi, to: Some(to.clone()), text, ..Default::default() };
        msg::post(tx, &loom, &p)?;
        let ev = loom.event(ty::MSG_ESCALATED).subject(o.id.clone()).data(json!({"to": to}));
        emit(tx, &loom, ev.dedupe(format!("escalate:{}", o.id)))?;
        done.escalated += 1;
    }
    done.stuck = stuck_decisions(tx, &loom)?;
    Ok(done)
}

/// An owner decision open past `delivery.decision_stuck_after` is shown once to the live session that asked
/// it (a decision once sat three hours unseen while its asker couldn't tell), so it can bring it to the owner again.
fn stuck_decisions(tx: &mut dyn Tx, loom: &Ctx) -> Result<u32> {
    let after = super::settings::duration(&*tx, loom.cfg, super::request::STUCK_KEY)?;
    let mut n = 0;
    for d in tx.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })? {
        let Some(asker) = d.asked_by_session.clone() else { continue };
        if d.kind == DecisionKind::Note || d.opened_at > loom.now.minus(after) {
            continue;
        }
        if tx.has_dedupe(&format!("stuck:{}", d.id))? || claim::session_live(&*tx, &asker, loom.now)?.is_none() {
            continue;
        }
        let text = format!(
            "{} has waited on the owner for {} with no answer (\"{}\"). Put it to the owner again: in your Needs-you \
             block and with AskUserQuestion naming {}, or improve it with `loom decide reword {}`",
            d.id,
            super::cards::ago(loom.now, d.opened_at).trim_end_matches(" ago"),
            one_line(&d.what),
            d.id,
            d.id
        );
        let p = msg::Post { kind: Kind::Fyi, to: Some(asker), text, work: d.work_id.clone(), ..Default::default() };
        msg::post(tx, loom, &p)?;
        let ev = loom.event(ty::MSG_CHASED).decision(&d.id).subject(d.id.clone()).data(json!({"stuck": d.id}));
        emit(tx, loom, ev.dedupe(format!("stuck:{}", d.id)))?;
        n += 1;
    }
    Ok(n)
}

/// Whether a reminder about `o` would go back to its own asker: the recipient is the asker (its finished
/// subagent's mail is the session's), or the asker's session got a subagent's question to everyone, a repo or an item.
/// Nobody is told "still waiting for your reply" about a question they asked.
fn own_request(r: &dyn Reader, o: &Open, session: &str, agent: Option<&str>) -> bool {
    let Some(asker) = &o.from else { return false };
    let reader = match agent {
        Some(a) if live_agent(r, a) => Member { session: session.to_string(), agent: Some(a.to_string()) },
        _ => Member::main(session),
    };
    let broadcast =
        o.to_label == "all" || o.to_label.starts_with("repo:") || super::item_reach::item_of(&o.to_label).is_some();
    reader == *asker || (asker.session == session && reader.agent.is_none() && broadcast)
}

/// A session that was sent a request again and escalated, and still hasn't answered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotAnswering {
    pub session_id: String,
    /// The session's name (or id prefix), and `/builder` for a subagent.
    pub name: String,
    pub request: String,
    pub from: String,
    /// When the request was sent.
    pub since: Ts,
    /// Why, as far as loom can tell, in words.
    pub why: String,
}

/// Escalated requests still unanswered, one row per recipient, oldest first.
pub fn not_answering(
    r: &dyn Reader,
    ctx: &Ctx,
    unreachable: &[super::reach::Unreachable],
) -> Result<Vec<NotAnswering>> {
    let mut out = Vec::new();
    for o in open_requests(r, ctx.now)?.into_iter().filter(|o| o.status == super::request::Status::Open) {
        if !r.has_dedupe(&format!("escalate:{}", o.id))? {
            continue;
        }
        for key in &o.to {
            let (session, agent) = match key.split_once('/') {
                Some((s, a)) => (s.to_string(), Some(a.to_string())),
                None => (key.clone(), None),
            };
            let m = Member { session: session.clone(), agent: agent.clone() };
            let why = match unreachable.iter().find(|u| u.session_id == session) {
                Some(u) => u.why.clone(),
                None if agent.as_deref().is_some_and(|a| !live_agent(r, a)) => {
                    "it is a subagent that isn't running; its parent session resumes it with SendMessage".to_string()
                }
                None => match presence(r, &session)? {
                    Some((state, since)) if state == "busy" => format!(
                        "it has been in one turn since {}; it reads messages after its next tool call",
                        super::cards::ago(ctx.now, since)
                    ),
                    Some(_) => "it was woken with the request again and hasn't replied".to_string(),
                    None => "it hasn't replied".to_string(),
                },
            };
            out.push(NotAnswering {
                session_id: session,
                name: msg::handle(r, &m)?,
                request: o.id.clone(),
                from: one_line(&o.from_label),
                since: o.at,
                why,
            });
        }
    }
    out.sort_by(|a, b| a.since.cmp(&b.since).then(a.request.cmp(&b.request)));
    Ok(out)
}

fn live_agent(r: &dyn Reader, agent: &str) -> bool {
    r.run_by_agent(agent).ok().flatten().is_some_and(|run| run.exec_state.is_live())
}
