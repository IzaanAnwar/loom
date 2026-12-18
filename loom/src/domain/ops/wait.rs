//! Waits (Weft §6.5): an agent says what it waits for instead of looking again and again. A wait is armed once,
//! checked mechanically against loom's facts (a PR's head and CI, an ask, a reply) or the machine (a process, a
//! port, the clock), and fires once, with no model call spent on the looking. A blocking `loom wait` returns when
//! it fires; a detached one is checked whenever its session's inbox is read, and its fire wakes the session once.
//! Nothing waits forever: at its deadline a wait times out, and says so.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

pub const DEADLINE_DEFAULT: Duration = Duration::from_secs(24 * 3600);
pub const DEADLINE_MAX: Duration = Duration::from_secs(7 * 86_400);

/// What a wait waits for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case", deny_unknown_fields)]
pub enum Trigger {
    /// CI finishes on this head of the PR.
    Ci {
        pr: String,
        head: String,
    },
    /// The PR gets a new head, merges or closes.
    Head {
        pr: String,
        head: String,
    },
    /// The ask is answered, done or dropped.
    Ask {
        decision: String,
    },
    /// A reply to the message arrives.
    Reply {
        message: String,
    },
    /// The process exits.
    Process {
        pid: u32,
    },
    /// Something listens on the port.
    Port {
        port: u16,
    },
    Timer {
        at: Ts,
    },
}

impl Trigger {
    pub fn describe(&self) -> String {
        match self {
            Trigger::Ci { pr, head } => format!("CI on {} of {pr}", short(head)),
            Trigger::Head { pr, head } => format!("a change of {pr} from {}", short(head)),
            Trigger::Ask { decision } => format!("an answer to {decision}"),
            Trigger::Reply { message } => format!("a reply to {message}"),
            Trigger::Process { pid } => format!("process {pid} to exit"),
            Trigger::Port { port } => format!("port {port} to listen"),
            Trigger::Timer { at } => format!("{at}"),
        }
    }
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// What only the machine knows: whether a process runs and whether a port listens.
pub trait Machine {
    fn is_running(&self, pid: u32) -> bool;
    fn is_listening(&self, port: u16) -> bool;
}

/// The machine loom runs on.
pub struct ThisMachine;

/// A connect to a local port that has not answered by then finds nothing listening.
const CONNECT_TIMEOUT: Duration = Duration::from_millis(300);

impl Machine for ThisMachine {
    fn is_running(&self, pid: u32) -> bool {
        crate::sys::alive(pid)
    }

    fn is_listening(&self, port: u16) -> bool {
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
        std::net::TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).is_ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitState {
    Armed,
    Fired,
    TimedOut,
    Cancelled,
}

/// What a fire found: a short word (`success`, `failure`, `answered`, `moved`, `exited`) and the detail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    pub outcome: String,
    pub detail: String,
}

impl Found {
    fn new(outcome: &str, detail: impl Into<String>) -> Found {
        Found { outcome: outcome.into(), detail: detail.into() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    /// `W-n`, n the seq of its `wait.arm`.
    pub id: String,
    pub trigger: Trigger,
    pub armed_at: Ts,
    pub deadline: Ts,
    pub session: Option<String>,
    pub run: Option<String>,
    pub work: Option<String>,
    /// Checked on its session's inbox reads, and its end wakes the session; otherwise a `loom wait` blocks on it.
    pub detached: bool,
    /// What the waiter does once it fires: the question it picks up with.
    pub then: Option<String>,
    pub state: WaitState,
    pub found: Option<Found>,
    pub ended_at: Option<Ts>,
}

/// A wait to arm.
#[derive(Clone, Debug)]
pub struct Arm {
    pub trigger: Trigger,
    pub deadline: Duration,
    pub detached: bool,
    pub then: Option<String>,
}

/// Arms a wait and checks it at once, so a trigger that already happened fires now (Weft WT2).
pub fn arm(tx: &mut dyn Tx, ctx: &Ctx, a: Arm, machine: &dyn Machine) -> Result<Wait> {
    if a.deadline.is_zero() || a.deadline > DEADLINE_MAX {
        return Err(Error::usage(format!("a wait ends within {} days", DEADLINE_MAX.as_secs() / 86_400)));
    }
    if a.detached && ctx.session_id.is_none() {
        return Err(Error::usage("a detached wait wakes its session, and this caller has none"));
    }
    if let Trigger::Ask { decision } = &a.trigger {
        super::need_decision(&*tx, decision)?;
    }
    let deadline = ctx.now.plus(a.deadline);
    let data = json!({"trigger": a.trigger, "deadline": deadline, "detached": a.detached, "then": a.then});
    let event = ctx.event(ty::WAIT_ARM).subject(a.trigger.describe()).data(data);
    let armed = emit(tx, ctx, event)?.ok_or_else(|| Error::internal("wait.arm was not written"))?;
    settle(tx, ctx, &format!("W-{}", armed.seq), machine)
}

/// Checks one armed wait and records its fire or its timeout; an ended wait comes back as it is.
pub fn settle(tx: &mut dyn Tx, ctx: &Ctx, id: &str, machine: &dyn Machine) -> Result<Wait> {
    let wait = get(&*tx, id)?;
    if wait.state != WaitState::Armed {
        return Ok(wait);
    }
    let (kind, data) = match check(&*tx, &wait, machine, ctx.now)? {
        Some(found) => (ty::WAIT_FIRE, json!({"outcome": found.outcome, "detail": found.detail})),
        None if ctx.now >= wait.deadline => (ty::WAIT_TIMEOUT, json!({})),
        None => return Ok(wait),
    };
    end(tx, ctx, &wait, kind, data)?;
    get(&*tx, id)
}

/// Settles every detached wait the session armed; the inbox read that follows delivers what fired.
pub fn settle_session(tx: &mut dyn Tx, ctx: &Ctx, session: &str, machine: &dyn Machine) -> Result<()> {
    for w in armed(&*tx, ctx.now, Some(session))?.into_iter().filter(|w| w.detached) {
        settle(tx, ctx, &w.id, machine)?;
    }
    Ok(())
}

/// Settles every armed wait, whoever armed it: what `loom serve` runs each minute, so a wait whose session went
/// away or whose `loom wait` was killed still ends by its deadline.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx) -> Result<()> {
    for w in armed(&*tx, ctx.now, None)? {
        settle(tx, ctx, &w.id, &ThisMachine)?;
    }
    Ok(())
}

pub fn cancel(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Wait> {
    let wait = get(&*tx, id)?;
    if wait.state != WaitState::Armed {
        return Err(Error::refused(format!("{id} has already ended ({:?})", wait.state)));
    }
    if ctx.actor.kind == ActorKind::Agent && wait.session.is_some() && ctx.session_id != wait.session {
        return Err(Error::refused(format!("{id} is another session's wait")));
    }
    end(tx, ctx, &wait, ty::WAIT_CANCEL, json!({}))?;
    get(&*tx, id)
}

fn end(tx: &mut dyn Tx, ctx: &Ctx, wait: &Wait, kind: &str, mut data: Value) -> Result<()> {
    data["wait"] = wait.id.clone().into();
    let mut event = ctx.event(kind).subject(wait.id.clone()).data(data).work(wait.work.as_deref());
    if wait.detached && kind != ty::WAIT_CANCEL {
        event = event.notify(wait.session.as_deref());
    }
    emit(tx, ctx, event.dedupe(format!("wait-end:{}", wait.id)))?;
    Ok(())
}

/// What the trigger finds now, or `None` while it has not happened.
fn check(r: &dyn Reader, w: &Wait, machine: &dyn Machine, now: Ts) -> Result<Option<Found>> {
    Ok(match &w.trigger {
        Trigger::Ci { pr, head } => {
            let Some(p) = r.pr(pr)? else { return Ok(None) };
            match moved(&p, head) {
                Some(found) => Some(found),
                None if p.ci == CiState::Success => {
                    Some(Found::new("success", format!("CI passed on {}", short(head))))
                }
                None if p.ci == CiState::Failure => Some(Found::new("failure", failed_checks(&p))),
                None => None,
            }
        }
        Trigger::Head { pr, head } => r.pr(pr)?.and_then(|p| moved(&p, head)),
        Trigger::Ask { decision } => r.decision(decision)?.filter(|d| d.state != DecisionState::Open).map(|d| {
            let detail = d.answer.clone().unwrap_or_else(|| format!("{decision} {}", d.state.as_str()));
            Found::new(d.state.as_str(), detail)
        }),
        Trigger::Reply { message } => {
            let q = EventQuery {
                kinds: vec![ty::MSG_SENT.into()],
                reply_to: vec![message.clone()],
                limit: Some(1),
                ..Default::default()
            };
            r.events(&q)?.first().map(|e| {
                let from = e.data.get("from_name").and_then(Value::as_str).unwrap_or(&e.actor_id).to_string();
                Found::new("replied", format!("{from} replied to {message}"))
            })
        }
        Trigger::Process { pid } => {
            (!machine.is_running(*pid)).then(|| Found::new("exited", format!("process {pid} exited")))
        }
        Trigger::Port { port } => {
            machine.is_listening(*port).then(|| Found::new("listening", format!("port {port} listens")))
        }
        Trigger::Timer { at } => (now >= *at).then(|| Found::new("due", format!("{at} came"))),
    })
}

/// The PR left the head the wait was armed on: a new head, a merge or a close.
fn moved(p: &Pr, head: &str) -> Option<Found> {
    match p.state {
        PrState::Merged => return Some(Found::new("merged", format!("{} merged", p.url))),
        PrState::Closed => return Some(Found::new("closed", format!("{} closed", p.url))),
        _ => {}
    }
    let now = p.head_sha.as_deref()?;
    (now != head).then(|| Found::new("moved", format!("{} moved from {} to {}", p.url, short(head), short(now))))
}

fn failed_checks(p: &Pr) -> String {
    let failed: Vec<&str> = p
        .checks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| matches!(c.get("conclusion").and_then(Value::as_str), Some("FAILURE" | "failure")))
        .filter_map(|c| c.get("name").and_then(Value::as_str))
        .collect();
    match failed.is_empty() {
        true => "CI failed".into(),
        false => format!("CI failed: {}", failed.join(", ")),
    }
}

pub fn get(r: &dyn Reader, id: &str) -> Result<Wait> {
    let seq = id
        .strip_prefix("W-")
        .and_then(|n| n.parse::<i64>().ok())
        .ok_or_else(|| Error::usage(format!("not a wait id: {id}")))?;
    let q =
        EventQuery { kinds: vec![ty::WAIT_ARM.into()], after_seq: Some(seq - 1), limit: Some(1), ..Default::default() };
    let armed = r.events(&q)?.into_iter().find(|e| e.seq == seq).ok_or_else(|| Error::not_found("wait", id))?;
    let ends = r.events(&EventQuery {
        kinds: END_KINDS.map(String::from).to_vec(),
        subject: Some(id.into()),
        ..Default::default()
    })?;
    fold(&armed, ends.first())
}

/// Armed waits, the session's or every session's, oldest first.
pub fn armed(r: &dyn Reader, now: Ts, session: Option<&str>) -> Result<Vec<Wait>> {
    let since = Some(now.minus(DEADLINE_MAX));
    let arms = r.events(&EventQuery {
        kinds: vec![ty::WAIT_ARM.into()],
        session_id: session.map(str::to_string),
        since,
        ..Default::default()
    })?;
    let ended: std::collections::HashSet<String> = r
        .events(&EventQuery { kinds: END_KINDS.map(String::from).to_vec(), since, ..Default::default() })?
        .into_iter()
        .filter_map(|e| e.subject)
        .collect();
    arms.iter().filter(|a| !ended.contains(&format!("W-{}", a.seq))).map(|a| fold(a, None)).collect()
}

const END_KINDS: [&str; 3] = [ty::WAIT_FIRE, ty::WAIT_TIMEOUT, ty::WAIT_CANCEL];

fn fold(armed: &Event, end: Option<&Event>) -> Result<Wait> {
    let field = |k: &str| armed.data.get(k).cloned().unwrap_or(Value::Null);
    let trigger: Trigger = serde_json::from_value(field("trigger"))?;
    let deadline: Ts = serde_json::from_value(field("deadline"))?;
    let (state, found) = match end {
        Some(e) if e.kind == ty::WAIT_FIRE => {
            let s = |k: &str| e.data.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            (WaitState::Fired, Some(Found { outcome: s("outcome"), detail: s("detail") }))
        }
        Some(e) if e.kind == ty::WAIT_TIMEOUT => (WaitState::TimedOut, None),
        Some(_) => (WaitState::Cancelled, None),
        None => (WaitState::Armed, None),
    };
    Ok(Wait {
        id: format!("W-{}", armed.seq),
        trigger,
        armed_at: armed.ts,
        deadline,
        session: armed.session_id.clone(),
        run: armed.run_id.clone(),
        work: armed.work_id.clone(),
        detached: field("detached").as_bool().unwrap_or(false),
        then: field("then").as_str().map(str::to_string),
        state,
        found,
        ended_at: end.map(|e| e.ts),
    })
}
