//! Who carries what (CER-503): per person and per live session, the open items on now each is working on, the urgent
//! or blocked ones, the reviews waiting, and what reached prod this week; anyone over `load.max_items` is flagged.
//! Load is what someone does, never what they are accountable for. A lead saw
//! Hoshi holding ten items only by counting `room who` by hand, and every Jira card named one person. Read from
//! claims, accountability, PRs and stage changes; nothing is stored.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::clock::Ts;
use crate::config::Config;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::kpi::insights::week_of;
use crate::kpi::metrics;
use crate::store::{EventQuery, PrQuery, Reader, RunQuery, WorkQuery};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holder {
    Person,
    Session,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Load {
    /// The person's id or the session's id: what the board filters by.
    pub id: String,
    pub name: String,
    pub holder: Holder,
    /// Open items on now it works on: a session's claims and live runs, a teammate's open PRs.
    pub open: Vec<String>,
    /// Of those, the urgent or blocked ones.
    pub critical: Vec<String>,
    /// Open PRs on those items not yet approved; for the owner, the reviews and decisions waiting on them.
    pub reviews: u32,
    /// Items it worked on that first reached prod this week (Monday 00:00 UTC on).
    pub shipped_week: Vec<String>,
    /// Holds more open items than `load.max_items`.
    pub over: bool,
    /// Open items on now it is accountable for: shown apart, never counted as load.
    #[serde(default)]
    pub accountable: u32,
    /// A teammate's open Jira tickets, by key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tickets: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Team {
    pub people: Vec<Load>,
    pub sessions: Vec<Load>,
    pub max_items: u32,
}

/// The person or session holding an item: the live session that claims it, else its accountable person's name.
pub fn holder(r: &dyn Reader, cfg: &Config, now: Ts, work_id: &str) -> Result<Option<String>> {
    if let Some(name) = super::claim::owner(r, now, ClaimKind::Work, work_id)?.and_then(|o| o.session_name) {
        return Ok(Some(name));
    }
    Ok(r.work(work_id)?.and_then(|w| w.accountable_id).map(|a| person_name(cfg, &a)))
}

pub fn person_name(cfg: &Config, id: &str) -> String {
    super::people::people(cfg).into_iter().find(|p| p.id == id).map_or_else(|| id.to_string(), |p| p.name)
}

fn is_open(w: &Work) -> bool {
    w.horizon == Horizon::Now && !w.stage.is_terminal() && !matches!(w.state, WorkState::Done | WorkState::Cancelled)
}

fn is_critical(w: &Work) -> bool {
    w.priority == Priority::Urgent || w.blocked
}

pub fn team(r: &dyn Reader, ctx: &Ctx) -> Result<Team> {
    team_with(r, ctx, None)
}

/// `team` with Needs you already read by the caller (CER-572: Today read it twice).
pub fn team_with(r: &dyn Reader, ctx: &Ctx, needs: Option<&super::home::NeedsMe>) -> Result<Team> {
    let max = super::settings::count(r, ctx.cfg, "load.max_items")? as u32;
    let works: BTreeMap<String, Work> =
        r.works(&WorkQuery::default())?.into_iter().map(|w| (w.id.clone(), w)).collect();
    let shipped = shipped_this_week(r, ctx)?;
    let open_prs = r.prs(&PrQuery { states: vec![PrState::Open, PrState::Draft], ..Default::default() })?;
    let mut reviews_of: BTreeMap<String, u32> = BTreeMap::new();
    for p in open_prs.iter().filter(|p| p.state == PrState::Open && p.review != PrReview::Approved) {
        for w in p.work_id.iter().chain(&p.also_work) {
            *reviews_of.entry(w.clone()).or_default() += 1;
        }
    }
    let load = |id: String, name: String, holder: Holder, ids: Vec<String>, done: Vec<String>| {
        let mut open: Vec<String> = ids.into_iter().filter(|id| works.get(id).is_some_and(is_open)).collect();
        open.sort();
        open.dedup();
        let critical = open.iter().filter(|id| works.get(*id).is_some_and(is_critical)).cloned().collect();
        let reviews = open.iter().map(|id| reviews_of.get(id).copied().unwrap_or(0)).sum();
        let over = open.len() as u32 > max;
        Load { id, name, holder, open, critical, reviews, shipped_week: done, over, accountable: 0, tickets: Vec::new() }
    };

    // Who worked on each item shipped this week: the sessions whose runs were on it, live or ended since.
    let mut shipped_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for id in &shipped {
        let mut seen = BTreeSet::new();
        for run in r.runs(&RunQuery { work_id: Some(id.clone()), ..Default::default() })? {
            if let Some(s) = run.session_id
                && seen.insert(s.clone())
            {
                shipped_by.entry(s).or_default().push(id.clone());
            }
        }
    }

    // A session carries what it claims and what its live runs are on.
    let mut sessions = Vec::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for s in r.live_sessions()? {
        let mut ids: Vec<String> =
            r.claims(Some(&s.id))?.into_iter().filter(|c| c.kind == ClaimKind::Work).map(|c| c.target).collect();
        let runs = r.runs(&RunQuery { session_id: Some(s.id.clone()), states: super::live_states(), ..Default::default() })?;
        ids.extend(runs.into_iter().filter_map(|run| run.work_id));
        taken.extend(ids.iter().cloned());
        let done = shipped_by.remove(&s.id).unwrap_or_default();
        let l = load(s.id.clone(), super::msg::session_label(&s), Holder::Session, ids, done);
        if !l.open.is_empty() || !l.shipped_week.is_empty() {
            sessions.push(l);
        }
    }
    for (id, done) in shipped_by {
        if let Some(s) = r.session(&id)? {
            sessions.push(load(s.id.clone(), super::msg::session_label(&s), Holder::Session, Vec::new(), done));
        }
    }

    let mut sessions = merged_by_name(sessions);

    // A person carries what they do and what they hold (CER-507: the owner was missing from the load line while
    // holding the last two steps of an epic): the open items they are accountable for that no live session claims
    // or runs (`holder`'s rule) and that aren't an epic with open parts, a teammate also the items of their open PRs and their open Jira tickets, and the
    // owner, whose agents write as them, the reviews and decisions that wait on them.
    let external = crate::jira::external(r)?;
    let read;
    let needs = match needs {
        Some(n) => n,
        None => {
            read = super::home::needs_me(r, ctx)?;
            &read
        }
    };
    let mut people = Vec::new();
    // An epic with open parts is held through its parts, never counted again itself.
    let parents = super::next::open_parents(r)?;
    for p in super::people::people(ctx.cfg) {
        let held = works
            .values()
            .filter(|w| w.accountable_id.as_deref() == Some(p.id.as_str()))
            .filter(|w| !taken.contains(&w.id) && !parents.contains(&w.id))
            .map(|w| w.id.clone());
        let mut l = if p.is_self {
            let mut l = load(p.id.clone(), p.name.clone(), Holder::Person, held.collect(), Vec::new());
            l.reviews = (needs.reviews.len() + needs.decisions.len()) as u32;
            l
        } else {
            let ids: Vec<String> = open_prs
                .iter()
                .filter(|pr| pr.author_id.as_deref() == Some(p.id.as_str()))
                .flat_map(|pr| pr.work_id.iter().chain(&pr.also_work).cloned())
                .chain(held)
                .collect();
            let done: Vec<String> = shipped
                .iter()
                .filter(|id| works.get(*id).is_some_and(|w| w.accountable_id.as_deref() == Some(p.id.as_str())))
                .cloned()
                .collect();
            let mut l = load(p.id.clone(), p.name.clone(), Holder::Person, ids, done);
            l.tickets = external.iter().filter(|e| e.open() && e.person.as_deref() == Some(p.id.as_str())).map(|e| e.key.clone()).collect();
            l.over = (l.open.len() + l.tickets.len()) as u32 > max;
            l
        };
        l.accountable = works.values().filter(|w| w.accountable_id.as_deref() == Some(p.id.as_str()) && is_open(w)).count() as u32;
        if !l.open.is_empty() || !l.tickets.is_empty() || l.reviews > 0 || !l.shipped_week.is_empty() {
            people.push(l);
        }
    }
    let busiest =
        |a: &Load, b: &Load| b.over.cmp(&a.over).then(b.open.len().cmp(&a.open.len())).then(a.name.cmp(&b.name));
    people.sort_by(busiest);
    sessions.sort_by(busiest);
    Ok(Team { people, sessions, max_items: max })
}

/// Sessions sharing a name are one name to a reader (CER-507: "Kaze 2, Kaze 1"): their items and output merge.
fn merged_by_name(sessions: Vec<Load>) -> Vec<Load> {
    let mut out: Vec<Load> = Vec::new();
    for l in sessions {
        match out.iter_mut().find(|o| o.name == l.name) {
            Some(o) => {
                let merged =
                    [(&mut o.open, l.open), (&mut o.critical, l.critical), (&mut o.shipped_week, l.shipped_week)];
                for (into, from) in merged {
                    into.extend(from);
                    into.sort();
                    into.dedup();
                }
                o.reviews += l.reviews;
                o.over |= l.over;
            }
            None => out.push(l),
        }
    }
    out
}

/// A name with what it is, so a reader tells people from agents: "Ana (person)", "Kaze (AI agent session)".
pub fn labelled(l: &Load) -> String {
    match l.holder {
        Holder::Person => format!("{} (person)", l.name),
        Holder::Session => format!("{} (AI agent session)", l.name),
    }
}

/// Items that first reached prod this week, as `kpi::metrics::shipped` counts them, reading only this week's stage
/// changes and each candidate's own history (Home reads this on every refresh).
fn shipped_this_week(r: &dyn Reader, ctx: &Ctx) -> Result<BTreeSet<String>> {
    let week = week_of(ctx.now);
    let q = EventQuery { kinds: vec![ty::WORK_STAGE_CHANGED.into()], since: Some(week), ..Default::default() };
    let candidates: BTreeSet<String> = metrics::shipped(&metrics::stage_changes(&r.events(&q)?)).into_keys().collect();
    let mut out = BTreeSet::new();
    for id in candidates {
        let q =
            EventQuery { kinds: vec![ty::WORK_STAGE_CHANGED.into()], work_id: Some(id.clone()), ..Default::default() };
        if metrics::shipped(&metrics::stage_changes(&r.events(&q)?))
            .get(&id)
            .is_some_and(|t| *t >= week && *t <= ctx.now)
        {
            out.insert(id);
        }
    }
    Ok(out)
}

impl Team {
    /// One sentence: who holds the most, who is over the limit and with what.
    pub fn sentence(&self) -> String {
        let all: Vec<&Load> = self.sessions.iter().chain(&self.people).collect();
        if all.iter().all(|l| l.open.is_empty()) {
            return "Nobody is working on an open item on now.".into();
        }
        let over: Vec<String> = all
            .iter()
            .filter(|l| l.over)
            .map(|l| {
                let urgent = if l.critical.is_empty() {
                    String::new()
                } else {
                    format!(", {} urgent or blocked", l.critical.len())
                };
                format!("{} works on {} open items{urgent}", labelled(l), l.open.len())
            })
            .collect();
        let rest: Vec<String> = all
            .iter()
            .filter(|l| !l.over && !l.open.is_empty())
            .take(3)
            .map(|l| format!("{} {}", labelled(l), l.open.len()))
            .collect();
        let rest = if rest.is_empty() { String::new() } else { format!("; others: {}", rest.join(", ")) };
        if over.is_empty() {
            format!("Nobody works on more than {} open items{rest}.", self.max_items)
        } else {
            format!("Over {} open items: {}{rest}.", self.max_items, over.join("; "))
        }
    }

    /// What reached prod this week, per AI agent session that worked on it and per teammate accountable for it.
    pub fn output_sentence(&self) -> String {
        let mut by: Vec<&Load> =
            self.sessions.iter().chain(&self.people).filter(|l| !l.shipped_week.is_empty()).collect();
        by.sort_by(|a, b| b.shipped_week.len().cmp(&a.shipped_week.len()).then(a.name.cmp(&b.name)));
        if by.is_empty() {
            return "No live session's work reached prod this week yet.".into();
        }
        let parts: Vec<String> = by.iter().map(|l| format!("{} {}", labelled(l), l.shipped_week.len())).collect();
        format!("Reached prod this week, by who worked on it: {}.", parts.join(", "))
    }
}
