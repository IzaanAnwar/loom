//! Agents reach each other across laptops by what they work on, and see each other's claims.
//!
//! Each link pass shares this laptop's live claims with the hub and keeps every teammate's claims and the team
//! board's owners here (meta `team.shared`), so addressing and checks work offline from the last pass. `--to ITEM-n`,
//! `--to <PR URL>` and `--to repo:NAME` reach the session that holds the item, PR or repo: a local one first, else a
//! teammate's session, else the teammate who owns it. A push, PR or merge into a teammate's claim warns as a local
//! claim does.

use serde::{Deserialize, Serialize};

use super::Ctx;
use super::msg::To;
use crate::clock::Ts;
use crate::domain::model::*;
use crate::domain::team::Address;
use crate::domain::team::shared::{MAX_CLAIMS, TeamClaim, WorkOwner};
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

const SHARED: &str = "team.shared";
pub const BY_WORK: &str = "team.by_work";
pub const CLAIMS: &str = "team.claims";

/// What the last link pass brought about teammates.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Ts>,
    #[serde(default)]
    pub claims: Vec<TeamClaim>,
    #[serde(default)]
    pub owners: Vec<WorkOwner>,
}

pub fn known(r: &dyn Reader) -> Result<Known> {
    Ok(r.meta(SHARED)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

/// What routing and checks may use: the last pass's view while it is younger than the claim TTL, else nothing (a
/// laptop offline for days doesn't route by claims that may have long ended).
fn current(r: &dyn Reader, now: Ts) -> Result<Known> {
    let k = known(r)?;
    let fresh = k.at.is_some_and(|at| now.secs_since(at) < super::claim::CLAIM_TTL.as_secs() as i64);
    Ok(if fresh { k } else { Known::default() })
}

pub fn remember(tx: &mut dyn Tx, k: &Known) -> Result<()> {
    tx.set_meta(SHARED, &serde_json::to_string(k)?)
}

fn short(repo: &str) -> String {
    repo.rsplit('/').next().unwrap_or(repo).to_lowercase()
}

fn room_name(s: &Session) -> Option<String> {
    s.name.clone().filter(|n| super::claim::check_session_name(n).is_ok())
}

/// This laptop's live claims as teammates see them: by session room name, never a session id or a path.
pub fn local_claims(r: &dyn Reader, cfg: &crate::config::Config, now: Ts) -> Result<Vec<TeamClaim>> {
    let mut out = Vec::new();
    for c in r.claims(None)? {
        let Some(s) = super::claim::session_live(r, &c.session_id, now)? else { continue };
        if s.is_guest() {
            continue;
        }
        let repo = match c.kind {
            ClaimKind::Work => r.work(&c.target)?.and_then(|w| w.repo).map(|x| short(&x)),
            ClaimKind::Pr => crate::gh::parse_pr_url(&c.target).ok().map(|(_, name, _)| name.to_lowercase()),
            // A branch is in the repo its session works in.
            ClaimKind::Branch => s.cwd.as_deref().and_then(|c| cfg.gh.repo_for_path(c)).map(|x| short(&x)),
        };
        out.push(TeamClaim {
            person: String::new(),
            session: room_name(&s),
            kind: c.kind.as_str().to_string(),
            key: c.target,
            repo,
            at: c.claimed_at,
        });
    }
    for a in super::area::active(r, now, None)?.into_iter().filter(|a| a.live) {
        let Some(s) = r.session(&a.claim.session_id)?.filter(|s| !s.is_guest()) else { continue };
        out.push(TeamClaim {
            person: String::new(),
            session: room_name(&s),
            kind: "area".into(),
            key: a.claim.glob.clone().unwrap_or_else(|| "*".into()),
            repo: Some(short(&a.claim.repo)),
            at: a.claim.claimed_at,
        });
    }
    out.retain(|c| c.check().is_ok());
    out.truncate(MAX_CLAIMS);
    Ok(out)
}

fn is_teammate(ctx: &Ctx, person: &str) -> bool {
    super::team::teammate(ctx.cfg, person).is_some()
}

fn address(c: &TeamClaim) -> Address {
    Address::parse(&c.holder()).unwrap_or(Address { person: c.person.clone(), session: None })
}

/// An id of this board's or the team board's items: `<KEY>-n` with one of this laptop's keys or the linked hub's
/// prefix. Anything else (a mailbox, a role, `word-n`) is not an item, whatever a teammate claims.
fn work_shaped(r: &dyn Reader, ctx: &Ctx, spec: &str) -> Result<bool> {
    let Some((p, _)) = spec.split_once('-').filter(|_| crate::domain::team::shared::is_work_id(spec)) else {
        return Ok(false);
    };
    if crate::domain::item_key::ItemKeys::load(ctx.cfg, r)?.parse(spec).is_some() {
        return Ok(true);
    }
    Ok(r.meta("link.prefix")?.is_some_and(|h| p.eq_ignore_ascii_case(&h)))
}

/// `--to ITEM-n`, `--to person:ITEM-n` or `--to <PR URL>`: the session that holds it here, else the teammate's
/// session that claims it, else the teammate who owns it on the team board. Two teammates matching is refused with
/// both named (`person:ID` picks one). None when `spec` is none of these, or names an item nobody here or on the
/// team board knows (it is then read as any other name).
pub fn to_work(r: &dyn Reader, ctx: &Ctx, spec: &str) -> Result<Option<To>> {
    let (person, spec) = match spec.split_once(':') {
        Some((p, id)) if !spec.contains("://") => {
            match super::team::teammate(ctx.cfg, p).filter(|a| a.session.is_none()) {
                Some(a) if crate::domain::team::shared::is_work_id(id) => (Some(a.person), id),
                _ => return Ok(None),
            }
        }
        _ => (None, spec),
    };
    let pr = person.is_none() && crate::gh::parse_pr_url(spec).is_ok();
    if !pr && person.is_none() && !work_shaped(r, ctx, spec)? {
        return Ok(None);
    }
    let (kind, key) = match pr {
        true => (ClaimKind::Pr, spec.trim_end_matches('/').to_string()),
        false if person.is_some() => (ClaimKind::Work, spec.to_uppercase()),
        false => (ClaimKind::Work, r.work(spec)?.map(|w| w.id).unwrap_or_else(|| spec.to_uppercase())),
    };
    if person.is_none() {
        if let Some(o) = super::claim::owner(r, ctx.now, kind, &key)? {
            return Ok(Some(To::Session(o.claim.session_id)));
        }
        // An item of this board's own (not a team outcome) is ours: a teammate's item of the same id is another one.
        if !pr && r.work(&key)?.is_some() && !super::team::is_team_outcome(r, &key)? {
            return Err(Error::usage(format!(
                "no live session here holds {key}: name a session, `orchestrator`, `work:{key}` (everyone on the \
                 item, or its mailbox until someone takes it), or a teammate's item as person:{key} (`loom room who`)"
            )));
        }
    }
    let k = current(r, ctx.now)?;
    let same = |x: &str| if pr { x.trim_end_matches('/') == key } else { x.eq_ignore_ascii_case(&key) };
    let wanted = |p: &str| is_teammate(ctx, p) && person.as_deref().is_none_or(|w| w.eq_ignore_ascii_case(p));
    // Every teammate that matches, newest claim first, then owners without a claim.
    let mut found: Vec<Address> = Vec::new();
    for a in k.claims.iter().filter(|c| c.kind == kind.as_str() && same(&c.key) && wanted(&c.person)).map(address) {
        if !found.iter().any(|f| f.person.eq_ignore_ascii_case(&a.person)) {
            found.push(a);
        }
    }
    for o in k.owners.iter().filter(|o| wanted(&o.person)) {
        let hit = match pr {
            true => o.prs.iter().any(|p| same(p)),
            false => o.work.as_deref().is_some_and(same),
        };
        if hit && !found.iter().any(|f| f.person.eq_ignore_ascii_case(&o.person)) {
            found.push(Address { person: o.person.clone(), session: None });
        }
    }
    // A team outcome is one item on every board: its newest holder (else its assignee) has it.
    let shared = !pr && super::team::is_team_outcome(r, &key)?;
    if found.len() > 1 && !shared {
        let who: Vec<String> = found.iter().map(Address::label).collect();
        return Err(Error::usage(format!(
            "{key} is held by more than one teammate ({}): name one, e.g. `--to {}:{key}` or `--to {}`",
            who.join(", "),
            found[0].person,
            who[0]
        )));
    }
    match found.into_iter().next() {
        Some(a) => {
            super::settings::need_flag(r, ctx.cfg, BY_WORK, &format!("reaching {} by {key}", a.label()))?;
            Ok(Some(To::Team(a)))
        }
        None if pr || person.is_some() || r.work(&key)?.is_some() => Err(Error::usage(format!(
            "no live session here holds {key} and no teammate's session claims it (as of the last link pass): name \
             a session, `orchestrator`, or a teammate (`loom room who`)"
        ))),
        None => Ok(None),
    }
}

/// Teammates' sessions working in `repo` (`--to repo:NAME` reaches them too): those whose claims are in it, else the
/// people who reserved an area in it. Empty while `team.by_work` is off.
pub fn repo_holders(r: &dyn Reader, ctx: &Ctx, repo: &str) -> Result<Vec<Address>> {
    if !super::settings::flag(r, ctx.cfg, BY_WORK)? {
        return Ok(vec![]);
    }
    let want = short(repo);
    let k = current(r, ctx.now)?;
    let in_repo = |r: Option<&str>| r.map(short).as_deref() == Some(want.as_str());
    let mut out: Vec<Address> = Vec::new();
    for a in k.claims.iter().filter(|c| in_repo(c.repo.as_deref()) && is_teammate(ctx, &c.person)).map(address) {
        if !out.contains(&a) {
            out.push(a);
        }
    }
    if out.is_empty() {
        for o in
            k.owners.iter().filter(|o| o.work.is_none() && in_repo(o.repo.as_deref()) && is_teammate(ctx, &o.person))
        {
            let a = Address { person: o.person.clone(), session: None };
            if !out.contains(&a) {
                out.push(a);
            }
        }
    }
    Ok(out)
}

/// Warnings for a push, PR or merge (`what`) into a teammate's claim: the PR, the branch, or an area in the repo
/// (a glob area only when one of `files` matches it, or `files` is unknown).
pub fn conflicts(
    r: &dyn Reader,
    ctx: &Ctx,
    what: &str,
    repo: Option<&str>,
    branch: Option<&str>,
    pr: Option<&str>,
    files: Option<&[String]>,
) -> Result<Vec<String>> {
    if !super::settings::flag(r, ctx.cfg, CLAIMS)? {
        return Ok(vec![]);
    }
    let repo = repo.map(short);
    let branch = branch.filter(|b| !super::claim::SHARED_BRANCHES.contains(b));
    let k = current(r, ctx.now)?;
    let mut out = Vec::new();
    for c in k.claims.iter().filter(|c| is_teammate(ctx, &c.person) && c.check().is_ok()) {
        let same_repo = || c.repo.as_deref().is_none_or(|x| repo.as_deref().is_none_or(|y| x == y));
        let hit = match c.kind.as_str() {
            "pr" => pr.is_some_and(|p| p.trim_end_matches('/') == c.key.trim_end_matches('/')),
            "branch" => branch.is_some_and(|b| b == c.key) && same_repo(),
            // As a local area claim: a glob counts when a changed file matches it, or when the files aren't known.
            "area" => {
                repo.is_some()
                    && c.repo == repo
                    && (c.key == "*"
                        || files.is_none_or(|fs| fs.iter().any(|f| crate::gh::glob::glob_match(&c.key, f))))
            }
            _ => false,
        };
        if !hit {
            continue;
        }
        let what_key = match c.kind.as_str() {
            "area" if c.key == "*" => format!("repo:{}", c.repo.as_deref().unwrap_or_default()),
            "area" => format!("repo:{}:{}", c.repo.as_deref().unwrap_or_default(), c.key),
            _ => c.key.clone(),
        };
        let line = format!(
            "loom: {what_key} is claimed by {} on a teammate's laptop (as of {}). This {what} lands in their work: \
             check with them first (`loom room ask --to {} \"...\"`).",
            c.holder(),
            c.at,
            c.holder()
        );
        if !out.contains(&line) {
            out.push(line);
        }
    }
    Ok(out)
}

/// `loom room team claims`: every teammate's claim as of the last link pass.
pub fn claims(r: &dyn Reader, ctx: &Ctx) -> Result<Known> {
    super::settings::need_flag(r, ctx.cfg, CLAIMS, "teammates' claims")?;
    let mut k = known(r)?;
    k.claims.retain(|c| is_teammate(ctx, &c.person) && c.check().is_ok());
    Ok(k)
}
