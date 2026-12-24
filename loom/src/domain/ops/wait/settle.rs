//! Settling waits: the machine is probed before the write transaction (a port's connect can take its whole timeout),
//! and the transaction only reads loom's record, compares what happened with the deadline and records the end.

use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use serde_json::json;

use super::check::{fresh_pr, happened, on_machine};
use super::{PinnedBy, Trigger, Wait, WaitState, end, get, same, seen_key, unsettled};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::ops::{Ctx, emit};
use crate::error::Result;
use crate::store::{Reader, Tx};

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

/// The machine as sampled at `at` for some waits' processes and ports; a wait whose process or port was not
/// sampled stays armed until a settle that sampled it.
#[derive(Clone, Debug)]
pub struct Probes {
    pub at: Ts,
    running: HashMap<u32, bool>,
    listening: HashMap<u16, bool>,
}

impl Probes {
    /// Samples the processes and ports `triggers` wait on. Run it outside any transaction.
    pub fn take<'a>(triggers: impl IntoIterator<Item = &'a Trigger>, machine: &dyn Machine, at: Ts) -> Probes {
        let mut probes = Probes::none(at);
        for t in triggers {
            match t {
                Trigger::Process { pid } => {
                    probes.running.entry(*pid).or_insert_with(|| machine.is_running(*pid));
                }
                Trigger::Port { port } => {
                    probes.listening.entry(*port).or_insert_with(|| machine.is_listening(*port));
                }
                _ => {}
            }
        }
        probes
    }

    /// No sample: what settles waits on loom's record alone.
    pub fn none(at: Ts) -> Probes {
        Probes { at, running: HashMap::new(), listening: HashMap::new() }
    }

    pub(super) fn running(&self, pid: u32) -> Option<bool> {
        self.running.get(&pid).copied()
    }

    pub(super) fn listening(&self, port: u16) -> Option<bool> {
        self.listening.get(&port).copied()
    }
}

/// Settles one armed wait: it fires when its trigger happened by the deadline, times out once the deadline passed
/// without that, and otherwise stays armed. An ended wait comes back as it is.
pub fn settle(tx: &mut dyn Tx, ctx: &Ctx, id: &str, probes: &Probes) -> Result<Wait> {
    let wait = get(&*tx, id)?;
    if wait.state != WaitState::Armed {
        return Ok(wait);
    }
    record_sighting(tx, ctx, &wait)?;
    let (kind, data) = match happened(&*tx, ctx.cfg, &wait, probes, ctx.now)? {
        Some(h) if h.at <= wait.deadline => {
            (ty::WAIT_FIRE, json!({"outcome": h.found.outcome, "detail": h.found.detail, "at": h.at}))
        }
        _ if ctx.now >= wait.deadline => (ty::WAIT_TIMEOUT, json!({})),
        _ => return Ok(wait),
    };
    end(tx, ctx, &wait, kind, data)?;
    get(&*tx, &wait.id)
}

/// The wait as `probes` show it ended, for a settle the database couldn't record: fired when they show its process
/// or port trigger happened by the deadline. Other triggers need loom's record, so they come back as they are.
pub fn fired_unrecorded(wait: &Wait, probes: &Probes) -> Option<Wait> {
    let h = on_machine(&wait.trigger, probes).filter(|h| h.at <= wait.deadline)?;
    let mut w = wait.clone();
    w.state = WaitState::Fired;
    w.found = Some(h.found);
    w.ended_at = Some(h.at);
    Some(w)
}

/// Records, once per wait, that the PR's fresh row shows the wait's pinned commit as its head (`wait.seen`): rows are
/// overwritten by the next sync, so the sighting is kept where every process that settles the wait reads it. A pin
/// read from GitHub was sighted as it was armed.
fn record_sighting(tx: &mut dyn Tx, ctx: &Ctx, wait: &Wait) -> Result<()> {
    let (Some(url), Some(pin)) = (wait.trigger.pr(), wait.trigger.head()) else { return Ok(()) };
    if wait.pinned_by == Some(PinnedBy::Github) {
        return Ok(());
    }
    let shown = fresh_pr(&*tx, wait, url)?.and_then(|p| p.head_sha).filter(|head| same(head, pin));
    let Some(head) = shown else { return Ok(()) };
    let event = ctx
        .event(ty::WAIT_SEEN)
        .subject(wait.id.clone())
        .data(json!({"head": head}))
        .work(wait.work.as_deref())
        .session(wait.session.as_deref())
        .run(wait.run.as_deref())
        .dedupe(seen_key(wait));
    emit(tx, ctx, event)?;
    Ok(())
}

/// Settles every detached wait the session armed; the inbox read that follows delivers what ended.
pub fn settle_session(tx: &mut dyn Tx, ctx: &Ctx, session: &str, probes: &Probes) -> Result<()> {
    for w in unsettled(&*tx, Some(session))?.into_iter().filter(|w| w.detached) {
        settle(tx, ctx, &w.id, probes)?;
    }
    Ok(())
}

/// Settles every unsettled wait, whoever armed it: what `loom serve` runs each minute, so a wait whose session went
/// away or whose `loom wait` was killed still ends by its deadline.
pub fn sweep(tx: &mut dyn Tx, ctx: &Ctx, probes: &Probes) -> Result<()> {
    for w in unsettled(&*tx, None)? {
        settle(tx, ctx, &w.id, probes)?;
    }
    Ok(())
}

/// Settles the waits on `prs` from the rows a sync just wrote, and every wait past its deadline: a wait whose
/// `loom wait` is gone still ends, with no GitHub call of its own.
pub fn settle_synced(tx: &mut dyn Tx, ctx: &Ctx, prs: &[String]) -> Result<()> {
    let probes = Probes::none(ctx.now);
    let due = |w: &Wait| w.deadline <= ctx.now || w.trigger.pr().is_some_and(|p| prs.iter().any(|u| u == p));
    for w in unsettled(&*tx, None)?.into_iter().filter(due) {
        settle(tx, ctx, &w.id, &probes)?;
    }
    Ok(())
}

/// The PRs unsettled waits watch, each once: what `loom serve` fetches before its sweep.
pub fn pr_targets(r: &dyn Reader) -> Result<Vec<String>> {
    let prs: BTreeSet<String> =
        unsettled(r, None)?.into_iter().filter_map(|w| w.trigger.pr().map(str::to_string)).collect();
    Ok(prs.into_iter().collect())
}
