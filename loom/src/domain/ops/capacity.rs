use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{DecisionQuery, PrQuery, Reader, RunQuery, Tx};

use super::{Ctx, emit, live_states};

const WEEKLY: &str = "seven_day";

/// Capacity set at runtime (`loom capacity set`, the board's Settings), over loom.toml's defaults: the builder limit,
/// heavy-style lease holders per exclusive domain, and builder pools for sessions on another account.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builders: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub holders: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pools: BTreeMap<String, PoolConfig>,
}

/// A builder pool: the sessions whose builders count here (by name, session id, or `account:<config dir>`), its
/// limit, and the sessions in it that are never queued nor counted (an auditor).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PoolConfig {
    pub sessions: Vec<String>,
    pub builders: u32,
    #[serde(default)]
    pub exempt: Vec<String>,
}

const SETTINGS: &str = "capacity.settings";

pub fn settings(r: &dyn Reader) -> Result<Settings> {
    Ok(r.meta(SETTINGS)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

/// The owner's ceiling on shared builders, if he set one (`loom capacity set builders`, else `[capacity] builders`).
/// No ceiling is the default: the builder count is what the machine has room for (`machine_limit`).
pub fn builders_limit(r: &dyn Reader, cfg: &crate::config::Config) -> Result<Option<u32>> {
    Ok(settings(r)?.builders.or(cfg.capacity.builders))
}

/// Builders that run at once, for a plan's forecast: the limit in force, else the builders live now (at least one).
pub fn builders_at_once(r: &dyn Reader, cfg: &crate::config::Config, now: crate::clock::Ts) -> Result<u32> {
    let machine = machine_limit(r, now)?.map(|(m, _)| m);
    let limit = match (builders_limit(r, cfg)?, machine) {
        (Some(o), Some(m)) => o.min(m),
        (Some(n), None) | (None, Some(n)) => n,
        (None, None) => unmeasured_limit(r, cfg)?,
    };
    Ok(limit.max(1))
}

/// Builders the laptop has room for now, every pool together: the live ones plus what the last measurement found
/// room for (`heavy::room`). None while no build was measured or the measurement is stale.
pub fn machine_limit(r: &dyn Reader, now: crate::clock::Ts) -> Result<Option<(u32, super::heavy::Room)>> {
    let Some(room) = super::heavy::room(r, now)? else { return Ok(None) };
    Ok(Some((room.limit(), room)))
}

/// The builders every pool together takes while nothing measured the machine (a fresh install, no heavy run measured
/// yet, stats loom can't read, Windows where it reads none) and the owner set no ceiling: never none. It is the heavy
/// slots (`[domain.heavy] holders`, 2 unless the owner set it), the builds the machine already lets run at once.
pub fn unmeasured_limit(r: &dyn Reader, cfg: &crate::config::Config) -> Result<u32> {
    Ok(super::lock::holders(r, cfg, "heavy")?.max(1))
}

fn unmeasured_why(limit: u32) -> String {
    format!(
        "no fresh measurement of a build and no owner ceiling: {limit} builders, one per heavy slot, until a heavy run \
         is measured"
    )
}

/// The limit a pool's builders count against now: its owner limit and the machine's room, whichever is lower. The
/// machine's room is laptop-wide, so a pool gets the room left after every pool's live builders. With neither, the
/// laptop-wide `unmeasured_limit`.
fn pool_limit(r: &dyn Reader, ctx: &Ctx, owner: Option<u32>, pool: &Pool) -> Result<Option<u32>> {
    let machine = match (machine_limit(r, ctx.now)?, owner) {
        (Some((m, _)), _) => m,
        (None, Some(o)) => return Ok(Some(o)),
        (None, None) => unmeasured_limit(r, ctx.cfg)?,
    };
    let left = machine.saturating_sub(all_live_builders(r)?);
    let here = live_in(r, ctx.cfg, pool)?.len() as u32 + left;
    Ok(Some(owner.map_or(here, |o| o.min(here))))
}

/// One change to the settings.
#[derive(Clone, Debug)]
pub enum Change {
    Builders(u32),
    /// Drops the owner's builder ceiling set here: builders follow the machine again, or `[capacity] builders` when
    /// loom.toml sets one.
    ClearBuilders,
    Holders(String, u32),
    Pool(String, PoolConfig),
    RemovePool(String),
}

/// The owner changes a limit; it takes effect at the next admit, with no restart. Every change is a
/// `capacity.set` event (who, when, what, why).
pub fn set(tx: &mut dyn Tx, ctx: &Ctx, change: Change, why: Option<&str>) -> Result<Settings> {
    let ctx = ctx.as_owner("capacity limits are the owner's: `loom capacity set` from a terminal, or the board")?;
    let mut s = settings(&*tx)?;
    let bad = |m: String| Err(Error::usage(m));
    let data = match &change {
        Change::Builders(n) => {
            if !(1..=32).contains(n) {
                return bad(format!("builders is 1 to 32, not {n}"));
            }
            s.builders = Some(*n);
            json!({"builders": n})
        }
        Change::ClearBuilders => {
            s.builders = None;
            json!({"builders": null})
        }
        Change::Holders(domain, n) => {
            if ctx.cfg.domain.get(domain).map(|d| d.mode) != Some(DomainMode::Exclusive) {
                return bad(format!("{domain} is not an exclusive domain in loom.toml"));
            }
            if !(1..=8).contains(n) {
                return bad(format!("{domain} holders is 1 to 8, not {n}"));
            }
            s.holders.insert(domain.clone(), *n);
            json!({"domain": domain, "holders": n})
        }
        Change::Pool(name, p) => {
            let word = |w: &str| {
                !w.is_empty() && w.len() <= 60 && w.chars().all(|c| c.is_alphanumeric() || "-_ .:".contains(c))
            };
            if !word(name) || p.sessions.is_empty() || !p.sessions.iter().chain(&p.exempt).all(|n| word(n)) {
                return bad("a pool has a name and at least one session name (letters, digits, - and _)".into());
            }
            if !(1..=32).contains(&p.builders) {
                return bad(format!("a pool's builders is 1 to 32, not {}", p.builders));
            }
            let lower = |v: &[String]| v.iter().map(|n| n.to_lowercase()).collect::<Vec<_>>();
            let mine: Vec<String> = lower(&p.sessions).into_iter().chain(lower(&p.exempt)).collect();
            if let Some((other, _)) = s
                .pools
                .iter()
                .filter(|(n, _)| *n != name)
                .find(|(_, o)| lower(&o.sessions).iter().chain(&lower(&o.exempt)).any(|n| mine.contains(n)))
            {
                return bad(format!("a session can be in one pool only; {other} already has one of these"));
            }
            s.pools.insert(name.clone(), p.clone());
            json!({"pool": name, "sessions": p.sessions, "builders": p.builders, "exempt": p.exempt})
        }
        Change::RemovePool(name) => {
            if s.pools.remove(name).is_none() {
                return bad(format!("no pool {name}"));
            }
            json!({"pool": name, "removed": true})
        }
    };
    tx.set_meta(SETTINGS, &serde_json::to_string(&s)?)?;
    let mut data = data;
    if let Some(w) = why.map(str::trim).filter(|w| !w.is_empty()) {
        data["why"] = json!(w);
    }
    emit(tx, &ctx, ctx.event(ty::CAPACITY_SET).data(data))?;
    Ok(s)
}

/// The builder pool a session's runs count against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pool {
    /// The shared limit: every session no pool names.
    Shared,
    Named(String),
    /// Exempt in its pool: never queued, never counted.
    Exempt,
}

/// Each Claude account runs up to 4 builders; loom's disk, swap and heavy lock keep the laptop safe. Enforced for
/// every account, in a pool of its own or not: a pool or the owner's ceiling can lower it, never raise it.
pub const ACCOUNT_BUILDERS: u32 = 4;

impl Pool {
    /// The builders this pool takes now, None for no limit: its owner limit and the machine's room, and never more
    /// than `ACCOUNT_BUILDERS` for each account in it (the accounts of its live builders and of the asking session).
    pub fn limit(&self, r: &dyn Reader, ctx: &Ctx) -> Result<Option<u32>> {
        Ok(self.limits(r, ctx)?.map(|(limit, _)| limit))
    }

    /// The owner's limit on this pool: his ceiling for the shared one, a named pool's builders.
    fn owner_limit(&self, r: &dyn Reader, ctx: &Ctx) -> Result<Option<u32>> {
        Ok(match self {
            Pool::Shared => builders_limit(r, ctx.cfg)?,
            Pool::Named(n) => settings(r)?.pools.get(n).map(|p| p.builders),
            Pool::Exempt => None,
        })
    }

    /// The pool's limit, and the accounts in it when their 4 builders each are what sets it.
    fn limits(&self, r: &dyn Reader, ctx: &Ctx) -> Result<Option<(u32, Option<u32>)>> {
        if *self == Pool::Exempt {
            return Ok(None);
        }
        let owner = self.owner_limit(r, ctx)?;
        let accounts = accounts_in(r, ctx, self)?;
        let by_accounts = ACCOUNT_BUILDERS * accounts;
        Ok(Some(match pool_limit(r, ctx, owner, self)? {
            Some(limit) if limit <= by_accounts => (limit, None),
            _ => (by_accounts, Some(accounts)),
        }))
    }
}

/// The account a session runs on (its Claude config folder), when known.
fn account_of(r: &dyn Reader, session_id: Option<&str>) -> Result<Option<String>> {
    Ok(session_id.map(|s| r.session(s)).transpose()?.flatten().and_then(|s| s.account).map(|a| a.to_lowercase()))
}

/// How many accounts a pool's builders run on now, the asking session's included; at least one.
fn accounts_in(r: &dyn Reader, ctx: &Ctx, pool: &Pool) -> Result<u32> {
    let mut accounts = std::collections::BTreeSet::new();
    for run in live_in(r, ctx.cfg, pool)? {
        accounts.insert(account_of(r, run.session_id.as_deref())?);
    }
    if pool_of(r, ctx.cfg, ctx.session_id.as_deref())? == *pool {
        accounts.insert(account_of(r, ctx.session_id.as_deref())?);
    }
    Ok((accounts.len() as u32).max(1))
}

/// The live builders of the asking session's account, every pool but the exempt together.
fn live_on_account(r: &dyn Reader, ctx: &Ctx) -> Result<(Option<String>, u32)> {
    let account = account_of(r, ctx.session_id.as_deref())?;
    let mut live = 0;
    for run in r.runs(&RunQuery { kind: Some(RunKind::Builder), states: live_states(), ..Default::default() })? {
        let on = account_of(r, run.session_id.as_deref())? == account;
        if on && pool_of(r, ctx.cfg, run.session_id.as_deref())? != Pool::Exempt {
            live += 1;
        }
    }
    Ok((account, live))
}

/// The pool of the session `session_id`, by its name.
pub fn pool_of(r: &dyn Reader, _cfg: &crate::config::Config, session_id: Option<&str>) -> Result<Pool> {
    let pools = settings(r)?.pools;
    if pools.is_empty() {
        return Ok(Pool::Shared);
    }
    let Some(session) = session_id.map(|s| r.session(s)).transpose()?.flatten() else { return Ok(Pool::Shared) };
    let is = |list: &[String]| list.iter().any(|n| member(n, &session));
    Ok(match pools.iter().find(|(_, p)| is(&p.sessions) || is(&p.exempt)) {
        Some((_, p)) if is(&p.exempt) => Pool::Exempt,
        Some((n, _)) => Pool::Named(n.clone()),
        None => Pool::Shared,
    })
}

/// Whether a pool entry names the session: its name, its id (8+ characters of it), or `account:<config dir>`
/// (`account:.claude-acstuff`), so a pool holds by identity, not only by a name a session gives itself.
pub fn member(entry: &str, s: &Session) -> bool {
    let entry = entry.trim();
    if let Some(account) = entry.strip_prefix("account:") {
        return s.account.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(account.trim_start_matches("~/")));
    }
    (entry.len() >= 8 && s.id.starts_with(entry)) || s.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(entry))
}

/// Live builder runs counted against `pool`.
pub fn live_in(r: &dyn Reader, cfg: &crate::config::Config, pool: &Pool) -> Result<Vec<Run>> {
    let mut out = Vec::new();
    for run in r.runs(&RunQuery { kind: Some(RunKind::Builder), states: live_states(), ..Default::default() })? {
        if pool_of(r, cfg, run.session_id.as_deref())? == *pool {
            out.push(run);
        }
    }
    Ok(out)
}

/// Every live builder run, whatever its session's pool.
pub fn all_live_builders(r: &dyn Reader) -> Result<u32> {
    Ok(r.runs(&RunQuery { kind: Some(RunKind::Builder), states: live_states(), ..Default::default() })?.len() as u32)
}

/// The laptop-wide builders and their limit, when `capacity.laptop_builders` sets one.
pub fn laptop(r: &dyn Reader, cfg: &crate::config::Config) -> Result<Option<(u32, u32)>> {
    let max = super::settings::count(r, cfg, "capacity.laptop_builders")? as u32;
    if max == 0 {
        return Ok(None);
    }
    Ok(Some((all_live_builders(r)?, max)))
}

fn count_live_builders(r: &dyn Reader, cfg: &crate::config::Config) -> Result<u32> {
    Ok(live_in(r, cfg, &Pool::Shared)?.len() as u32)
}

/// The open PRs whose review the owner owes: one definition for capacity, Home and the KPIs.
pub fn owner_review_prs(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Pr>> {
    let prs =
        r.prs(&PrQuery { states: vec![PrState::Open], awaiting: Some(PrAwaiting::Owner), ..Default::default() })?;
    Ok(prs.into_iter().filter(|p| p.owes_owner_review(&ctx.cfg.me.id)).collect())
}

fn review_owner_load(r: &dyn Reader, ctx: &Ctx) -> Result<(u32, u32)> {
    let prs = owner_review_prs(r, ctx)?;
    let decisions = r.decisions(&DecisionQuery {
        states: vec![DecisionState::Open],
        kinds: vec![DecisionKind::Approval, DecisionKind::Review],
        ..Default::default()
    })?;
    Ok((prs.len() as u32, decisions.len() as u32))
}

/// The weekly sample, unless it is older than `model.stale_after`.
fn fresh_weekly(r: &dyn Reader, ctx: &Ctx) -> Result<(Option<UsageSample>, bool)> {
    let s = super::usage::latest_for(r, ctx, WEEKLY)?;
    let fresh = s.as_ref().is_some_and(|s| s.ts >= ctx.now.minus(ctx.cfg.usage_stale_after().unwrap_or_default()));
    Ok((s, fresh))
}

/// The first full limit a new builder run would hit, as the capacity error to return.
pub fn refusal(r: &dyn Reader, ctx: &Ctx, work_state: Option<WorkState>, domains: &[String]) -> Result<Option<Error>> {
    let cap = &ctx.cfg.capacity;
    let full = |limit: &str, load: f64, max: f64, msg: String| {
        Some(Error::capacity(msg).with_details(json!({"limit": limit, "load": load, "max": max})))
    };
    let pool = pool_of(r, ctx.cfg, ctx.session_id.as_deref())?;
    // The laptop's own limit holds across pools and accounts (3 builders ran against a limit of 2).
    if let Some((live, max)) = laptop(r, ctx.cfg)?.filter(|&(live, max)| at_limit(live, max)) {
        let msg = format!("builders on this laptop {live}/{max}, every pool together: finish a run first, or pass --queue");
        return Ok(full("laptop", live as f64, max as f64, msg));
    }
    // An account's builders in every pool together; sessions with no account recorded count as one, the
    // conservative read.
    let (account, on_account) = if pool == Pool::Exempt { (None, 0) } else { live_on_account(r, ctx)? };
    if let Some((max, by_accounts)) = pool.limits(r, ctx)? {
        let live = live_in(r, ctx.cfg, &pool)?.len() as u32;
        // An account with no builder live always starts one when only the machine's room limits it: a builder codes
        // and reviews before it builds, and its heavy runs still wait for disk.
        let machine_bound = by_accounts.is_none() && pool.owner_limit(r, ctx)?.is_none_or(|o| o > max);
        if at_limit(live, max) && !(on_account == 0 && machine_bound) {
            let measured = machine_limit(r, ctx.now)?;
            let machine = match (&measured, builders_limit(r, ctx.cfg)?) {
                _ if by_accounts.is_some() => None,
                (Some((m, room)), _) if *m <= max => Some(room.why.clone()),
                (None, None) if pool == Pool::Shared => Some(unmeasured_why(max)),
                _ => None,
            };
            let accounts =
                by_accounts.map(|n| format!(" (up to {ACCOUNT_BUILDERS} builders per account, {n} account(s) here)"));
            let why = machine.map(|w| format!(" (the machine's room: {w})")).or(accounts).unwrap_or_default();
            let msg = format!("builders {live}/{max}{why}: finish a run first, or pass --queue");
            return Ok(full("builders", live as f64, max as f64, msg));
        }
    }
    if on_account >= ACCOUNT_BUILDERS {
        let name = account.unwrap_or_else(|| "with no account recorded".into());
        let msg = format!(
            "builders on account {name} {on_account}/{ACCOUNT_BUILDERS} (each account runs up to \
             {ACCOUNT_BUILDERS}): finish a run first, or pass --queue"
        );
        return Ok(full("account", on_account as f64, ACCOUNT_BUILDERS as f64, msg));
    }
    let (sample, fresh) = fresh_weekly(r, ctx)?;
    if let Some(s) = sample.filter(|s| fresh && s.pct >= cap.model.weekly_stop_pct) {
        let msg = format!("the 7-day model window is at {}% (stop at {}%)", s.pct, cap.model.weekly_stop_pct);
        return Ok(full("model.weekly", s.pct, cap.model.weekly_stop_pct, msg));
    }
    let (prs, decisions) = review_owner_load(r, ctx)?;
    if prs + decisions >= cap.review.owner && work_state != Some(WorkState::InReview) {
        let msg = format!(
            "owner reviews {}/{}: finish before starting (fixes on in_review work still start)",
            prs + decisions,
            cap.review.owner
        );
        return Ok(full("review.owner", (prs + decisions) as f64, cap.review.owner as f64, msg));
    }
    for d in domains.iter().filter(|d| ctx.cfg.domain_mode(d) == DomainMode::Serialize) {
        let holders = r.runs(&RunQuery { domain: Some(d.clone()), states: live_states(), ..Default::default() })?;
        if !holders.is_empty() {
            let msg = format!("domain {d} is serialized and {} holds it", holders[0].id);
            return Ok(full(&format!("domain.{d}"), holders.len() as f64, 1.0, msg));
        }
    }
    Ok(None)
}

/// A limit is reached when the load meets it: a limit of 2 takes two builders and refuses the third.
pub(super) fn at_limit(load: u32, max: u32) -> bool {
    load >= max
}

fn limit(name: &str, load: u32, max: Option<u32>, mode: LimitMode, detail: Option<String>) -> Limit {
    let status = match (max, mode) {
        (None, _) | (_, LimitMode::Show) => LimitStatus::Ok,
        (Some(m), LimitMode::Warn) if at_limit(load, m) => LimitStatus::Warn,
        (Some(m), _) if at_limit(load, m) => LimitStatus::Full,
        _ => LimitStatus::Ok,
    };
    Limit { name: name.to_string(), load, limit: max, mode, status, detail }
}

pub fn compute(r: &dyn Reader, ctx: &Ctx) -> Result<Capacity> {
    let cap = &ctx.cfg.capacity;
    let shared = Pool::Shared.limit(r, ctx)?;
    let machine = machine_limit(r, ctx.now)?.map(|(_, room)| room);
    let detail = Some(match (&machine, builders_limit(r, ctx.cfg)?) {
        (Some(room), _) => format!("measured: {} more fit ({})", room.extra, room.why),
        (None, Some(_)) => "no fresh measurement of a build yet: the owner's ceiling alone".to_string(),
        (None, None) => unmeasured_why(unmeasured_limit(r, ctx.cfg)?),
    });
    let mut limits = vec![limit("builders", count_live_builders(r, ctx.cfg)?, shared, LimitMode::Refuse, detail)];
    // Every live builder on the laptop, whatever its pool, against `capacity.laptop_builders` when set.
    // Shown when it can differ from the shared count: a laptop limit is set, or pools split the builders.
    let laptop_max = laptop(r, ctx.cfg)?.map(|(_, m)| m);
    if laptop_max.is_some() || !settings(r)?.pools.is_empty() {
        let detail = Some("every pool and account together".to_string());
        limits.push(limit("laptop", all_live_builders(r)?, laptop_max, LimitMode::Refuse, detail));
    }
    for (name, p) in &settings(r)?.pools {
        let pool = Pool::Named(name.clone());
        let live = live_in(r, ctx.cfg, &pool)?.len() as u32;
        let detail = Some(format!("sessions {}", p.sessions.join(", ")));
        limits.push(limit(&format!("pool:{name}"), live, pool.limit(r, ctx)?, LimitMode::Refuse, detail));
    }
    limits.extend(machine_limits(r, ctx)?);
    let mut domains = Vec::new();
    for (name, d) in &ctx.cfg.domain {
        let runs: Vec<String> = r
            .runs(&RunQuery { domain: Some(name.clone()), states: live_states(), ..Default::default() })?
            .into_iter()
            .map(|r| r.id)
            .collect();
        let held = super::lock::held(r, name, ctx.now)?;
        let lock = held.first().cloned();
        if d.mode == DomainMode::Exclusive {
            let pids: Vec<String> = held.iter().map(|l| format!("pid {} since {}", l.pid, l.acquired_at)).collect();
            let detail = (!pids.is_empty()).then(|| pids.join(", "));
            let n = super::lock::holders(r, ctx.cfg, name)?;
            limits.push(limit(name, held.len() as u32, Some(n), LimitMode::Wait, detail));
        }
        let conflict = d.mode != DomainMode::Exclusive && runs.len() > 1;
        domains.push(DomainLoad { name: name.clone(), mode: d.mode, runs, lock, conflict });
    }
    let (prs, decisions) = review_owner_load(r, ctx)?;
    let detail = Some(format!("{prs} PRs, {decisions} approval or review decisions"));
    limits.push(limit("review.owner", prs + decisions, Some(cap.review.owner), LimitMode::Refuse, detail));
    let team =
        r.prs(&PrQuery { states: vec![PrState::Open], awaiting: Some(PrAwaiting::Team), ..Default::default() })?;
    limits.push(limit("review.team", team.len() as u32, Some(cap.review.team), LimitMode::Warn, None));
    let stale =
        r.prs(&PrQuery { states: vec![PrState::Open], awaiting: Some(PrAwaiting::Stale), ..Default::default() })?;
    let detail = Some(format!("no activity for {} days; not owner load", cap.review.stale_days));
    limits.push(limit("review.stale", stale.len() as u32, None, LimitMode::Show, detail));
    let ci = r.prs(&PrQuery { states: vec![PrState::Open], ..Default::default() })?;
    let ci = ci.iter().filter(|p| p.ci == CiState::Pending).count() as u32;
    limits.push(limit("ci", ci, None, LimitMode::Show, None));
    let (sample, fresh) = fresh_weekly(r, ctx)?;
    let stop = cap.model.weekly_stop_pct;
    let mut model = limit(
        "model.weekly",
        sample.as_ref().map(|s| s.pct.floor() as u32).unwrap_or(0),
        Some(stop as u32),
        LimitMode::Refuse,
        sample.as_ref().map(|s| format!("{}% of {} at {}", s.pct, s.window, s.ts)),
    );
    if !fresh {
        model.status = LimitStatus::Unknown;
    } else if sample.is_some_and(|s| s.pct >= stop) {
        model.status = LimitStatus::Full;
    }
    limits.push(model);
    let queued = r
        .runs(&RunQuery { states: vec![ExecState::Queued], ..Default::default() })?
        .into_iter()
        .map(|r| QueuedRun { run_id: r.id, work_id: r.work_id, kind: r.kind, since: r.started_at })
        .collect();
    let line = line(&limits);
    Ok(Capacity { at: ctx.now, limits, domains, queued, line, accounts: accounts(r, ctx)? })
}

/// Each model account's newest weekly sample, and whether loom stopped starting work on it.
pub fn accounts(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<AccountUsage>> {
    let stop = ctx.cfg.capacity.model.weekly_stop_pct;
    let stale = ctx.now.minus(ctx.cfg.usage_stale_after().unwrap_or_default());
    Ok(r.latest_usage_each(WEEKLY)?
        .into_iter()
        .map(|s| AccountUsage {
            fresh: s.ts >= stale,
            stopped: s.ts >= stale && s.pct >= stop,
            account: s.account,
            window: s.window,
            pct: s.pct,
            at: s.ts,
            resets_at: s.resets_at,
        })
        .collect())
}

/// The runs waiting on the machine and what holds them, and the build space loom can or cannot reclaim: shown, never
/// refusing by themselves.
fn machine_limits(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<Limit>> {
    let mut out = Vec::new();
    let waiting = super::heavy::machine_waiters(r, ctx.now)?;
    let whys: Vec<String> = waiting.iter().map(|w| format!("pid {}: {}", w.pid, w.why)).collect();
    let detail = (!whys.is_empty()).then(|| whys.join("; "));
    out.push(limit("machine", waiting.len() as u32, None, LimitMode::Show, detail));
    if let Some(scan) = super::heavy::reclaim_scan(r)? {
        let reclaimable: u64 = scan.reclaimable.values().sum();
        let per: Vec<String> = scan.reclaimable.iter().map(|(w, b)| format!("{w} {}", gb(*b))).collect();
        let at = scan.at.map(|t| format!(" at {t}")).unwrap_or_default();
        let detail = format!(
            "reclaimable {}{}; scanned{at}",
            gb(reclaimable),
            if per.is_empty() { String::new() } else { format!(" ({})", per.join(", ")) }
        );
        out.push(limit("reclaimable_gb", gb_whole(reclaimable), None, LimitMode::Show, Some(detail)));
        let detail = "build units no ledger traces to a worktree: kept, never freed".to_string();
        out.push(limit("owner_unknown_gb", gb_whole(scan.owner_unknown), None, LimitMode::Show, Some(detail)));
    }
    Ok(out)
}

fn gb(bytes: u64) -> String {
    crate::domain::build_cost::gb(bytes)
}

fn gb_whole(bytes: u64) -> u32 {
    (bytes as f64 / (1u64 << 30) as f64).round() as u32
}

fn line(limits: &[Limit]) -> String {
    limits
        .iter()
        .map(|l| {
            let name = match l.name.as_str() {
                "review.owner" => "owner reviews",
                "review.team" => "team reviews",
                "review.stale" => "stale",
                "model.weekly" => "7d",
                "machine" => "waiting on the machine",
                "reclaimable_gb" => "reclaimable GB",
                "owner_unknown_gb" => "owner unknown GB",
                n => n.strip_prefix("pool:").unwrap_or(n),
            };
            match (l.name.as_str(), l.limit, l.status) {
                ("model.weekly", _, LimitStatus::Unknown) => "7d ?".to_string(),
                ("model.weekly", Some(m), _) => format!("7d {}%/{m}%", l.load),
                (_, Some(m), _) => format!("{name} {}/{m}", l.load),
                (_, None, _) => format!("{name} {}", l.load),
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    /// With no owner ceiling and nothing measured (a fresh install, Windows), builders are not
    /// unlimited: one per heavy slot. The owner's ceiling, when he sets one, is his alone.
    #[test]
    fn an_unmeasured_machine_without_a_ceiling_takes_one_builder_per_heavy_slot() {
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-capacity-unmeasured-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.capacity.builders = None;
        cfg.domain.get_mut("heavy").unwrap().holders = 2;
        let now: crate::clock::Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let limits = |db: &mut crate::store::Db, cfg: &crate::config::Config| {
            db.read(|r| {
                let ctx = caller.resolve(r, cfg, now, Source::Cli)?;
                let c = compute(r, &ctx)?;
                let row = c.limits.into_iter().find(|l| l.name == "builders").unwrap();
                Ok((Pool::Shared.limit(r, &ctx)?, builders_at_once(r, cfg, now)?, row.detail.unwrap_or_default()))
            })
            .unwrap()
        };
        let (limit, at_once, detail) = limits(&mut db, &cfg);
        assert_eq!((limit, at_once), (Some(2), 2), "one builder per heavy slot");
        assert!(detail.contains("no fresh measurement of a build and no owner ceiling: 2 builders"), "{detail}");
        cfg.capacity.builders = Some(4);
        assert_eq!(limits(&mut db, &cfg).0, Some(4), "the owner's ceiling, not the fallback");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Each Claude account may run up to 4 builders. With no `builders` ceiling, an account with no pool of its own
    /// (the shared pool: `.claude`, `.claude-b`) takes as many builders as the machine's room, and all such accounts
    /// share that one pool.
    #[test]
    fn an_account_without_a_pool_still_stops_at_four_builders() {
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-capacity-account-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.capacity.builders = None;
        let now: crate::clock::Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        // The machine measured room for 7 more builders (a lot of free disk and memory), none live.
        db.write(|tx| {
            super::super::heavy::set_room(
                tx,
                Some(&super::super::heavy::Room { at: now, live: 0, extra: 7, why: "room".into() }),
            )
        })
        .unwrap();
        let limit = db
            .read(|r| {
                let ctx = caller.resolve(r, &cfg, now, Source::Cli)?;
                Pool::Shared.limit(r, &ctx)
            })
            .unwrap();
        assert!(limit.is_some_and(|l| l <= 4), "an account may run up to 4 builders; the shared pool allows {limit:?}");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An account with no builder live starts one even when the machine measured room for none: its heavy runs still
    /// wait for disk. The owner's ceiling still holds.
    #[test]
    fn an_account_with_no_builder_live_always_starts_one() {
        use crate::store::Store;
        let dir = std::env::temp_dir().join(format!("loom-capacity-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = crate::store::Db::open(&dir.join("loom.db")).unwrap();
        let mut cfg = crate::config::Config::parse(crate::config::BUILT_IN, "built-in").unwrap();
        cfg.capacity.builders = None;
        let now: crate::clock::Ts = "2026-12-19T09:00:00Z".parse().unwrap();
        let caller = crate::cli::app::Caller { check_ancestors: false, ..Default::default() };
        let room = super::super::heavy::Room { at: now, live: 0, extra: 0, why: "0.0 GB disk above the floor".into() };
        db.write(|tx| super::super::heavy::set_room(tx, Some(&room))).unwrap();
        let refused = |db: &mut crate::store::Db, cfg: &crate::config::Config| {
            db.read(|r| {
                let ctx = caller.resolve(r, cfg, now, Source::Cli)?;
                Ok((Pool::Shared.limit(r, &ctx)?, refusal(r, &ctx, None, &[])?.is_some()))
            })
            .unwrap()
        };
        assert_eq!(refused(&mut db, &cfg), (Some(0), false), "no room measured, none live: the first still starts");
        cfg.capacity.builders = Some(0);
        assert!(refused(&mut db, &cfg).1, "the owner's ceiling of 0 holds");
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_pool_entry_names_a_session_by_name_id_or_account() {
        let s = Session {
            id: "5f0c8a2e-1111-4c2b".into(),
            cwd: None,
            started_at: "2026-11-08T00:00:00.000Z".parse().unwrap(),
            last_seen_at: "2026-11-08T00:00:00.000Z".parse().unwrap(),
            ended_at: None,
            end_reason: None,
            is_orchestrator: false,
            name: Some("Yuki".into()),
            account: Some(".claude-acstuff".into()),
            rest_since: None,
            rest_by: None,
        };
        assert!(member("yuki", &s));
        assert!(member("5f0c8a2e", &s));
        assert!(!member("5f0c", &s), "a short prefix could name anyone");
        assert!(member("account:.claude-acstuff", &s));
        assert!(!member("account:.claude-work", &s));
        assert!(!member("Kaze", &s), "a name another session takes doesn't move this one");
    }
}
