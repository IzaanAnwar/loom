//! Full throttle: while on, in repos under the owner's own GitHub logins and the organisations they belong to, the
//! merge gate keeps its quality checks (CI or local proof, an independent review on the head, the council's evidence
//! checks, money UI) and drops the owner's own waits (the look at UI customers see, the Ready line, the handover and
//! the merge allowlist). Only the owner turns it on, confirming which logins and organisations; anyone may turn it
//! off. Live sessions in the repos it covers are told when it turns on or off.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::{Pr, Throttle};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

use super::{Ctx, emit};

/// Full throttle as it stands at `now`: the newest `throttle.on`, unless it ended (`until`) or was turned off.
pub fn active(r: &dyn Reader, now: Ts) -> Result<Option<Throttle>> {
    let q = EventQuery {
        kinds: vec![ty::THROTTLE_ON.into(), ty::THROTTLE_OFF.into()],
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    };
    let Some(newest) = r.events(&q)?.pop() else { return Ok(None) };
    if newest.kind != ty::THROTTLE_ON {
        return Ok(None);
    }
    let until = newest.data.get("until").and_then(|v| v.as_str()).map(str::parse::<Ts>).transpose()?;
    if until.is_some_and(|u| u <= now) {
        return Ok(None);
    }
    let list =
        |key: &str| serde_json::from_value(newest.data.get(key).cloned().unwrap_or_default()).unwrap_or_default();
    let (owners, orgs) = (list("owners"), list("orgs"));
    Ok(Some(Throttle { id: newest.id, by: newest.actor_id, since: newest.ts, until, owners, orgs }))
}

pub fn is_on(r: &dyn Reader, now: Ts) -> Result<bool> {
    Ok(active(r, now)?.is_some())
}

/// How long it lasts when no end is given.
pub const DEFAULT_FOR: Duration = Duration::from_secs(24 * 3600);
/// The longest it may last.
pub const MAX_FOR: Duration = Duration::from_secs(7 * 24 * 3600);
/// The setting naming the owner's own GitHub logins; without it, `[self]` in loom.toml. He confirms them when he
/// turns full throttle on.
pub const OWN_LOGINS: &str = "self.github_logins";
/// The setting naming organisations of his logins that full throttle never covers.
pub const SKIP_ORGS: &str = "self.github_skip_orgs";
/// Where each login's organisations are kept between GitHub reads.
const MEMBERSHIPS: &str = "throttle.login_orgs";
/// How long a login's organisations are trusted before GitHub is asked again.
pub const ORGS_FRESH_FOR: Duration = Duration::from_secs(3600);

/// The owner's words for turning it on, as his system check shows them.
pub fn words(until: Ts, owners: &[String], orgs: &[String]) -> String {
    let orgs = match orgs {
        [] => String::new(),
        [one] => format!(" and the organisation {one}"),
        many => format!(" and the organisations {}", many.join(", ")),
    };
    format!(
        "turn on full throttle until {until}: agents merge in repos under {}{orgs} and deploy to QA without asking you",
        owners.join(", ")
    )
}

/// The logins full throttle would cover: the `self.github_logins` setting, else `[self]` in loom.toml.
fn own_logins(r: &dyn Reader, cfg: &Config) -> Result<Vec<String>> {
    Ok(logins_in_force(r, cfg)?.0)
}

/// The logins in force and where they come from: `setting` (`self.github_logins`) or `self` (`[self]`).
fn logins_in_force(r: &dyn Reader, cfg: &Config) -> Result<(Vec<String>, &'static str)> {
    let set = super::settings::get(r, cfg, OWN_LOGINS)?;
    let set: Vec<String> = set.split(',').map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    Ok(if set.is_empty() { (cfg.me.logins(), "self") } else { (set, "setting") })
}

/// A login's organisations as GitHub last gave them, and when it was asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Membership {
    pub orgs: Vec<String>,
    pub at: Option<Ts>,
    /// Why the last read failed; `orgs` are then the ones read before it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Every login's kept organisations, by lowercase login.
fn memberships(r: &dyn Reader) -> Result<BTreeMap<String, Membership>> {
    Ok(r.meta(MEMBERSHIPS)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

/// The logins in force whose organisations were never read, or not within the last hour.
pub fn stale_logins(r: &dyn Reader, cfg: &Config, now: Ts) -> Result<Vec<String>> {
    let kept = memberships(r)?;
    let fresh = |l: &String| {
        kept.get(&l.to_ascii_lowercase()).and_then(|m| m.at).is_some_and(|at| now < at.plus(ORGS_FRESH_FOR))
    };
    Ok(own_logins(r, cfg)?.into_iter().filter(|l| !fresh(l)).collect())
}

/// Keeps what GitHub said of each login's organisations at `now`; a failed read keeps the organisations read before.
pub fn record_memberships(
    tx: &mut dyn Tx,
    now: Ts,
    read: &[(String, std::result::Result<Vec<String>, String>)],
) -> Result<()> {
    let mut kept = memberships(&*tx)?;
    for (login, answer) in read {
        let entry = kept.entry(login.to_ascii_lowercase()).or_default();
        entry.at = Some(now);
        match answer {
            Ok(orgs) => (entry.orgs, entry.error) = (orgs.clone(), None),
            Err(e) => entry.error = Some(e.clone()),
        }
    }
    tx.set_meta(MEMBERSHIPS, &serde_json::to_string(&kept)?)
}

/// The organisations the owner turned off, lowercase.
fn skipped(r: &dyn Reader, cfg: &Config) -> Result<Vec<String>> {
    let set = super::settings::get(r, cfg, SKIP_ORGS)?;
    Ok(super::settings::list::entries(&set).into_iter().map(str::to_ascii_lowercase).collect())
}

/// The organisations full throttle covers for `logins`: those they belong to, less the ones turned off.
pub fn orgs_of(r: &dyn Reader, cfg: &Config, logins: &[String]) -> Result<Vec<String>> {
    let (kept, skip) = (memberships(r)?, skipped(r, cfg)?);
    let mut out: Vec<String> = Vec::new();
    for login in logins {
        for org in kept.get(&login.to_ascii_lowercase()).map(|m| m.orgs.as_slice()).unwrap_or_default() {
            let lower = org.to_ascii_lowercase();
            let known = |l: &String| l.eq_ignore_ascii_case(org);
            if !skip.contains(&lower) && !logins.iter().any(known) && !out.iter().any(known) {
                out.push(org.clone());
            }
        }
    }
    out.sort_by_key(|o| o.to_ascii_lowercase());
    Ok(out)
}

/// One organisation under a login, and whether full throttle covers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OrgSwitch {
    pub name: String,
    pub on: bool,
}

/// A login in force with its organisations, as Settings shows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LoginOrgs {
    pub login: String,
    pub orgs: Vec<OrgSwitch>,
    /// When GitHub was last asked; none: never yet.
    pub checked_at: Option<Ts>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn login_orgs(r: &dyn Reader, cfg: &Config, logins: &[String]) -> Result<Vec<LoginOrgs>> {
    let (kept, skip) = (memberships(r)?, skipped(r, cfg)?);
    Ok(logins
        .iter()
        .map(|login| {
            let m = kept.get(&login.to_ascii_lowercase()).cloned().unwrap_or_default();
            let orgs = m
                .orgs
                .into_iter()
                .map(|name| OrgSwitch { on: !skip.contains(&name.to_ascii_lowercase()), name })
                .collect();
            LoginOrgs { login: login.clone(), orgs, checked_at: m.at, error: m.error }
        })
        .collect())
}

/// What full throttle covers: while on, the repos under the logins and organisations it was turned on for (what
/// `covers` matches); while off, those under the logins in force and their organisations, which turning it on would
/// capture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reach {
    /// The logins `covers` and `misses` are counted against.
    pub logins: Vec<String>,
    /// Where the logins in force come from: `setting` (`self.github_logins`) or `self` (`[self]` in loom.toml).
    pub from: &'static str,
    /// The organisations counted with `logins`.
    pub orgs: Vec<String>,
    /// The configured repos (`owner/name`) under those logins and organisations.
    pub covers: Vec<String>,
    /// The configured repos under none of them.
    pub misses: Vec<String>,
    /// While on: the logins in force now, when they differ from the ones it was turned on for. They take effect only
    /// when it is turned on again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_logins: Option<Vec<String>>,
    /// While on: the organisations turning it on again would cover, when they differ from `orgs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_orgs: Option<Vec<String>>,
    /// Each login in force with its organisations and whether each is covered.
    pub memberships: Vec<LoginOrgs>,
}

fn lower(l: &[String]) -> Vec<String> {
    let mut l: Vec<String> = l.iter().map(|x| x.to_ascii_lowercase()).collect();
    l.sort();
    l.dedup();
    l
}

pub fn reach(r: &dyn Reader, cfg: &Config, on: Option<&Throttle>) -> Result<Reach> {
    let (current, from) = logins_in_force(r, cfg)?;
    let current_orgs = orgs_of(r, cfg, &current)?;
    let memberships = login_orgs(r, cfg, &current)?;
    let Some(t) = on else {
        let (covers, misses) = split(cfg, &current, &current_orgs);
        return Ok(Reach {
            logins: current,
            from,
            orgs: current_orgs,
            covers,
            misses,
            pending_logins: None,
            pending_orgs: None,
            memberships,
        });
    };
    let orgs = covered_orgs(r, cfg, t)?;
    let pending_logins = (lower(&current) != lower(&t.owners)).then_some(current);
    let pending_orgs = (lower(&current_orgs) != lower(&orgs)).then_some(current_orgs);
    let (covers, misses) = split(cfg, &t.owners, &orgs);
    Ok(Reach { logins: t.owners.clone(), from, orgs, covers, misses, pending_logins, pending_orgs, memberships })
}

/// The configured repos under `logins` or `orgs`, and those under neither.
fn split(cfg: &Config, logins: &[String], orgs: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut covers, mut misses) = (Vec::new(), Vec::new());
    for entry in cfg.gh.repos.values() {
        let Ok(repo) = cfg.gh.repo_full(entry) else { continue };
        let owner = repo.split_once('/').map_or("", |(o, _)| o);
        let under = logins.iter().chain(orgs).any(|l| l.eq_ignore_ascii_case(owner));
        let list = if under { &mut covers } else { &mut misses };
        if !list.contains(&repo) {
            list.push(repo);
        }
    }
    covers.sort();
    misses.sort();
    (covers, misses)
}

/// What turning it on confirms: its end, the logins and the organisations it covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Terms {
    pub until: Ts,
    pub owners: Vec<String>,
    pub orgs: Vec<String>,
}

/// What turning it on would confirm: its end, 24h from now by default and 7 days at most, the logins it covers and
/// their organisations as last read. Only the owner turns it on.
pub fn terms(r: &dyn Reader, ctx: &Ctx, until: Option<Ts>) -> Result<Terms> {
    if !ctx.is_human() {
        return Err(Error::refused(
            "only the owner turns on full throttle, from his own terminal (`loom throttle full`) or the board; an \
             agent never does, whatever access it has",
        ));
    }
    let until = until.unwrap_or_else(|| ctx.now.plus(DEFAULT_FOR));
    if until <= ctx.now {
        return Err(Error::usage("--for ends in the past"));
    }
    if until > ctx.now.plus(MAX_FOR) {
        return Err(Error::usage("full throttle lasts at most 7 days: give a shorter --for"));
    }
    let owners = own_logins(r, ctx.cfg)?;
    if owners.is_empty() {
        return Err(Error::usage(
            "loom doesn't know your GitHub login: `loom setting set self.github_logins <login>`, then this again",
        ));
    }
    let orgs = orgs_of(r, ctx.cfg, &owners)?;
    Ok(Terms { until, owners, orgs })
}

/// Turns it on (or moves its end) until `until`, 24h from now by default and 7 days at most: the owner's own
/// critical act. The organisations are recorded with it, so what it covers changes only when it is turned on again.
pub fn on(tx: &mut dyn Tx, ctx: &Ctx, until: Option<Ts>) -> Result<Throttle> {
    let Terms { until, owners, orgs } = terms(&*tx, ctx, until)?;
    ctx.prove_owner_for(crate::owner::Act::FullThrottle, &words(until, &owners, &orgs))?;
    let before = active(&*tx, ctx.now)?;
    let data = json!({"until": until, "owners": owners, "orgs": orgs});
    emit(tx, ctx, ctx.event(ty::THROTTLE_ON).subject("full").data(data).notify(None))?;
    let t = active(&*tx, ctx.now)?.ok_or_else(|| Error::internal("full throttle was not recorded"))?;
    let changed =
        before.as_ref().is_none_or(|b| lower(&b.owners) != lower(&t.owners) || lower(&b.orgs) != lower(&t.orgs));
    if changed {
        let reached: Vec<&Throttle> = before.iter().chain([&t]).collect();
        tell_sessions(tx, ctx, &reached, &line(ctx.cfg, &t))?;
    }
    Ok(t)
}

/// The organisations `t` covers now: those recorded when it was turned on, less any the owner turned off since.
fn covered_orgs(r: &dyn Reader, cfg: &Config, t: &Throttle) -> Result<Vec<String>> {
    let skip = skipped(r, cfg)?;
    Ok(t.orgs.iter().filter(|o| !skip.contains(&o.to_ascii_lowercase())).cloned().collect())
}

/// Whether `t` covers repos owned by `owner`.
fn covers_owner(r: &dyn Reader, cfg: &Config, t: &Throttle, owner: &str) -> Result<bool> {
    if t.owners.iter().any(|l| l.eq_ignore_ascii_case(owner)) {
        return Ok(true);
    }
    Ok(covered_orgs(r, cfg, t)?.iter().any(|o| o.eq_ignore_ascii_case(owner)))
}

/// Whether full throttle covers `pr`: it is on, and the PR's repo is under one of the logins the owner confirmed
/// when he turned it on, or one of their organisations then, unless he turned it off since.
pub fn covers(r: &dyn Reader, cfg: &Config, pr: &Pr, now: Ts) -> Result<bool> {
    let Some(t) = active(r, now)? else { return Ok(false) };
    let Some((owner, _)) = pr.repo.split_once('/') else { return Ok(false) };
    covers_owner(r, cfg, &t, owner)
}

/// Turns it off; with it off already it changes nothing. Anyone may.
pub fn off(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Option<Throttle>> {
    let Some(t) = active(tx, ctx.now)? else { return Ok(None) };
    emit(tx, ctx, ctx.event(ty::THROTTLE_OFF).subject(t.id.clone()).notify(None))?;
    tell_sessions(tx, ctx, &[&t], OFF_NOTICE)?;
    Ok(Some(t))
}

/// What sessions in the repos it covered hear when it is turned off.
pub const OFF_NOTICE: &str =
    "Full throttle is off: merges and QA deploys wait for the owner again, as they did before it was on.";

/// Posts `text` once to each live session (not the caller's) working in a repo any of `reached` covers.
fn tell_sessions(tx: &mut dyn Tx, ctx: &Ctx, reached: &[&Throttle], text: &str) -> Result<()> {
    let loom = Ctx { session_id: None, run_id: None, ..ctx.clone() };
    for s in tx.live_sessions()? {
        if ctx.session_id.as_deref() == Some(s.id.as_str()) || !session_covered(&*tx, ctx.cfg, &s, reached)? {
            continue;
        }
        let post = super::msg::Post { to: Some(s.id.clone()), text: text.to_string(), ..Default::default() };
        if let Err(e) = super::msg::post(tx, &loom, &post) {
            crate::errln!("loom: full throttle's notice not sent to {}: {}", s.id, e.message);
        }
    }
    Ok(())
}

fn session_covered(
    r: &dyn Reader,
    cfg: &Config,
    s: &crate::domain::model::Session,
    reached: &[&Throttle],
) -> Result<bool> {
    for repo in super::area::session_repos(r, cfg, s)? {
        let Some(owner) = repo_owner(cfg, &repo) else { continue };
        for t in reached {
            if covers_owner(r, cfg, t, &owner)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The GitHub owner of a repo named by its key, name, short name or `owner/name`.
fn repo_owner(cfg: &Config, repo: &str) -> Option<String> {
    let full = match repo.contains('/') {
        true => repo.to_string(),
        false => cfg.gh.repo_full(&cfg.gh.repos[&cfg.gh.resolve_service(repo)?.0]).ok()?,
    };
    full.split_once('/').map(|(o, _)| o.to_string())
}

/// "repos under A, B and C": the logins and organisations `t` was turned on for.
fn under(t: &Throttle) -> String {
    let all: Vec<&String> = t.owners.iter().chain(&t.orgs).collect();
    match all.as_slice() {
        [] => "your repos".to_string(),
        [one] => format!("repos under {one}"),
        [rest @ .., last] => {
            let rest: Vec<&str> = rest.iter().map(|s| s.as_str()).collect();
            format!("repos under {} and {last}", rest.join(", "))
        }
    }
}

/// The line the owner reads in the apps: what agents do without him while it is on and what still waits for him.
/// When it ends comes apart (`Throttle::until`), for the app to say by its own clock.
pub fn owner_line(t: &Throttle) -> String {
    format!(
        "Agents merge their own ready PRs and deploy to QA in {} without asking you. Prod, money, secrets, deletes, \
         access and failing checks still wait for you.",
        under(t)
    )
}

/// The standing line for the brief, the prompt hook and the room notice: until when by the owner's clock, where,
/// what agents may do without asking and what still waits.
pub fn line(cfg: &Config, t: &Throttle) -> String {
    let until = t
        .until
        .map(|u| {
            let offset = cfg
                .today
                .utc_offset_minutes
                .unwrap_or_else(|| crate::sys::local_offset_minutes(u.unix_ms().div_euclid(1000)));
            format!(" until {}", u.local_text(offset))
        })
        .unwrap_or_default();
    format!(
        "Full throttle is on{until} in {}: merge your own reviewed, CI-green PRs and deploy to QA without asking; \
         prod, money, secrets and critical acts still wait.",
        under(t)
    )
}
