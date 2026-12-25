//! Waits (Weft §6.5): an agent says what it waits for instead of looking again and again. A wait is armed once,
//! checked mechanically against loom's facts (a PR's head and CI, an ask, a reply) or the machine (a process, a
//! port, the clock), and fires once, with no model call spent on the looking. A blocking `loom wait` returns when
//! it fires; a detached one is settled whenever its session's inbox is read and by `loom serve`'s sweep, and its
//! end wakes the session once. Nothing waits forever: at its deadline a wait times out, and says so.
//!
//! A wait fires only for a trigger that happened by its deadline. What loom records happens at its recorded time
//! (an answer, a reply, a timer, the last check of a CI run); what is only sampled (a process, a port, a PR's head)
//! happens at the sample, so a sample taken after the deadline is a timeout whatever it shows. A PR is judged only on
//! a row loom synced at or after the wait's `fresh_from`: the fetch made as it was armed, or a later one.
//!
//! A PR wait waits on one commit, pinned as it is armed (`pin`), and never asks who moved the branch: any head other
//! than the pin is a move once GitHub has shown the pin (`wait.seen`, or the pin among the PR's `commit.seen`), or on
//! a row synced `HEAD_SETTLE` after the arm, so GitHub's lag right after a push is never taken for one.

mod check;
mod settle;

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

pub use settle::{
    Machine, Probes, ThisMachine, fired_unrecorded, pr_targets, settle, settle_session, settle_synced, sweep,
};

pub const DEADLINE_DEFAULT: Duration = Duration::from_secs(24 * 3600);
pub const DEADLINE_MAX: Duration = Duration::from_secs(7 * 86_400);
/// How long GitHub may take to show a push: a head other than the pin, on a row synced this long after the arm, is a
/// move even when GitHub never showed the pin. GitHub normally shows a push within seconds; this bounds how late a
/// real move is reported when it doesn't.
pub const HEAD_SETTLE: Duration = Duration::from_secs(120);
/// How long a CI wait stays on a blocked hold after its checks finished before it ends as held.
pub const HELD_AFTER: Duration = Duration::from_secs(600);

/// Where a PR wait's commit came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinnedBy {
    /// `--head`.
    Flag,
    /// This clone's own push, which GitHub did not show yet.
    Push,
    /// GitHub's fresh read as the wait was armed: a sighting of the pin.
    Github,
}

/// This clone's newest push to a PR's branch: the commit it left on the remote-tracking ref, and when (`gh::pushed`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalPush {
    pub sha: String,
    pub at: Ts,
}

/// The commit a PR wait waits on: `--head` when given; else this clone's push when GitHub's fresh read does not show
/// it yet and it was made within `HEAD_SETTLE` before `now` (an older one says nothing about the branch now: someone
/// may have pushed since); else GitHub's head.
pub fn pin(flag: Option<&str>, github: &str, pushed: Option<&LocalPush>, now: Ts) -> (String, PinnedBy) {
    if let Some(head) = flag {
        return (head.to_string(), PinnedBy::Flag);
    }
    let settle_ms = HEAD_SETTLE.as_millis() as i64;
    match pushed {
        Some(p) if !same(&p.sha, github) && p.at.unix_ms() >= now.unix_ms() - settle_ms => {
            (p.sha.clone(), PinnedBy::Push)
        }
        _ => (github.to_string(), PinnedBy::Github),
    }
}

/// The key `wait.seen` is recorded under, once per wait, and found by.
pub(super) fn seen_key(w: &Wait) -> String {
    format!("wait-seen:{}", w.id)
}

/// Whether two shas name one commit: the shorter, of at least 7 hex digits, begins the longer.
pub(crate) fn same(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    short.len() >= 7 && long.to_ascii_lowercase().starts_with(&short.to_ascii_lowercase())
}

/// What a wait waits for. A field this loom doesn't know is ignored, and a kind it doesn't know (one a newer loom
/// armed) is `Unknown`: listed, cancellable and timed out at its deadline, never fired here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "snake_case")]
pub enum Trigger {
    /// CI finishes on this head of the PR: every check on it has an outcome.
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
    /// A reply that answers the message arrives (`room::answer_in`, as `room wait` waits for).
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
    #[serde(other)]
    Unknown,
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
            Trigger::Unknown => "something this loom can't check".to_string(),
        }
    }

    /// What it waits on, as `on` names it in its arm and its end.
    pub fn on(&self) -> &'static str {
        match self {
            Trigger::Ci { .. } => "ci",
            Trigger::Head { .. } => "head",
            Trigger::Ask { .. } => "ask",
            Trigger::Reply { .. } => "reply",
            Trigger::Process { .. } => "process",
            Trigger::Port { .. } => "port",
            Trigger::Timer { .. } => "timer",
            Trigger::Unknown => "unknown",
        }
    }

    /// The PR a CI or head wait watches.
    pub fn pr(&self) -> Option<&str> {
        match self {
            Trigger::Ci { pr, .. } | Trigger::Head { pr, .. } => Some(pr),
            _ => None,
        }
    }

    /// The commit a CI or head wait is pinned on.
    pub fn head(&self) -> Option<&str> {
        match self {
            Trigger::Ci { head, .. } | Trigger::Head { head, .. } => Some(head),
            _ => None,
        }
    }
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wait {
    /// `W-n`, n the seq of its `wait.arm`.
    pub id: String,
    pub trigger: Trigger,
    pub armed_at: Ts,
    pub deadline: Ts,
    /// A PR wait is judged only on a PR row synced at or after this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_from: Option<Ts>,
    /// Where a PR wait's commit came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_by: Option<PinnedBy>,
    pub session: Option<String>,
    pub run: Option<String>,
    pub work: Option<String>,
    /// Whether an agent armed it: a reply wait then reads only the replies its session may read.
    pub by_agent: bool,
    /// Settled on its session's inbox reads, and its end wakes the session; otherwise a `loom wait` blocks on it.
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
    /// For a PR wait: when loom fetched the PR from GitHub just before arming. A PR wait never arms without it: a
    /// stored row may name a head the branch has left.
    pub fetched_at: Option<Ts>,
    /// For a PR wait: where its commit came from (`pin`). Left out, it claims no sighting, as `Flag`.
    pub pinned_by: Option<PinnedBy>,
}

/// Arms a wait and settles it at once against `probes`, so a trigger that already happened fires now (Weft WT2).
pub fn arm(tx: &mut dyn Tx, ctx: &Ctx, a: Arm, probes: &Probes) -> Result<Wait> {
    check_deadline(a.deadline)?;
    if a.detached && ctx.session_id.is_none() {
        return Err(Error::usage("a detached wait wakes its session, and this caller has none"));
    }
    let trigger = canonical(&*tx, ctx, a.trigger)?;
    let fresh_from = match (trigger.pr(), a.fetched_at) {
        (Some(pr), None) => {
            return Err(Error::refused(format!(
                "a wait on {pr} arms only on a fresh read from GitHub, and there was none: nothing is armed"
            )));
        }
        (Some(_), at) => at,
        (None, _) => None,
    };
    let pinned_by = trigger.pr().map(|_| a.pinned_by.unwrap_or(PinnedBy::Flag));
    let deadline = ctx.now.plus(a.deadline);
    let data = json!({"trigger": trigger, "deadline": deadline, "fresh_from": fresh_from, "pinned_by": pinned_by,
        "detached": a.detached, "then": a.then});
    let event = ctx.event(ty::WAIT_ARM).subject(trigger.describe()).data(data);
    let armed = emit(tx, ctx, event)?.ok_or_else(|| Error::internal("wait.arm was not written"))?;
    settle(tx, ctx, &format!("W-{}", armed.seq), probes)
}

/// A wait's `--for`: more than nothing, and at most `DEADLINE_MAX`.
pub fn check_deadline(deadline: Duration) -> Result<()> {
    if deadline.is_zero() || deadline > DEADLINE_MAX {
        return Err(Error::usage(format!("a wait ends within {} days", DEADLINE_MAX.as_secs() / 86_400)));
    }
    Ok(())
}

/// The trigger with its ask or message named as loom names it, once the caller may read it: a reply wait on a
/// message the caller can't read is refused as not found, as `room show` refuses it.
fn canonical(r: &dyn Reader, ctx: &Ctx, trigger: Trigger) -> Result<Trigger> {
    Ok(match trigger {
        Trigger::Ask { decision } => Trigger::Ask { decision: super::need_decision(r, &decision)?.id },
        Trigger::Reply { message } => {
            let orig = super::room::readable(r, ctx, &message, &mut super::desk::Memo::default())?;
            Trigger::Reply { message: format!("M-{}", orig.seq) }
        }
        other => other,
    })
}

pub fn cancel(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Wait> {
    let wait = get(&*tx, id)?;
    if wait.state != WaitState::Armed {
        return Err(Error::refused(format!("{} has already ended ({:?})", wait.id, wait.state)));
    }
    if ctx.actor.kind == ActorKind::Agent && wait.session.is_some() && ctx.session_id != wait.session {
        return Err(Error::refused(format!("{} is another session's wait", wait.id)));
    }
    end(tx, ctx, &wait, ty::WAIT_CANCEL, json!({}))?;
    get(&*tx, &wait.id)
}

/// Records how `wait` ended as its waiter's event (its session and run), whoever settled it: the pre-bash guard
/// reads a run's ended waits. A detached wait's fire or timeout is an inbox item for its session.
fn end(tx: &mut dyn Tx, ctx: &Ctx, wait: &Wait, kind: &str, mut data: Value) -> Result<()> {
    data["wait"] = wait.id.clone().into();
    data["on"] = wait.trigger.on().into();
    let mut event = ctx
        .event(kind)
        .subject(wait.id.clone())
        .data(data)
        .work(wait.work.as_deref())
        .session(wait.session.as_deref())
        .run(wait.run.as_deref());
    if wait.detached && kind != ty::WAIT_CANCEL {
        event = event.notify(wait.session.as_deref());
    }
    emit(tx, ctx, event.dedupe(format!("wait-end:{}", wait.id)))?;
    Ok(())
}

/// The seq of `W-n`: a positive whole number, however it is written (`W-0007` is `W-7`).
fn seq_of(id: &str) -> Result<i64> {
    id.strip_prefix("W-")
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| Error::usage(format!("not a wait id: {id} (W-n)")))
}

pub fn get(r: &dyn Reader, id: &str) -> Result<Wait> {
    let seq = seq_of(id)?;
    let id = format!("W-{seq}");
    let q =
        EventQuery { kinds: vec![ty::WAIT_ARM.into()], after_seq: Some(seq - 1), limit: Some(1), ..Default::default() };
    let armed = r.events(&q)?.into_iter().find(|e| e.seq == seq).ok_or_else(|| Error::not_found("wait", &id))?;
    let ends = r.events(&EventQuery { kinds: end_kinds(), subject: Some(id), ..Default::default() })?;
    fold(&armed, ends.first())
}

/// Waits with no end recorded, the session's or every session's, oldest first, however long ago they were armed: one
/// past its deadline stays here until a settle records its timeout. An arm this loom can't read is left out and
/// said, so one bad record stops no inbox read and no sweep.
pub fn unsettled(r: &dyn Reader, session: Option<&str>) -> Result<Vec<Wait>> {
    let by_session =
        |kinds: Vec<String>| EventQuery { kinds, session_id: session.map(str::to_string), ..Default::default() };
    let arms = r.events(&by_session(vec![ty::WAIT_ARM.into()]))?;
    let ended: std::collections::HashSet<String> =
        r.events(&by_session(end_kinds()))?.into_iter().filter_map(|e| e.subject).collect();
    let open = arms.iter().filter(|a| !ended.contains(&format!("W-{}", a.seq)));
    Ok(open
        .filter_map(|a| match fold(a, None) {
            Ok(w) => Some(w),
            Err(e) => {
                crate::errln!("loom: W-{} is a wait record this loom can't read, left as it is: {}", a.seq, e.message);
                None
            }
        })
        .collect())
}

fn end_kinds() -> Vec<String> {
    [ty::WAIT_FIRE, ty::WAIT_TIMEOUT, ty::WAIT_CANCEL].map(String::from).to_vec()
}

fn fold(armed: &Event, end: Option<&Event>) -> Result<Wait> {
    let field = |k: &str| armed.data.get(k).cloned().unwrap_or(Value::Null);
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
        trigger: serde_json::from_value(field("trigger"))?,
        armed_at: armed.ts,
        deadline: serde_json::from_value(field("deadline"))?,
        fresh_from: serde_json::from_value(field("fresh_from"))?,
        pinned_by: serde_json::from_value(field("pinned_by")).ok().flatten(),
        session: armed.session_id.clone(),
        run: armed.run_id.clone(),
        work: armed.work_id.clone(),
        by_agent: armed.actor_id.starts_with("agent:"),
        detached: field("detached").as_bool().unwrap_or(false),
        then: field("then").as_str().map(str::to_string),
        state,
        found,
        ended_at: end.map(|e| e.ts),
    })
}
