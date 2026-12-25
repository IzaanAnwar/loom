//! An item here can wait on a teammate's item: a team outcome (`TEAM-n`) or a teammate's item under one
//! (`person:ID`). A team outcome counts as merged at the first merge of any item under it and as shipped when the
//! team board closes it (every item under it in prod); wait `--until shipped` for the whole outcome. Each link pass asks the hub when the items waited on merged and reached prod (from the facts their
//! laptops share), and the session holding the waiting item (else this laptop's orchestrator) is told once, by
//! loom, as data.

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::msg::Post;
use super::{Ctx, emit};
use crate::clock::Ts;
use crate::domain::model::*;
use crate::domain::team::shared::{DepRef, DepState, MAX_DEPS};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

pub const DEPS: &str = "team.deps";
pub const ADDED: &str = "team.dep.added";
pub const REMOVED: &str = "team.dep.removed";
pub const MET: &str = "team.dep.met";

/// What the waiting item waits for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Until {
    /// Its first merge (ordered after it).
    #[default]
    Merged,
    /// It reaching prod (blocked by it).
    Shipped,
}

impl Until {
    pub fn parse(s: &str) -> Result<Until> {
        match s.trim() {
            "merged" => Ok(Until::Merged),
            "shipped" => Ok(Until::Shipped),
            _ => Err(Error::usage("--until is merged or shipped")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Until::Merged => "merged",
            Until::Shipped => "shipped",
        }
    }
}

/// One wait: item `work` here on `on`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dep {
    pub work: String,
    pub on: DepRef,
    pub until: Until,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub met_at: Option<Ts>,
    /// The `team.dep.added` event it came from: a wait removed and added again is a new wait, told again.
    #[serde(default)]
    pub added: i64,
}

impl Dep {
    fn key(&self) -> String {
        format!("{}>{}", self.work, self.on.label())
    }
}

/// `TEAM-n` (a team outcome, by the linked hub's prefix) or `person:ID` (a teammate's item).
pub fn parse_on(r: &dyn Reader, ctx: &Ctx, spec: &str) -> Result<DepRef> {
    let spec = spec.trim();
    let id_ok = |id: &str| {
        id.split_once('-').is_some_and(|(p, n)| {
            !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric()) && n.parse::<u64>().is_ok_and(|n| n > 0)
        })
    };
    if let Some((person, id)) = spec.split_once(':') {
        let mate = super::team::teammate(ctx.cfg, person)
            .filter(|a| a.session.is_none())
            .ok_or_else(|| Error::usage(format!("{person:?} is not a [team] member")))?;
        if !id_ok(id) {
            return Err(Error::usage(format!("{id:?} is not an item id (ID-n)")));
        }
        return Ok(DepRef { person: Some(mate.person), work: id.to_uppercase() });
    }
    let prefix = r.meta("link.prefix")?;
    if id_ok(spec) && prefix.is_some_and(|p| spec.split_once('-').is_some_and(|(x, _)| x.eq_ignore_ascii_case(&p))) {
        return Ok(DepRef { person: None, work: spec.to_uppercase() });
    }
    Err(Error::usage(format!(
        "{spec:?} names no teammate's item: a team outcome (TEAM-n on the linked hub) or person:ID for a teammate's \
         item under one"
    )))
}

/// Every wait still open (not met, not removed), oldest first.
pub fn open(r: &dyn Reader) -> Result<Vec<Dep>> {
    let q = EventQuery { kinds: vec![ADDED.into(), REMOVED.into(), MET.into()], ..Default::default() };
    let mut out: Vec<Dep> = Vec::new();
    for e in r.events(&q)? {
        let Ok(mut d) = serde_json::from_value::<Dep>(e.data.clone()) else { continue };
        out.retain(|x| x.key() != d.key());
        if e.kind == ADDED {
            d.added = e.seq;
            out.push(d);
        }
    }
    Ok(out)
}

/// `loom work after ITEM-n --on TEAM-3|person:ID`: `work` waits on a teammate's item.
pub fn add(tx: &mut dyn Tx, ctx: &Ctx, work: &str, on: &str, until: Until) -> Result<Dep> {
    super::settings::need_flag(&*tx, ctx.cfg, DEPS, "waiting on a teammate's item")?;
    let work = super::need_work(&*tx, work)?.id;
    let on = parse_on(&*tx, ctx, on)?;
    let d = Dep { work: work.clone(), on, until, met_at: None, added: 0 };
    emit(tx, ctx, ctx.event(ADDED).work(Some(&work)).subject(d.on.label()).data(json!(d)))?;
    Ok(d)
}

/// `loom work after ITEM-n --on X --remove`.
pub fn remove(tx: &mut dyn Tx, ctx: &Ctx, work: &str, on: &str) -> Result<Dep> {
    let work = super::need_work(&*tx, work)?.id;
    let on = parse_on(&*tx, ctx, on)?;
    let d = open(&*tx)?
        .into_iter()
        .find(|d| d.work == work && d.on == on)
        .ok_or_else(|| Error::not_found("wait on a teammate's item", &format!("{work} on {}", on.label())))?;
    emit(tx, ctx, ctx.event(REMOVED).work(Some(&work)).subject(d.on.label()).data(json!(d)))?;
    Ok(d)
}

/// The teammates' items this laptop's open waits are on. None while `team.deps` is off.
pub fn watched(r: &dyn Reader, ctx: &Ctx) -> Result<Vec<DepRef>> {
    if !super::settings::flag(r, ctx.cfg, DEPS)? {
        return Ok(vec![]);
    }
    let mut out: Vec<DepRef> = open(r)?.into_iter().map(|d| d.on).collect();
    out.sort();
    out.dedup();
    out.truncate(MAX_DEPS);
    Ok(out)
}

/// Applies what the hub said: each open wait whose item merged (or shipped, as it asked) is met once, and the
/// session holding the waiting item is told. How many were met.
pub fn apply(tx: &mut dyn Tx, ctx: &Ctx, states: &[DepState]) -> Result<usize> {
    if states.is_empty() || !super::settings::flag(&*tx, ctx.cfg, DEPS)? {
        return Ok(0);
    }
    let loom = super::team::service(tx, ctx)?;
    let mut n = 0;
    for d in open(&*tx)? {
        let Some(s) = states.iter().find(|s| s.dep == d.on) else { continue };
        let at = match d.until {
            Until::Merged => s.merged_at.or(s.shipped_at),
            Until::Shipped => s.shipped_at,
        };
        let Some(at) = at else { continue };
        let met = Dep { met_at: Some(at), ..d.clone() };
        let ev = loom.event(MET).work(Some(&d.work)).subject(d.on.label()).data(json!(met));
        if emit(tx, &loom, ev.dedupe(format!("{MET}:{}:{}:{}", d.key(), d.until.as_str(), d.added)))?.is_none() {
            continue;
        }
        n += 1;
        let to = match super::claim::owner(&*tx, ctx.now, ClaimKind::Work, &d.work)? {
            Some(o) => o.claim.session_id,
            None => "orchestrator".into(),
        };
        let text = format!(
            "{} {} at {at} on the team board: {} was waiting on it (`loom work show {}`)",
            d.on.label(),
            if s.merged_at.is_some() && d.until == Until::Merged { "merged" } else { "reached prod" },
            d.work,
            d.work
        );
        let post = Post { to: Some(to), text, work: Some(d.work.clone()), wakes: true, ..Default::default() };
        super::msg::post(tx, &loom, &post)?;
    }
    Ok(n)
}

/// The waits of `work`, open and met, for its card.
pub fn of(r: &dyn Reader, work: &str) -> Result<Vec<Dep>> {
    let mut out: Vec<Dep> = open(r)?.into_iter().filter(|d| d.work == work).collect();
    let q = EventQuery { kinds: vec![MET.into()], work_id: Some(work.to_string()), ..Default::default() };
    out.extend(r.events(&q)?.into_iter().filter_map(|e| serde_json::from_value::<Dep>(e.data).ok()));
    Ok(out)
}
