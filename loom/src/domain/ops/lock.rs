use std::time::Duration;

use serde_json::json;

use crate::domain::event::ty;
use crate::domain::mask::mask_command;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

use super::{Ctx, emit};

/// The lease a prod tag for one service is cut under: `release:<[gh.repos] key>`.
pub const RELEASE: &str = "release:";

/// The lock domain as stored: `release:<service>` becomes `release:<key>` whether the service is named by its
/// key (`cm`), repo name or short name (`cert-manager`); other domains are as given.
/// A service released to one of `[coord] release_envs` too has a lease per env: `release:<service>-<env>`.
pub fn canonical(cfg: &crate::config::Config, domain: &str) -> Result<String> {
    let Some(service) = domain.strip_prefix(RELEASE) else { return Ok(domain.to_string()) };
    if let Some((key, _)) = cfg.gh.resolve_service(service) {
        return Ok(format!("{RELEASE}{key}"));
    }
    let per_env = cfg.coord.release_envs.iter().find_map(|env| {
        let base = service.strip_suffix(env.as_str())?.strip_suffix('-')?;
        cfg.gh.resolve_service(base).map(|(key, _)| format!("{RELEASE}{key}-{env}"))
    });
    per_env.ok_or_else(|| {
        let mut names: Vec<String> = cfg.gh.repos.keys().map(|k| format!("{RELEASE}{k}")).collect();
        if let (Some(env), Some(k)) = (cfg.coord.release_envs.first(), cfg.gh.repos.keys().next()) {
            names.push(format!("or {RELEASE}<service>-{env} ({RELEASE}{k}-{env})"));
        }
        Error::usage(format!(
            "release:{service}: not a service in loom.toml [gh.repos] (key, repo name or short name); valid: {}",
            names.join(", ")
        ))
    })
}

/// A release lease and who holds it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Lease {
    pub service: String,
    #[serde(flatten)]
    pub lock: Lock,
    pub session_id: Option<String>,
    pub session_name: Option<String>,
}

/// Release leases whose lease has not run out (a `lock run` renews its lease while its command runs).
pub fn release_leases(r: &dyn Reader, now: crate::clock::Ts) -> Result<Vec<Lease>> {
    let mut out = Vec::new();
    for l in r.locks()? {
        let Some(service) = l.domain.strip_prefix(RELEASE) else { continue };
        if l.lease_until <= now {
            continue;
        }
        let session_id = l.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().and_then(|run| run.session_id);
        let session_name = session_id.as_deref().map(|s| r.session(s)).transpose()?.flatten().and_then(|s| s.name);
        out.push(Lease { service: service.to_string(), lock: l, session_id, session_name });
    }
    Ok(out)
}

pub enum Acquire {
    Got(Lock),
    Held(Lock),
}

/// Who wants the lease, for how long.
pub struct Claim<'a> {
    pub domain: &'a str,
    pub ttl: Duration,
    pub pid: i64,
    pub host: &'a str,
    pub command: &'a str,
}

/// How many leases a domain admits at once: `loom capacity set <domain>`, else `[domain.X] holders` (default 1; a
/// release lease is always 1).
pub fn holders(r: &dyn Reader, cfg: &crate::config::Config, domain: &str) -> Result<u32> {
    if let Some(n) = super::capacity::settings(r)?.holders.get(domain) {
        return Ok((*n).max(1));
    }
    Ok(cfg.domain.get(domain).map_or(1, |d| d.holders.max(1)))
}

/// The rows a domain's leases are stored under: `heavy`, then `heavy#2` … for a domain with more holders.
fn slots(r: &dyn Reader, cfg: &crate::config::Config, domain: &str) -> Result<Vec<String>> {
    let n = holders(r, cfg, domain)?;
    Ok((1..=n).map(|n| if n == 1 { domain.to_string() } else { format!("{domain}#{n}") }).collect())
}

fn is_slot(row: &str, domain: &str) -> bool {
    row == domain
        || row.strip_prefix(domain).and_then(|r| r.strip_prefix('#')).is_some_and(|n| n.parse::<u32>().is_ok())
}

/// The domain's leases whose lease has not run out.
pub fn held(r: &dyn Reader, domain: &str, now: crate::clock::Ts) -> Result<Vec<Lock>> {
    Ok(r.locks()?.into_iter().filter(|l| is_slot(&l.domain, domain) && l.lease_until > now).collect())
}

/// A lease that ran out is kept for its running command at most this long after it was taken: a daemon left in the
/// command's process group never holds a slot for good.
pub const COMMAND_CEILING: Duration = Duration::from_secs(6 * 3600);

/// Whether a lease that ran out is still in use: its loom was killed and nothing renews it, but `running` says its
/// command goes on, and it was taken less than `COMMAND_CEILING` ago.
pub fn kept_for_command(l: &Lock, now: crate::clock::Ts, running: &dyn Fn(&Lock) -> bool) -> bool {
    l.child_pid.is_some() && now < l.acquired_at.plus(COMMAND_CEILING) && running(l)
}

/// The domain's leases still in use: unexpired, or run out and `kept_for_command`.
pub fn held_live(
    r: &dyn Reader,
    domain: &str,
    now: crate::clock::Ts,
    running: &dyn Fn(&Lock) -> bool,
) -> Result<Vec<Lock>> {
    Ok(r.locks()?
        .into_iter()
        .filter(|l| is_slot(&l.domain, domain) && (l.lease_until > now || kept_for_command(l, now, running)))
        .collect())
}

/// The lease `pid` on `host` holds in the domain.
fn mine(r: &dyn Reader, domain: &str, pid: i64, host: &str) -> Result<Option<Lock>> {
    Ok(r.locks()?.into_iter().find(|l| is_slot(&l.domain, domain) && l.pid == pid && l.host == host))
}

/// Takes a lease when one of the domain's `holders` is free, expired with no command of it running here, or on this
/// host with neither its holder nor its command's process group alive (`lock.reclaimed`).
pub fn try_acquire(tx: &mut dyn Tx, ctx: &Ctx, claim: &Claim, alive: &dyn Fn(&Lock) -> bool) -> Result<Acquire> {
    if !claim.domain.starts_with(RELEASE)
        && ctx.cfg.domain.get(claim.domain).map(|d| d.mode) != Some(DomainMode::Exclusive)
    {
        let names: Vec<&str> =
            ctx.cfg.domain.iter().filter(|(_, d)| d.mode == DomainMode::Exclusive).map(|(n, _)| n.as_str()).collect();
        return Err(Error::usage(format!(
            "{} is not an exclusive domain ({}, or release:<service>)",
            claim.domain,
            names.join(", ")
        )));
    }
    let mut first_held = None;
    let mut taken = None;
    let own = mine(&*tx, claim.domain, claim.pid, claim.host)?;
    for slot in slots(&*tx, ctx.cfg, claim.domain)? {
        if own.as_ref().is_some_and(|o| o.domain != slot) {
            continue;
        }
        let reclaimed = match tx.lock(&slot)? {
            None => None,
            Some(held) if held.pid == claim.pid && held.host == claim.host => Some((held, "same holder")),
            // A lease whose command still runs here is in use, whatever happened to its loom, up to the ceiling.
            Some(held)
                if held.lease_until < ctx.now
                    && !(held.host == claim.host && kept_for_command(&held, ctx.now, alive)) =>
            {
                Some((held, "lease expired"))
            }
            Some(held) if held.pr.is_none() && held.host == claim.host && !alive(&held) => {
                Some((held, "holder and its command are gone"))
            }
            Some(held) => {
                first_held.get_or_insert(held);
                continue;
            }
        };
        taken = Some((slot, reclaimed));
        break;
    }
    let Some((slot, reclaimed)) = taken else {
        return Ok(Acquire::Held(first_held.ok_or_else(|| crate::error::Error::internal("no lease slot"))?));
    };
    let lock = Lock {
        domain: slot,
        run_id: ctx.run_id.clone(),
        pid: claim.pid,
        child_pid: None,
        host: claim.host.to_string(),
        command: Some(mask_command(claim.command)),
        acquired_at: ctx.now,
        lease_until: ctx.now.plus(claim.ttl),
        pr: None,
    };
    tx.put_lock(&lock)?;
    let ev = ctx.event(ty::LOCK_ACQUIRED).subject(claim.domain);
    let data = json!({"pid": lock.pid, "host": lock.host, "lease_until": lock.lease_until, "command": lock.command});
    if let Some((prev, why)) = reclaimed.filter(|(_, why)| *why != "same holder") {
        let rc = ctx.event(ty::LOCK_RECLAIMED).subject(claim.domain).data(json!({
            "reason": why, "prev_pid": prev.pid, "prev_host": prev.host, "prev_run_id": prev.run_id, "pid": lock.pid
        }));
        emit(tx, ctx, rc)?;
    }
    emit(tx, ctx, ev.data(data))?;
    Ok(Acquire::Got(lock))
}

/// Records the command's pid once it is spawned.
pub fn set_child(tx: &mut dyn Tx, domain: &str, pid: i64, host: &str, child_pid: i64) -> Result<bool> {
    match mine(&*tx, domain, pid, host)? {
        Some(mut l) => {
            l.child_pid = Some(child_pid);
            tx.put_lock(&l)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

pub fn renew(tx: &mut dyn Tx, ctx: &Ctx, domain: &str, ttl: Duration, pid: i64, host: &str) -> Result<bool> {
    match mine(&*tx, domain, pid, host)? {
        Some(mut l) => {
            l.lease_until = ctx.now.plus(ttl);
            tx.put_lock(&l)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

/// Gives the lease back; `usage` is what a heavy command measurably cost (`build_cost::Sample`), learned from by the
/// next run of its kind.
pub fn release(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    domain: &str,
    pid: i64,
    host: &str,
    exit: Option<i32>,
    usage: Option<serde_json::Value>,
) -> Result<bool> {
    let Some(l) = mine(&*tx, domain, pid, host)? else { return Ok(false) };
    let released = tx.delete_lock(&l.domain, pid, host)?;
    if released {
        let held_ms = ctx.now.unix_ms() - l.acquired_at.unix_ms();
        let mut data = json!({"pid": pid, "host": host, "exit": exit, "held_ms": held_ms});
        if let Some(u) = usage {
            data["usage"] = u;
        }
        emit(tx, ctx, ctx.event(ty::LOCK_RELEASED).subject(domain).data(data))?;
    }
    Ok(released)
}

pub fn list(r: &dyn Reader) -> Result<Vec<Lock>> {
    r.locks()
}

/// The shared QA slot: `lock run qa` holds it for a deploy, `qa borrow` lends it to one PR for its pre-merge E2E.
pub const QA: &str = "qa";
/// A borrow longer than this keeps everyone else off QA for too long; return it and borrow again.
pub const BORROW_MAX: Duration = Duration::from_secs(3 * 3600);

/// Who holds QA now (a lease that has not run out), for the board and `loom coord`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct QaSlot {
    #[serde(flatten)]
    pub lock: Lock,
    /// The PR as people write it (`app#526`) when the slot is lent.
    pub pr_label: Option<String>,
    pub session_id: Option<String>,
    pub session_name: Option<String>,
}

pub fn qa_slot(r: &dyn Reader, cfg: &crate::config::Config, now: crate::clock::Ts) -> Result<Option<QaSlot>> {
    let Some(l) = r.lock(QA)?.filter(|l| l.lease_until > now) else { return Ok(None) };
    let session_id = l.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().and_then(|run| run.session_id);
    let session_name = session_id.as_deref().map(|s| r.session(s)).transpose()?.flatten().and_then(|s| s.name);
    let pr_label = l.pr.as_deref().map(|u| match r.pr(u) {
        Ok(Some(p)) => super::proof::label(cfg, &p),
        _ => u.to_string(),
    });
    Ok(Some(QaSlot { lock: l, pr_label, session_id, session_name }))
}

/// Whether the caller is the one who took `held`: its run, or a run of the same session. The owner may act on any.
fn is_holder(r: &dyn Reader, ctx: &Ctx, held: &Lock) -> Result<bool> {
    if ctx.is_human() {
        return Ok(true);
    }
    if held.run_id.is_some() && held.run_id == ctx.run_id {
        return Ok(true);
    }
    let session = held.run_id.as_deref().map(|id| r.run(id)).transpose()?.flatten().and_then(|run| run.session_id);
    Ok(session.is_some() && session == ctx.session_id)
}

/// Lends QA to `pr_url` until the lease runs out or `give_back`; a borrow needs no process alive. The same holder
/// borrowing the same PR again extends it. `alive` reclaims a `lock run qa` whose process died.
pub fn borrow(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    pr_url: &str,
    ttl: Duration,
    pid: i64,
    host: &str,
    alive: &dyn Fn(&Lock) -> bool,
) -> Result<Acquire> {
    if ctx.cfg.domain.get(QA).map(|d| d.mode) != Some(DomainMode::Exclusive) {
        return Err(Error::usage("loom.toml has no exclusive [domain.qa]: there is no shared QA slot to borrow"));
    }
    if ttl.is_zero() || ttl > BORROW_MAX {
        return Err(Error::usage(format!("--for is at most {}h", BORROW_MAX.as_secs() / 3600)));
    }
    if let Some(held) = tx.lock(QA)? {
        let expired = held.lease_until <= ctx.now;
        let extends = held.pr.as_deref() == Some(pr_url) && is_holder(tx, ctx, &held)?;
        let dead_run = held.pr.is_none() && held.host == host && !alive(&held);
        if !(expired || extends || dead_run) {
            return Ok(Acquire::Held(held));
        }
    }
    let label = match tx.pr(pr_url)? {
        Some(p) => super::proof::label(ctx.cfg, &p),
        None => pr_url.to_string(),
    };
    let lock = Lock {
        domain: QA.to_string(),
        run_id: ctx.run_id.clone(),
        pid,
        child_pid: None,
        host: host.to_string(),
        command: Some(format!("qa borrow {label}")),
        acquired_at: ctx.now,
        lease_until: ctx.now.plus(ttl),
        pr: Some(pr_url.to_string()),
    };
    tx.put_lock(&lock)?;
    let data =
        json!({"pid": pid, "host": host, "lease_until": lock.lease_until, "command": lock.command, "pr": pr_url});
    emit(tx, ctx, ctx.event(ty::LOCK_ACQUIRED).subject(QA).data(data))?;
    Ok(Acquire::Got(lock))
}

/// Ends a borrow (only `pr` when given): the holder's session or the owner. A `lock run qa` frees on its own.
pub fn give_back(tx: &mut dyn Tx, ctx: &Ctx, pr: Option<&str>) -> Result<Lock> {
    let held = tx.lock(QA)?.ok_or_else(|| Error::usage("QA is not borrowed"))?;
    let Some(lent) = held.pr.clone() else {
        return Err(Error::refused(format!(
            "QA is held by a running `loom lock run qa` (pid {} on {}), not a borrow; it frees when its command ends",
            held.pid, held.host
        )));
    };
    if pr.is_some_and(|p| p != lent) {
        return Err(Error::refused(format!("QA is lent to {lent}, not {}", pr.unwrap_or_default())));
    }
    if !is_holder(tx, ctx, &held)? {
        return Err(Error::refused(format!(
            "QA is lent to {lent} by another session; only it or the owner returns it"
        )));
    }
    tx.delete_lock(QA, held.pid, &held.host)?;
    let data = json!({"pid": held.pid, "host": held.host, "pr": lent, "returned": true});
    emit(tx, ctx, ctx.event(ty::LOCK_RELEASED).subject(QA).data(data))?;
    Ok(held)
}

/// A `lock run`'s place in the scheduler's queue (v3): position 1 is next, and an ETA from measured holds.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Place {
    pub position: usize,
    pub of: usize,
    pub eta_secs: Option<u64>,
    pub priority: i64,
}

/// A waiter that hasn't polled for this long is gone (a waiter polls every few hundred ms).
const WAIT_STALE: Duration = Duration::from_secs(120);
const HOLDS_SAMPLED: usize = 40;

/// The median hold of the domain's recent runs, in seconds.
pub fn typical_hold(r: &dyn Reader, domain: &str) -> Result<Option<u64>> {
    Ok(recent_holds(r, domain)?.map(|held| held[held.len() / 2]))
}

/// The 85th-percentile hold of the domain's recent runs, in seconds.
pub fn hold_p85(r: &dyn Reader, domain: &str) -> Result<Option<u64>> {
    Ok(recent_holds(r, domain)?.map(|held| held[((held.len() as f64 * 0.85).ceil() as usize).saturating_sub(1)]))
}

/// The domain's recent holds in seconds, sorted; `None` with fewer than three.
fn recent_holds(r: &dyn Reader, domain: &str) -> Result<Option<Vec<u64>>> {
    let q = crate::store::EventQuery {
        kinds: vec![ty::LOCK_RELEASED.into()],
        subject: Some(domain.into()),
        newest_first: true,
        limit: Some(HOLDS_SAMPLED),
        ..Default::default()
    };
    let mut held: Vec<u64> = r
        .events(&q)?
        .iter()
        .filter_map(|e| e.data.get("held_ms")?.as_i64())
        .map(|ms| (ms.max(0) / 1000) as u64)
        .collect();
    if held.len() < 3 {
        return Ok(None);
    }
    held.sort_unstable();
    Ok(Some(held))
}

/// Takes a lease in turn: release-blocking work first, then first come. A waiter keeps its place by asking again;
/// one behind the free slots stays queued and learns its position and ETA.
pub fn acquire_in_turn(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    claim: &Claim,
    priority: i64,
    alive: &dyn Fn(&Lock) -> bool,
) -> Result<std::result::Result<Lock, (Lock, Place)>> {
    stay_queued(tx, ctx, claim, priority)?;
    drop_gone_waiters(tx, ctx, claim, alive)?;
    let queue = tx.lock_waits(claim.domain)?;
    let position = queue.iter().position(|w| w.pid == claim.pid && w.host == claim.host).unwrap_or(0);
    let slots = holders(&*tx, ctx.cfg, claim.domain)? as usize;
    // A holder that died on this host frees its slot now (`try_acquire` reclaims it), not when its lease runs out.
    let busy = held(&*tx, claim.domain, ctx.now)?
        .into_iter()
        .filter(|l| !(l.pid == claim.pid && l.host == claim.host))
        .filter(|l| l.host != claim.host || l.pr.is_some() || alive(l))
        .count();
    let free = slots.saturating_sub(busy);
    if position < free {
        match try_acquire(tx, ctx, claim, alive)? {
            Acquire::Got(l) => {
                let mine = queue.iter().find(|w| w.pid == claim.pid && w.host == claim.host).map(|w| w.queued_at);
                tx.delete_lock_wait(claim.domain, claim.pid, claim.host)?;
                // How long the lease was waited for, so the time agents spend queued is measured.
                if let Some(since) = mine.filter(|q| ctx.now.secs_since(*q) >= 1) {
                    let data = json!({"domain": claim.domain, "waited_ms": ctx.now.unix_ms() - since.unix_ms()});
                    emit(tx, ctx, ctx.event(ty::LOCK_WAITED).subject(claim.domain).data(data))?;
                }
                return Ok(Ok(l));
            }
            Acquire::Held(l) => {
                return Ok(Err((l, place(&*tx, claim.domain, position, queue.len(), slots, priority)?)));
            }
        }
    }
    let first = held(&*tx, claim.domain, ctx.now)?.into_iter().next().ok_or_else(|| Error::internal("no holder"))?;
    Ok(Err((first, place(&*tx, claim.domain, position, queue.len(), slots, priority)?)))
}

/// The queue heavy runs wait in for one Cargo target folder.
pub fn target_queue(folder: &str) -> String {
    format!("target:{folder}")
}

/// Keeps `claim`'s place in its queue (`claim.domain`, such as a `target_queue`) and says how many live waiters are
/// ahead of it: release-blocking work first, then first come. Waiters gone quiet, or dead here, leave it.
pub fn ahead_in_queue(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    claim: &Claim,
    priority: i64,
    alive: &dyn Fn(&Lock) -> bool,
) -> Result<usize> {
    stay_queued(tx, ctx, claim, priority)?;
    drop_gone_waiters(tx, ctx, claim, alive)?;
    let queue = tx.lock_waits(claim.domain)?;
    Ok(queue.iter().position(|w| w.pid == claim.pid && w.host == claim.host).unwrap_or(0))
}

/// Takes out of `claim`'s queue the waiters that stopped asking, or whose process here is gone.
fn drop_gone_waiters(tx: &mut dyn Tx, ctx: &Ctx, claim: &Claim, alive: &dyn Fn(&Lock) -> bool) -> Result<()> {
    for w in tx.lock_waits(claim.domain)? {
        let gone = w.seen_at < ctx.now.minus(WAIT_STALE)
            || (w.host == claim.host
                && w.pid != claim.pid
                && !alive(&Lock {
                    domain: w.domain.clone(),
                    run_id: None,
                    pid: w.pid,
                    child_pid: None,
                    host: w.host.clone(),
                    command: None,
                    acquired_at: w.queued_at,
                    lease_until: ctx.now,
                    pr: None,
                }));
        if gone {
            tx.delete_lock_wait(&w.domain, w.pid, &w.host)?;
        }
    }
    Ok(())
}

fn place(r: &dyn Reader, domain: &str, position: usize, of: usize, slots: usize, priority: i64) -> Result<Place> {
    let eta_secs = typical_hold(r, domain)?.map(|t| t * (position / slots.max(1) + 1) as u64);
    Ok(Place { position: position + 1, of, eta_secs, priority })
}

/// Joins the queue, or keeps a waiter's place in it (`seen_at`) while something else holds it back.
pub fn stay_queued(tx: &mut dyn Tx, ctx: &Ctx, claim: &Claim, priority: i64) -> Result<()> {
    tx.put_lock_wait(&LockWait {
        domain: claim.domain.to_string(),
        pid: claim.pid,
        host: claim.host.to_string(),
        run_id: ctx.run_id.clone(),
        session_id: ctx.session_id.clone(),
        priority,
        command: Some(mask_command(claim.command)),
        queued_at: ctx.now,
        seen_at: ctx.now,
    })
}

/// Leaves the queue (a waiter that gave up or was stopped).
pub fn leave_queue(tx: &mut dyn Tx, domain: &str, pid: i64, host: &str) -> Result<()> {
    tx.delete_lock_wait(domain, pid, host)
}

/// Every fresh place in any lease's queue: the configured domains' and those of the leases held now.
pub fn fresh_waits(r: &dyn Reader, cfg: &crate::config::Config, now: crate::clock::Ts) -> Result<Vec<LockWait>> {
    let held = r.locks()?.into_iter().map(|l| l.domain.split('#').next().unwrap_or(&l.domain).to_string());
    let domains: std::collections::BTreeSet<String> = cfg.domain.keys().cloned().chain(held).collect();
    let mut out = Vec::new();
    for domain in domains {
        out.extend(r.lock_waits(&domain)?.into_iter().filter(|w| w.seen_at >= now.minus(WAIT_STALE)));
    }
    Ok(out)
}

/// Everyone queued for a held lease now, each with its place in that queue (from 1) and the queue's length.
pub fn queued(r: &dyn Reader, now: crate::clock::Ts) -> Result<Vec<(LockWait, usize, usize)>> {
    let domains: std::collections::BTreeSet<String> = r.locks()?.into_iter().map(|l| l.domain).collect();
    let mut out = Vec::new();
    for domain in domains {
        let live: Vec<LockWait> =
            r.lock_waits(&domain)?.into_iter().filter(|w| w.seen_at >= now.minus(WAIT_STALE)).collect();
        let of = live.len();
        out.extend(live.into_iter().enumerate().map(|(i, w)| (w, i + 1, of)));
    }
    Ok(out)
}

/// The waiters in `domain`'s queue that still ask.
pub fn waiting(r: &dyn Reader, domain: &str, now: crate::clock::Ts) -> Result<Vec<LockWait>> {
    Ok(r.lock_waits(domain)?.into_iter().filter(|w| w.seen_at >= now.minus(WAIT_STALE)).collect())
}

/// The scheduler's queue as `loom coord` and the board show it.
pub fn queue(r: &dyn Reader, domain: &str) -> Result<Vec<LockWait>> {
    r.lock_waits(domain)
}

/// The result cache: a heavy run that passed on this exact tree, command and test environment.
pub fn cached(r: &dyn Reader, ctx: &Ctx, key: &str) -> Result<Option<CachedRun>> {
    let ttl = super::settings::duration(r, ctx.cfg, "scheduler.cache_ttl")?;
    Ok(r.run_cache(key)?.filter(|c| c.at >= ctx.now.minus(ttl)))
}

pub fn remember_pass(tx: &mut dyn Tx, c: &CachedRun) -> Result<()> {
    tx.put_run_cache(c)
}
