//! How closely two sessions work together, from what loom recorded over the last week: their messages to each
//! other, the items and files they share, the overlaps between their branches and the repos they both work in.
//! A day-old fact counts half; a week-old one not at all.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::Result;
use crate::store::{EventQuery, Reader, RunQuery};

use super::super::{Ctx, area};

const WINDOW: std::time::Duration = std::time::Duration::from_secs(7 * 86_400);
const HALF_LIFE_HOURS: f64 = 24.0;
/// The newest events of a kind read, so a busy week stays a bounded read.
const EVENTS_READ: usize = 5000;
const REQUEST: f64 = 1.5;
const MESSAGE: f64 = 1.0;
const ITEM: f64 = 2.0;
const FILE: f64 = 1.0;
const OVERLAP: f64 = 3.0;
const REPO: f64 = 0.25;
const REPOS_COUNTED: usize = 2;
/// The score at which a pair is about 63% tied (w = 1 − e^(−score/8)).
const SCALE: f64 = 8.0;

/// What one pair's score is made of, each already weighted and aged.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Sources {
    pub requests: f64,
    pub messages: f64,
    pub items: f64,
    pub files: f64,
    pub overlaps: f64,
    pub repos: f64,
}

impl Sources {
    pub fn score(&self) -> f64 {
        self.requests + self.messages + self.items + self.files + self.overlaps + self.repos
    }

    /// The tie between 0 and 1.
    pub fn w(&self) -> f64 {
        1.0 - (-self.score() / SCALE).exp()
    }
}

/// A pair of session ids, the smaller first.
pub type PairKey = (String, String);

fn key(a: &str, b: &str) -> Option<PairKey> {
    match a.cmp(b) {
        std::cmp::Ordering::Less => Some((a.to_string(), b.to_string())),
        std::cmp::Ordering::Greater => Some((b.to_string(), a.to_string())),
        std::cmp::Ordering::Equal => None,
    }
}

/// How much a fact `at` still counts `now`.
fn aged(at: Ts, now: Ts) -> f64 {
    let hours = now.secs_since(at).max(0) as f64 / 3600.0;
    if hours > WINDOW.as_secs() as f64 / 3600.0 { 0.0 } else { 0.5f64.powf(hours / HALF_LIFE_HOURS) }
}

/// The ties between `sessions`, by pair; pairs with nothing shared are left out.
pub fn between(r: &dyn Reader, ctx: &Ctx, sessions: &[Session]) -> Result<BTreeMap<PairKey, Sources>> {
    let ids: BTreeSet<&str> = sessions.iter().map(|s| s.id.as_str()).collect();
    let mut out: BTreeMap<PairKey, Sources> = BTreeMap::new();
    let since = ctx.now.minus(WINDOW);
    let recent = |kind: &str| -> Result<Vec<Event>> {
        r.events(&EventQuery {
            kinds: vec![kind.to_string()],
            since: Some(since),
            newest_first: true,
            limit: Some(EVENTS_READ),
            ..Default::default()
        })
    };

    for e in recent(ty::MSG_SENT)? {
        let Some(from) = e.session_id.as_deref().filter(|s| ids.contains(s)) else { continue };
        if e.actor_id.starts_with("service:") || broadcast(&e) {
            continue;
        }
        let asks = matches!(e.data.get("kind").and_then(Value::as_str), Some("request" | "handoff"));
        let weight = if asks { REQUEST } else { MESSAGE } * aged(e.ts, ctx.now);
        let to: BTreeSet<&str> = recipients(&e).filter(|s| ids.contains(s)).collect();
        for s in to {
            if let Some(k) = key(from, s) {
                let p = out.entry(k).or_default();
                if asks { p.requests += weight } else { p.messages += weight }
            }
        }
    }

    // Each session's newest touch of an item: a claim it holds now, or a run of its in the window.
    let mut items: BTreeMap<String, BTreeMap<&str, Ts>> = BTreeMap::new();
    for s in sessions {
        for c in r.claims(Some(&s.id))?.into_iter().filter(|c| c.kind == ClaimKind::Work) {
            touch(&mut items, c.target, &s.id, ctx.now);
        }
        let runs = r.runs(&RunQuery { session_id: Some(s.id.clone()), ..Default::default() })?;
        for run in runs.into_iter().filter(|run| run.last_seen_at >= since) {
            if let Some(w) = run.work_id {
                touch(&mut items, w, &s.id, run.last_seen_at);
            }
        }
    }
    shared(&mut out, &items, ITEM, ctx.now, |p, x| p.items += x);

    let mut files: BTreeMap<String, BTreeMap<&str, Ts>> = BTreeMap::new();
    for e in recent(ty::CLAIM_TAKE)? {
        let (Some(subject), Some(s)) = (e.subject.clone(), e.session_id.as_deref()) else { continue };
        if let Some(s) = ids.get(s) {
            touch(&mut files, subject, s, e.ts);
        }
    }
    shared(&mut out, &files, FILE, ctx.now, |p, x| p.files += x);

    for e in recent(ty::OVERLAP_FOUND)? {
        let side = |k: &str| e.data.get(k).and_then(|v| v.get("session")).and_then(Value::as_str);
        if let (Some(a), Some(b)) = (side("a"), side("b"))
            && ids.contains(a)
            && ids.contains(b)
            && let Some(k) = key(a, b)
        {
            out.entry(k).or_default().overlaps += OVERLAP * aged(e.ts, ctx.now);
        }
    }

    let repos: Vec<(&str, BTreeSet<String>)> = sessions
        .iter()
        .map(|s| Ok((s.id.as_str(), area::session_repos(r, ctx.cfg, s)?.into_iter().collect())))
        .collect::<Result<_>>()?;
    for (i, (a, ra)) in repos.iter().enumerate() {
        for (b, rb) in &repos[i + 1..] {
            let n = ra.intersection(rb).count().min(REPOS_COUNTED);
            if n > 0
                && let Some(k) = key(a, b)
            {
                out.entry(k).or_default().repos += REPO * n as f64;
            }
        }
    }
    Ok(out)
}

/// To everyone or a whole repo: heard by all, so it ties nobody to anybody.
fn broadcast(e: &Event) -> bool {
    let to = e.data.get("to").and_then(Value::as_str).unwrap_or("");
    to == "all" || to.starts_with("repo:")
}

/// The sessions a message reached (`S` or `S/agent` keys).
fn recipients(e: &Event) -> impl Iterator<Item = &str> {
    e.data
        .get("recipients")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|k| k.split_once('/').map_or(k, |(s, _)| s))
}

fn touch<'a>(map: &mut BTreeMap<String, BTreeMap<&'a str, Ts>>, what: String, session: &'a str, at: Ts) {
    let t = map.entry(what).or_default().entry(session).or_insert(at);
    if at > *t {
        *t = at;
    }
}

/// Adds `weight` for each thing two sessions both touched, aged by the older of their two touches.
fn shared(
    out: &mut BTreeMap<PairKey, Sources>,
    by_thing: &BTreeMap<String, BTreeMap<&str, Ts>>,
    weight: f64,
    now: Ts,
    add: impl Fn(&mut Sources, f64),
) {
    for touches in by_thing.values() {
        let list: Vec<(&&str, &Ts)> = touches.iter().collect();
        for (i, (a, ta)) in list.iter().enumerate() {
            for (b, tb) in &list[i + 1..] {
                if let Some(k) = key(a, b) {
                    add(out.entry(k).or_default(), weight * aged((**ta).min(**tb), now));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fact_halves_each_day_and_ends_after_a_week() {
        let now: Ts = "2026-11-10T10:00:00Z".parse().unwrap();
        assert!((aged(now, now) - 1.0).abs() < 1e-9);
        assert!((aged(now.minus(std::time::Duration::from_secs(86_400)), now) - 0.5).abs() < 1e-9);
        assert_eq!(aged(now.minus(std::time::Duration::from_secs(8 * 86_400)), now), 0.0);
    }

    #[test]
    fn the_tie_grows_with_the_score_and_stays_under_one() {
        let s = |requests: f64| Sources { requests, ..Default::default() };
        assert_eq!(s(0.0).w(), 0.0);
        assert!((s(8.0).w() - (1.0 - (-1.0f64).exp())).abs() < 1e-9);
        assert!(s(4.0).w() < s(8.0).w() && s(100.0).w() < 1.0);
    }

    #[test]
    fn a_pair_is_keyed_one_way_and_never_with_itself() {
        assert_eq!(key("b", "a"), Some(("a".into(), "b".into())));
        assert_eq!(key("a", "a"), None);
    }
}
