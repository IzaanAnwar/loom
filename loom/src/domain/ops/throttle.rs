//! Full throttle: while on, in repos under the owner's own GitHub logins, the merge gate keeps its quality checks
//! (CI or local proof, an independent review on the head, the council's evidence checks, money UI) and drops the
//! owner's own waits (the look at UI customers see, the Ready line, the handover and the merge allowlist). Only the
//! owner turns it on, confirming which logins; anyone may turn it off.

use std::time::Duration;

use serde::Serialize;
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
    let owners = serde_json::from_value(newest.data.get("owners").cloned().unwrap_or_default()).unwrap_or_default();
    Ok(Some(Throttle { id: newest.id, by: newest.actor_id, since: newest.ts, until, owners }))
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

/// The owner's words for turning it on, as his system check shows them.
pub fn words(until: Ts, owners: &[String]) -> String {
    format!(
        "turn on full throttle until {until}: agents merge in repos under {} and deploy to QA without asking you",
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

/// What full throttle covers: while on, the repos under the logins it was turned on for (what `covers` matches);
/// while off, those under the logins in force, which turning it on would capture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reach {
    /// The logins `covers` and `misses` are counted against.
    pub logins: Vec<String>,
    /// Where the logins in force come from: `setting` (`self.github_logins`) or `self` (`[self]` in loom.toml).
    pub from: &'static str,
    /// The configured repos (`owner/name`) under those logins.
    pub covers: Vec<String>,
    /// The configured repos under none of them.
    pub misses: Vec<String>,
    /// While on: the logins in force now, when they differ from the ones it was turned on for. They take effect only
    /// when it is turned on again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_logins: Option<Vec<String>>,
}

pub fn reach(r: &dyn Reader, cfg: &Config, on: Option<&Throttle>) -> Result<Reach> {
    let (current, from) = logins_in_force(r, cfg)?;
    let Some(t) = on else { return Ok(reach_of(cfg, current, from, None)) };
    let lower = |l: &[String]| {
        let mut l: Vec<String> = l.iter().map(|x| x.to_ascii_lowercase()).collect();
        l.sort();
        l.dedup();
        l
    };
    let pending = (lower(&current) != lower(&t.owners)).then_some(current);
    Ok(reach_of(cfg, t.owners.clone(), from, pending))
}

fn reach_of(cfg: &Config, logins: Vec<String>, from: &'static str, pending_logins: Option<Vec<String>>) -> Reach {
    let (mut covers, mut misses) = (Vec::new(), Vec::new());
    for entry in cfg.gh.repos.values() {
        let Ok(repo) = cfg.gh.repo_full(entry) else { continue };
        let owner = repo.split_once('/').map_or("", |(o, _)| o);
        let list = if logins.iter().any(|l| l.eq_ignore_ascii_case(owner)) { &mut covers } else { &mut misses };
        if !list.contains(&repo) {
            list.push(repo);
        }
    }
    covers.sort();
    misses.sort();
    Reach { logins, from, covers, misses, pending_logins }
}

/// What turning it on would confirm: its end, 24h from now by default and 7 days at most, and the logins it covers.
/// Only the owner turns it on.
pub fn terms(r: &dyn Reader, ctx: &Ctx, until: Option<Ts>) -> Result<(Ts, Vec<String>)> {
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
    Ok((until, owners))
}

/// Turns it on (or moves its end) until `until`, 24h from now by default and 7 days at most: the owner's own
/// critical act.
pub fn on(tx: &mut dyn Tx, ctx: &Ctx, until: Option<Ts>) -> Result<Throttle> {
    let (until, owners) = terms(&*tx, ctx, until)?;
    ctx.prove_owner_for(crate::owner::Act::FullThrottle, &words(until, &owners))?;
    let data = json!({"until": until, "owners": owners});
    emit(tx, ctx, ctx.event(ty::THROTTLE_ON).subject("full").data(data).notify(None))?;
    active(tx, ctx.now)?.ok_or_else(|| Error::internal("full throttle was not recorded"))
}

/// Whether full throttle covers `pr`: it is on, and the PR's repo is under one of the logins the owner confirmed
/// when he turned it on, never an organisation's.
pub fn covers(r: &dyn Reader, pr: &Pr, now: Ts) -> Result<bool> {
    let Some(t) = active(r, now)? else { return Ok(false) };
    let Some((owner, _)) = pr.repo.split_once('/') else { return Ok(false) };
    Ok(t.owners.iter().any(|l| l.eq_ignore_ascii_case(owner)))
}

/// Turns it off; with it off already it changes nothing. Anyone may.
pub fn off(tx: &mut dyn Tx, ctx: &Ctx) -> Result<Option<Throttle>> {
    let Some(t) = active(tx, ctx.now)? else { return Ok(None) };
    emit(tx, ctx, ctx.event(ty::THROTTLE_OFF).subject(t.id.clone()).notify(None))?;
    Ok(Some(t))
}

/// The line the owner reads in the apps: what agents do without him while it is on and what still waits for him.
/// When it ends comes apart (`Throttle::until`), for the app to say by its own clock.
pub fn owner_line(t: &Throttle) -> String {
    let repos = match t.owners.as_slice() {
        [] => "your repos".to_string(),
        [one] => format!("repos under {one}"),
        [rest @ .., last] => format!("repos under {} and {last}", rest.join(", ")),
    };
    format!(
        "Agents merge their own ready PRs and deploy to QA in {repos} without asking you. Prod, money, secrets, \
         deletes, access and failing checks still wait for you."
    )
}

/// One line for the brief, the status line and the hooks' context.
pub fn line(t: &Throttle) -> String {
    let until = t.until.map(|u| format!(" until {u}")).unwrap_or_default();
    format!(
        "Full throttle on{until} (since {}, by {}) in repos under {}: merge your own ready PRs there and deploy to \
         QA without asking the owner; money UI, failed checks, critical acts and critical asks (prod, money, \
         secrets, deletes, access) still wait for him.",
        t.since,
        t.by,
        t.owners.join(", ")
    )
}
