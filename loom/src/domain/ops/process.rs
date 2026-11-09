//! The long-lived processes sessions leave on the laptop (CER-200): dev servers, OrbStack for Testcontainers. Each
//! shows with the session that owns it and, once that session is gone or has been idle for `[coord] process_idle`,
//! a hint to stop it. A process is registered (`loom run register-process`) or found: a TCP listener whose working
//! directory is under the clones, owned by the live session or run whose directory holds it, and OrbStack by name.

use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::domain::model::*;
use crate::error::Result;
use crate::host::Proc;
use crate::store::{HoldQuery, Reader, RunQuery};

pub const ORBSTACK: &str = "OrbStack";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ProcessView {
    pub pid: u32,
    pub name: String,
    pub ports: Vec<u16>,
    pub cwd: Option<String>,
    pub rss_bytes: Option<u64>,
    /// The registration, when a session registered it.
    pub hold: Option<String>,
    pub session_id: Option<String>,
    pub holder: Option<String>,
    pub alive: bool,
    /// "Kaze has been idle 3h: stop it with `kill 4242`".
    pub stop_hint: Option<String>,
}

/// What the host showed, for `view`.
pub struct Seen<'a> {
    pub listeners: &'a [Proc],
    pub orbstack: &'a [Proc],
    pub host: &'a str,
    pub alive: &'a dyn Fn(u32) -> bool,
}

fn owner_by_dir(r: &dyn Reader, cwd: &str) -> Result<Option<String>> {
    let mut best: Option<(usize, String)> = None;
    let mut consider = |dir: Option<&str>, session: Option<&String>| {
        if let (Some(d), Some(s)) = (dir, session) {
            let d = d.trim_end_matches('/');
            if (cwd == d || cwd.starts_with(&format!("{d}/"))) && best.as_ref().is_none_or(|(n, _)| d.len() > *n) {
                best = Some((d.len(), s.clone()));
            }
        }
    };
    for s in r.live_sessions()? {
        consider(s.cwd.as_deref(), Some(&s.id));
    }
    for run in r.runs(&RunQuery { states: super::live_states(), ..Default::default() })? {
        consider(run.cwd.as_deref(), run.session_id.as_ref());
    }
    Ok(best.map(|(_, s)| s))
}

fn hint(r: &dyn Reader, ctx: &Ctx, session: Option<&str>, stop: &str) -> Result<Option<String>> {
    let idle_for = ctx.cfg.coord.process_idle()?;
    let Some(s) = session else { return Ok(Some(format!("no session owns it: {stop}"))) };
    let who = super::msg::handle(r, &super::msg::Member::main(s))?;
    if super::claim::session_live(r, s, ctx.now)?.is_none() {
        return Ok(Some(format!("{who} has ended: {stop}")));
    }
    if let Some((state, since)) = super::room::presence(r, s)?
        && state == "idle"
        && ctx.now.secs_since(since) >= idle_for.as_secs() as i64
    {
        let h = ctx.now.secs_since(since) / 3600;
        return Ok(Some(format!("{who} has been idle {h}h: {stop}")));
    }
    Ok(None)
}

fn under(cwd: &str, dir: &std::path::Path) -> bool {
    std::path::Path::new(cwd).starts_with(dir)
}

pub fn view(r: &dyn Reader, ctx: &Ctx, seen: &Seen) -> Result<Vec<ProcessView>> {
    let mut out = Vec::new();
    let registered = r.holds(&HoldQuery { kinds: vec![HoldKind::Process], ..Default::default() })?;
    let mine_host = |h: &Hold| h.host.as_deref().is_none_or(|x| x == seen.host);
    for h in registered.iter().filter(|h| mine_host(h)) {
        let Ok(pid) = h.value.parse::<u32>() else { continue };
        let p = seen.listeners.iter().chain(seen.orbstack).find(|p| p.pid == pid);
        let alive = (seen.alive)(pid);
        let stop = format!("stop it with `kill {pid}`, then `loom claim drop {}`", h.id);
        out.push(ProcessView {
            pid,
            name: h.label.clone().unwrap_or_else(|| p.map(|p| p.command.clone()).unwrap_or_default()),
            ports: p.map(|p| p.ports.clone()).unwrap_or_default(),
            cwd: p.and_then(|p| p.cwd.clone()),
            rss_bytes: p.and_then(|p| p.rss_bytes),
            hold: Some(h.id.clone()),
            session_id: h.session_id.clone(),
            holder: super::hold::holder(r, h)?,
            alive,
            stop_hint: if alive { hint(r, ctx, h.session_id.as_deref(), &stop)? } else { None },
        });
    }
    let known = |pid: u32, out: &[ProcessView]| out.iter().any(|v| v.pid == pid);
    let clones = ctx.cfg.gh.clone_dir("").ok();
    for p in seen.listeners {
        let Some(cwd) = p.cwd.as_deref() else { continue };
        if known(p.pid, &out) || !clones.as_deref().is_some_and(|d| under(cwd, d)) {
            continue;
        }
        let session = owner_by_dir(r, cwd)?;
        let stop = format!("stop it with `kill {}`", p.pid);
        out.push(ProcessView {
            pid: p.pid,
            name: p.command.clone(),
            ports: p.ports.clone(),
            cwd: Some(cwd.to_string()),
            rss_bytes: p.rss_bytes,
            hold: None,
            holder: match &session {
                Some(s) => Some(super::msg::handle(r, &super::msg::Member::main(s))?),
                None => None,
            },
            stop_hint: hint(r, ctx, session.as_deref(), &stop)?,
            session_id: session,
            alive: true,
        });
    }
    if let Some(first) = seen.orbstack.first()
        && !seen.orbstack.iter().any(|p| known(p.pid, &out))
    {
        let rss = seen.orbstack.iter().filter_map(|p| p.rss_bytes).sum::<u64>();
        let needs =
            registered.iter().any(|h| h.label.as_deref().is_some_and(|l| l.to_lowercase().contains("orbstack")));
        out.push(ProcessView {
            pid: first.pid,
            name: ORBSTACK.into(),
            ports: Vec::new(),
            cwd: None,
            rss_bytes: (rss > 0).then_some(rss),
            hold: None,
            session_id: None,
            holder: None,
            alive: true,
            stop_hint: (!needs)
                .then(|| "no session registered it: `orb stop` when no Docker test is running".to_string()),
        });
    }
    Ok(out)
}
