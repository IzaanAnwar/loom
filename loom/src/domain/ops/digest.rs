//! The owner's daily digest, written from facts: what reached prod (and whether its release passed its prod
//! checks), what is QA verified and waits for a release, what is blocked on whom and for how long, which decisions
//! are aging, and items the owner holds that nobody touched for a week (keep, re-plan or drop). One page instead of
//! asking every session for status. And a plan's burn-up: its scope and what reached prod, day by day.

use std::time::Duration;

use serde::Serialize;

use super::Ctx;
use super::standing::{Audience, blocked_words};
use crate::clock::Ts;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{DecisionQuery, Reader, WorkQuery};

const DAY: Duration = Duration::from_secs(86_400);
/// An item the owner holds with no event for this long is asked about.
pub const STALE_OWNED: Duration = Duration::from_secs(7 * 86_400);

/// The note on an item QA verified that waits for a release.
pub const VERIFIED_WAITING: &str = "QA verified, waits for a release";

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Line {
    pub id: String,
    pub title: String,
    /// When it happened, or since when it has been so.
    pub at: Option<Ts>,
    /// For the CLI and agents: may name the loom command that acts on it.
    pub note: String,
    /// The same for the owner in the apps: plain words, no commands.
    pub owner_note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Digest {
    pub at: Ts,
    pub reached_prod: Vec<Line>,
    pub verified_waiting: Vec<Line>,
    pub blocked: Vec<Line>,
    pub aging_decisions: Vec<Line>,
    pub stale_owned: Vec<Line>,
    /// Agents' non-critical asks loom answered with their recommended option (`decide::digest`).
    pub decided_for_you: Vec<Line>,
}

pub fn digest(r: &dyn Reader, ctx: &Ctx) -> Result<Digest> {
    let now = ctx.now;
    let works = r.works(&WorkQuery::default())?;
    let since = now.minus(DAY);
    let prod_today: std::collections::BTreeMap<String, Ts> = r
        .stage_facts(Some(since))?
        .into_iter()
        .filter(|f| f.stage == Stage::InProd.as_str() && f.first_at >= since)
        .map(|f| (f.work_id, f.first_at))
        .collect();
    let releases = r.releases()?;
    let mut reached_prod = Vec::new();
    for w in works.iter().filter(|w| prod_today.contains_key(&w.id)) {
        // Only a release record says it reached prod; a stage alone is no news to report.
        let rel = w.released_in.as_deref().and_then(|id| releases.iter().find(|x| x.id == id));
        if rel.is_none() {
            continue;
        }
        let (note, owner_note) = prod_notes(rel);
        let at = prod_today.get(&w.id).copied();
        reached_prod.push(Line { id: w.id.clone(), title: w.title.clone(), at, note, owner_note });
    }
    let verified_waiting = works
        .iter()
        .filter(|w| w.stage == Stage::QaVerified)
        .map(|w| Line {
            id: w.id.clone(),
            title: w.title.clone(),
            at: w.stage_since,
            note: VERIFIED_WAITING.into(),
            owner_note: VERIFIED_WAITING.into(),
        })
        .collect();
    let mut blocked = Vec::new();
    // An epic is blocked through its children; each child says why on its own line.
    let parents: std::collections::BTreeSet<&str> = works.iter().filter_map(|w| w.parent_id.as_deref()).collect();
    let shown = |w: &&Work| {
        w.blocked && !matches!(w.stage, Stage::InProd | Stage::Cancelled) && !parents.contains(w.id.as_str())
    };
    for w in works.iter().filter(shown) {
        let why = blocked_words(r, ctx.cfg, now, w, Audience::Agents)?.unwrap_or_else(|| "blocked".into());
        let owner_note = blocked_words(r, ctx.cfg, now, w, Audience::Owner)?.unwrap_or_else(|| "blocked".into());
        blocked.push(Line { id: w.id.clone(), title: w.title.clone(), at: w.state_since, note: why, owner_note });
    }
    blocked.sort_by_key(|l| l.at);
    let mut aging_decisions = Vec::new();
    for d in r.decisions(&DecisionQuery { states: vec![DecisionState::Open], ..Default::default() })? {
        // Today leaves out a shipped item's gates; so does this list.
        if now.secs_since(d.opened_at) < DAY.as_secs() as i64 || super::gate::moot(r, &d)? {
            continue;
        }
        let days = now.secs_since(d.opened_at) / 86_400;
        let note = format!("open {days} days");
        // The rail shows the age beside it, so the owner's note says who asks instead.
        let owner_note = asker(r, &d)?.map_or_else(|| "waits for your answer".into(), |n| format!("asked by {n}"));
        aging_decisions.push(Line { id: d.id.clone(), title: d.what.clone(), at: Some(d.opened_at), note, owner_note });
    }
    aging_decisions.sort_by_key(|l| l.at);
    let touched = r.work_touched()?;
    let mut stale_owned: Vec<Line> = works
        .iter()
        .filter(|w| w.accountable_id.as_deref() == Some(ctx.cfg.me.id.as_str()))
        .filter(|w| matches!(w.stage, Stage::Planned | Stage::Building))
        .filter_map(|w| {
            let last = touched.get(&w.id).copied().unwrap_or(w.created_at);
            let days = now.secs_since(last) / 86_400;
            (now.secs_since(last) >= STALE_OWNED.as_secs() as i64).then(|| Line {
                id: w.id.clone(),
                title: w.title.clone(),
                at: Some(last),
                note: format!("untouched {days} days: keep, re-plan or drop"),
                owner_note: "keep, re-plan or drop".into(),
            })
        })
        .collect();
    stale_owned.sort_by_key(|l| l.at);
    let decided_for_you = decided_for_you(r, now)?;
    Ok(Digest { at: now, reached_prod, verified_waiting, blocked, aging_decisions, stale_owned, decided_for_you })
}

/// The agents' non-critical asks loom answered for the owner in the last day, each with the option it chose.
pub fn decided_for_you(r: &dyn Reader, now: Ts) -> Result<Vec<Line>> {
    Ok(super::decide::digest(r, now.minus(DAY))?
        .into_iter()
        .map(|a| Line {
            id: a.id,
            title: a.what,
            at: Some(a.at),
            note: format!("loom chose \"{}\" (routine: {}; asked by {})", a.option, a.kind, a.asked_by),
            owner_note: format!("loom chose “{}”, as recommended", a.option),
        })
        .collect())
}

/// What a release that reached prod says: for the CLI, with the command that records its prod checks; for the owner,
/// without it.
pub fn prod_notes(release: Option<&Release>) -> (String, String) {
    match release {
        Some(x) if x.verified_at.is_some() => {
            let note = format!("{} passed its prod checks", x.id);
            (note.clone(), note)
        }
        Some(x) => (
            format!("{}: prod checks not recorded yet (`loom release verify {}`)", x.id, x.id),
            format!("{}: prod checks not recorded yet", x.id),
        ),
        None => ("no release recorded".into(), "no release recorded".into()),
    }
}

/// The name of the session that asked `d`, when it has one.
fn asker(r: &dyn Reader, d: &Decision) -> Result<Option<String>> {
    let Some(id) = d.asked_by_session.as_deref() else { return Ok(None) };
    Ok(r.session(id)?.and_then(|s| s.name).filter(|n| !n.trim().is_empty()))
}

/// A plan's burn-up, one point per day from its first child: how many children it had (its scope) and how many had
/// reached prod.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BurnUp {
    pub days: Vec<Ts>,
    pub scope: Vec<u32>,
    pub done: Vec<u32>,
}

pub fn burn_up(r: &dyn Reader, ctx: &Ctx, parent: &str) -> Result<BurnUp> {
    let children = r.works(&WorkQuery { parent_id: Some(parent.to_string()), ..Default::default() })?;
    let children: Vec<Work> = children.into_iter().filter(|c| c.stage != Stage::Cancelled).collect();
    let Some(start) = children.iter().map(|c| c.created_at).min() else {
        return Ok(BurnUp { days: vec![], scope: vec![], done: vec![] });
    };
    let facts = r.stage_facts(None)?;
    let prod_at =
        |id: &str| facts.iter().find(|f| f.work_id == id && f.stage == Stage::InProd.as_str()).map(|f| f.first_at);
    let n = (ctx.now.secs_since(start) / 86_400).clamp(0, 365) as u32 + 1;
    let mut out = BurnUp { days: vec![], scope: vec![], done: vec![] };
    for i in 0..n {
        let day = start.plus(DAY * (i + 1)).min(ctx.now);
        out.days.push(day);
        out.scope.push(children.iter().filter(|c| c.created_at <= day).count() as u32);
        out.done.push(children.iter().filter(|c| prod_at(&c.id).is_some_and(|t| t <= day)).count() as u32);
    }
    Ok(out)
}
