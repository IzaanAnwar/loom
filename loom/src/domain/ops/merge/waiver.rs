//! A merge without green CI. `--no-ci` is the owner's own, for a PR on which no checks ran. An early merge, before
//! CI finishes, goes over exactly the checks one `pr.early_merge` fact names: each check not green on the PR's head
//! then, by its name and its own link (`check_identity`: GitHub lets two checks share a name, never a link), for
//! that PR (GitHub's node id), that head and one merger. The owner's own records it as he runs it; an agent's only
//! with his confirmation of loom's words for exactly those ("Let Kaze (session 5f0c8a2e) merge acme/app#41 now at
//! a1b2c3d, before 'e2e (https://…)' finishes").

use serde_json::json;

use super::super::proven::{self, Confirmation, Proven};
use super::super::{Ctx, emit};
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

/// What a merge pins: the head and base it merges, and how it may go without green CI.
#[derive(Clone, Debug, Default)]
pub struct Pin {
    pub head: Option<String>,
    pub base: Option<String>,
    /// The owner merges a PR on which no checks ran.
    pub no_ci: bool,
    /// Before CI finishes, over the checks the caller's `pr.early_merge` at this head names.
    pub early: bool,
}

/// A check as an early merge names it: `name (link)`, the text `merge-when-green.sh` prints too. None for a check
/// without a link, which nothing tells apart from another of its name.
fn check_identity(check: &serde_json::Value) -> Option<String> {
    let name = check.get("name")?.as_str()?;
    let link = check.get("url")?.as_str().filter(|u| !u.is_empty())?;
    Some(format!("{name} ({link})"))
}

/// The checks not green on the PR's head as the latest sync read them (`state`, the sync's one verdict per check),
/// each by `check_identity`: still running, and failed. Err(why) when loom can't name each of them.
fn unfinished(pr: &Pr) -> std::result::Result<(Vec<String>, Vec<String>), String> {
    if !pr.detail.checks_complete {
        return Err("GitHub lists more checks on this head than loom read, so an early merge can't name them all: \
                    wait for CI"
            .into());
    }
    let (mut running, mut failed) = (Vec::new(), Vec::new());
    for check in pr.checks.as_array().into_iter().flatten() {
        let state = check.get("state").and_then(|s| s.as_str()).unwrap_or(CiState::Pending.as_str());
        if state == CiState::Success.as_str() {
            continue;
        }
        let name = check.get("name").and_then(|n| n.as_str()).unwrap_or("a check");
        let id = check_identity(check)
            .ok_or_else(|| format!("{name} has no link to tell it apart from another of its name: wait for CI"))?;
        match state == CiState::Failure.as_str() {
            true => failed.push(id),
            false => running.push(id),
        }
    }
    if pr.ci == CiState::Failure && failed.is_empty() {
        return Err("CI failed on this head but no failed check is listed: wait for CI".into());
    }
    Ok((running, failed))
}

/// An early merge of one PR at one head as its merger would record it now.
#[derive(Debug)]
pub struct EarlyMerge {
    /// The session that merges it; none for the owner himself.
    pub session: Option<String>,
    pub head: String,
    /// Every check it goes over, by `check_identity`, sorted.
    pub checks: Vec<String>,
    /// loom's words name the merger, the PR, the head and each check; its identity is the PR's node id, the head,
    /// the merger's whole session id and the checks.
    pub confirmation: Confirmation,
}

/// The early merge of the PR at `url` at `head` that the caller would make: refused unless loom synced exactly that
/// head and can name every check not green on it. None while its own latest one already covers them.
pub fn early_merge(r: &dyn Reader, ctx: &Ctx, url: &str, head: &str) -> Result<Option<EarlyMerge>> {
    let pr = r.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    let synced = pr.head_sha.as_deref().unwrap_or_default();
    if !super::super::gate::same_sha(synced, head) {
        return Err(Error::refused(format!(
            "loom synced {url} at {} but the merge pins {}: run `loom sync gh --pr {url}`, then this again",
            super::super::gate::short(synced),
            super::super::gate::short(head)
        )));
    }
    let (running, failed) = unfinished(&pr).map_err(Error::refused)?;
    let session = match ctx.is_human() {
        true => None,
        false => Some(ctx.session_id.clone().ok_or_else(|| {
            Error::refused("an early merge by an agent names its session, and this command runs in none")
        })?),
    };
    let mut checks: Vec<String> = running.iter().chain(&failed).cloned().collect();
    checks.sort();
    if allowed(r, &pr, session.as_deref())?.is_some_and(|named| checks.iter().all(|c| named.contains(c))) {
        return Ok(None);
    }
    let who = match &session {
        Some(s) => super::who::session_handle(r, ctx, s)?,
        None => "the owner".to_string(),
    };
    let quoted = |list: &[String]| list.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ");
    let mut over = Vec::new();
    if !running.is_empty() {
        over.push(format!("before {} finishes", quoted(&running)));
    }
    if !failed.is_empty() {
        over.push(format!("over failed {}", quoted(&failed)));
    }
    let short = super::super::gate::short(synced);
    let words = format!("Let {who} merge {}#{} now at {short}, {}", pr.repo, pr.number, over.join(" and "));
    let identity = format!(
        "PR {} at {synced} by {} over {}",
        super::who::node_id(&pr)?,
        session.as_deref().unwrap_or("the owner"),
        checks.join(" | ")
    );
    Ok(Some(EarlyMerge { session, head: synced.to_string(), checks, confirmation: Confirmation { words, identity } }))
}

/// Records an early merge of the PR at `url` at `head` as the caller's merger makes it: the owner's own as he runs
/// it, an agent's only with his confirmation of exactly `confirmed` (`early_merge`), checked again here. Nothing
/// when its latest one already covers the checks not green now.
pub fn allow_early(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    url: &str,
    head: &str,
    confirmed: Option<&Confirmation>,
    proven: Option<&Proven>,
) -> Result<Option<Event>> {
    let pr = tx.pr(url)?.ok_or_else(|| Error::not_found("PR", url))?;
    super::who::refuse_others(ctx.cfg, &pr)?;
    if pr.state != PrState::Open {
        return Err(Error::refused(format!("{url} is {}: nothing to merge early", pr.state)));
    }
    let Some(now) = early_merge(&*tx, ctx, url, head)? else { return Ok(None) };
    let owner = match ctx.is_human() {
        true => ctx.clone(),
        false => {
            let confirmed = confirmed.ok_or_else(|| {
                Error::refused(format!(
                    "an agent merges {url} before CI finishes only with the owner's confirmation of \"{}\"",
                    now.confirmation.words
                ))
            })?;
            proven::owner_confirmed(ctx, confirmed, &now.confirmation, proven)?
        }
    };
    let data = json!({
        "pr_id": super::who::node_id(&pr)?,
        "head": now.head,
        "session": now.session,
        "checks": now.checks,
        "proof": proven.map(Proven::prompt),
    });
    let ev = owner.event(ty::PR_EARLY_MERGE).work(pr.work_id.as_deref()).subject(pr.url.clone());
    emit(tx, &owner, ev.data(data))
}

/// The checks the latest early merge of `pr` by `session` (none: the owner) names, when it is for this very PR and
/// its current head.
pub(super) fn allowed(r: &dyn Reader, pr: &Pr, session: Option<&str>) -> Result<Option<Vec<String>>> {
    let q = EventQuery { kinds: vec![ty::PR_EARLY_MERGE.into()], subject: Some(pr.url.clone()), ..Default::default() };
    let text = |e: &Event, k: &str| e.data.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let head = pr.head_sha.as_deref().unwrap_or_default();
    let latest = r.events(&q)?.into_iter().rev().find(|e| {
        text(e, "session").as_deref() == session
            && text(e, "pr_id") == pr.detail.node_id
            && text(e, "head").is_some_and(|h| super::super::gate::same_sha(&h, head))
    });
    Ok(latest.map(|e| {
        let checks = e.data.get("checks").and_then(|c| c.as_array()).into_iter().flatten();
        checks.filter_map(|c| c.as_str().map(str::to_string)).collect()
    }))
}

/// Whether `pin` lets the merge by `session` (none: the owner) go without green CI on `pr` as the latest sync read
/// it: Ok(false) when it asks nothing, Err(why) when it asks what this CI doesn't allow.
pub(super) fn ci_waiver(
    r: &dyn Reader,
    pr: &Pr,
    pin: &Pin,
    session: Option<&str>,
) -> Result<std::result::Result<bool, String>> {
    if !pin.no_ci && !pin.early {
        return Ok(Ok(false));
    }
    Ok(match pr.ci {
        CiState::Success => Ok(false),
        CiState::None => Ok(pin.no_ci),
        _ if !pin.early => Err("--no-ci is for a PR on which no checks ran; this one's ran".into()),
        _ => match (unfinished(pr), allowed(r, pr, session)?) {
            (Err(why), _) => Err(why),
            (Ok(_), None) => Err(format!(
                "nobody allowed an early merge of this head: `loom gate early --pr {} --head <head>`",
                pr.url
            )),
            (Ok((running, failed)), Some(named)) => {
                let unnamed: Vec<String> = running.into_iter().chain(failed).filter(|c| !named.contains(c)).collect();
                match unnamed.is_empty() {
                    true => Ok(true),
                    false => Err(format!("checks the early merge didn't name: {}; allow it again", unnamed.join(", "))),
                }
            }
        },
    })
}
