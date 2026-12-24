//! Area claims: a session says a repo, or the paths in it a glob matches, are its own for now. Another session
//! that pushes, opens a PR or merges there gets a warning naming the owner (the hooks); nothing is refused. A
//! claim lapses 24 h after its session was last alive, so a crash doesn't hand the area to the next session at
//! once.

use std::collections::BTreeSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{Ctx, emit};
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::gh::glob::glob_match;
use crate::store::{Reader, RunQuery, Tx};

pub const LAPSE: Duration = Duration::from_secs(24 * 3600);

/// An area claim with its session, for the board, `loom brief` and the warnings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AreaOwner {
    #[serde(flatten)]
    pub claim: AreaClaim,
    pub session_name: Option<String>,
    /// The session is live now; otherwise it is within its 24 h lapse.
    pub live: bool,
    pub lapses_at: Ts,
}

/// The repo name for `repo:NAME` (or a bare name or key).
pub fn repo_name(cfg: &Config, spec: &str) -> Result<String> {
    let s = spec.strip_prefix("repo:").unwrap_or(spec);
    cfg.gh.resolve_service(s).map(|(_, name)| name).ok_or_else(|| {
        Error::usage(format!("{s} is not a repo in loom.toml [gh.repos] ({})", cfg.gh.repo_names().join(", ")))
    })
}

fn last_alive(s: &Session) -> Ts {
    s.ended_at.map_or(s.last_seen_at, |e| e.max(s.last_seen_at))
}

fn owner(r: &dyn Reader, now: Ts, c: AreaClaim) -> Result<Option<AreaOwner>> {
    let Some(s) = r.session(&c.session_id)? else { return Ok(None) };
    let lapses_at = last_alive(&s).plus(LAPSE);
    if lapses_at <= now {
        return Ok(None);
    }
    let live = super::claim::session_live(r, &s.id, now)?.is_some();
    Ok(Some(AreaOwner { claim: c, session_name: s.name, live, lapses_at }))
}

/// Claims that still hold, all or one session's.
pub fn active(r: &dyn Reader, now: Ts, session: Option<&str>) -> Result<Vec<AreaOwner>> {
    let mut out = Vec::new();
    for c in r.area_claims(session)? {
        if let Some(o) = owner(r, now, c)? {
            out.push(o);
        }
    }
    Ok(out)
}

fn clean_glob(glob: Option<&str>) -> Result<Option<String>> {
    let g = glob.map(str::trim).filter(|g| !g.is_empty() && *g != "**");
    if let Some(g) = g
        && (g.starts_with('/') || g.split('/').any(|p| p == ".."))
    {
        return Err(Error::usage(format!("a path glob is relative to the repo root: {g}")));
    }
    Ok(g.map(str::to_string))
}

pub fn claim(tx: &mut dyn Tx, ctx: &Ctx, spec: &str, glob: Option<&str>, session: Option<&str>) -> Result<AreaClaim> {
    let session = session
        .or(ctx.session_id.as_deref())
        .ok_or_else(|| Error::usage("claim needs a session (--session, or run it inside a Claude Code session)"))?
        .to_string();
    tx.session(&session)?.ok_or_else(|| Error::not_found("session", &session))?;
    let repo = repo_name(ctx.cfg, spec)?;
    let glob = clean_glob(glob)?;
    if let Some(held) = tx.area_claims(None)?.into_iter().find(|c| c.repo == repo && c.glob == glob) {
        if held.session_id == session {
            return Ok(held);
        }
        if !ctx.is_human()
            && let Some(o) = owner(&*tx, ctx.now, held)?
        {
            let name = o.session_name.as_deref().map(|n| format!(" (\"{n}\")")).unwrap_or_default();
            return Err(Error::refused(format!(
                "{} is session {}{name}'s claim; message it with `loom room say --to \"{}\"`, or the owner releases it",
                o.claim.label(),
                o.claim.session_id,
                o.session_name.as_deref().unwrap_or(&o.claim.session_id)
            ))
            .with_details(json!({"claimed_by": o.claim.session_id})));
        }
    }
    let c = AreaClaim { repo, glob, session_id: session.clone(), claimed_at: ctx.now };
    tx.put_area_claim(&c)?;
    let ev = ctx
        .event(ty::AREA_CLAIMED)
        .session(Some(&session))
        .subject(c.label())
        .data(json!({"repo": c.repo, "glob": c.glob}));
    emit(tx, ctx, ev)?;
    Ok(c)
}

/// Drops an area claim: its own session, or the owner, may (and anyone once it lapsed).
pub fn unclaim(tx: &mut dyn Tx, ctx: &Ctx, spec: &str, glob: Option<&str>) -> Result<bool> {
    let repo = repo_name(ctx.cfg, spec)?;
    let glob = clean_glob(glob)?;
    let Some(held) = tx.area_claims(None)?.into_iter().find(|c| c.repo == repo && c.glob == glob) else {
        return Ok(false);
    };
    let mine = ctx.session_id.as_deref() == Some(held.session_id.as_str());
    if !mine && !ctx.is_human() && owner(&*tx, ctx.now, held.clone())?.is_some() {
        return Err(Error::refused(format!(
            "{} is session {}'s claim; only it or the owner releases it",
            held.label(),
            held.session_id
        )));
    }
    tx.delete_area_claim(&repo, glob.as_deref())?;
    let ev = ctx
        .event(ty::AREA_RELEASED)
        .session(Some(&held.session_id))
        .subject(held.label())
        .data(json!({"repo": held.repo, "glob": held.glob, "by": ctx.actor.id}));
    emit(tx, ctx, ev)?;
    Ok(true)
}

/// Other sessions' claims an action in `repo` runs into. With `files`, a glob claim counts when a file matches;
/// without them (a merge of a PR loom has no file list for), every glob claim in the repo counts.
pub fn conflicts(
    r: &dyn Reader,
    now: Ts,
    repo: &str,
    files: Option<&[String]>,
    me: Option<&str>,
) -> Result<Vec<AreaOwner>> {
    Ok(active(r, now, None)?
        .into_iter()
        .filter(|o| o.claim.repo == repo && Some(o.claim.session_id.as_str()) != me)
        .filter(|o| match (&o.claim.glob, files) {
            (None, _) | (Some(_), None) => true,
            (Some(g), Some(files)) => files.iter().any(|f| glob_match(g, f)),
        })
        .collect())
}

/// The repos a session works in: its area claims, the items and PRs it claims, its runs' items and working
/// directories.
pub fn session_repos(r: &dyn Reader, cfg: &Config, session: &Session) -> Result<Vec<String>> {
    let runs = r.runs(&RunQuery { session_id: Some(session.id.clone()), ..Default::default() })?;
    repos_with_runs(r, cfg, session, &runs)
}

/// `session_repos` from runs of the session already read: its live runs count.
pub fn repos_with_runs(r: &dyn Reader, cfg: &Config, session: &Session, runs: &[Run]) -> Result<Vec<String>> {
    let mut out: BTreeSet<String> = BTreeSet::new();
    let name_of = |repo: &str| cfg.gh.resolve_service(repo).map(|(_, n)| n);
    out.extend(r.area_claims(Some(&session.id))?.into_iter().map(|c| c.repo));
    out.extend(session.cwd.as_deref().and_then(|c| cfg.gh.repo_for_path(c)));
    let mut items: BTreeSet<String> = BTreeSet::new();
    for c in r.claims(Some(&session.id))? {
        match c.kind {
            ClaimKind::Work => {
                items.insert(c.target);
            }
            ClaimKind::Pr => {
                if let Some(p) = r.pr(&c.target)? {
                    out.extend(name_of(p.repo.rsplit('/').next().unwrap_or(&p.repo)));
                }
            }
            ClaimKind::Branch => {}
        }
    }
    for run in runs.iter().filter(|run| !run.exec_state.is_ended()) {
        out.extend(run.cwd.as_deref().and_then(|c| cfg.gh.repo_for_path(c)));
        items.extend(run.work_id.clone());
    }
    for id in items {
        if let Some(w) = r.work(&id)? {
            out.extend(w.repo.as_deref().and_then(name_of));
        }
    }
    Ok(out.into_iter().collect())
}
