//! The town's residents: every session and subagent as a named person. A subagent's name is minted once, inside the
//! write that starts its run, and is a fact in the log (`resident.named`); a session keeps its session name.

pub mod pool;

use std::time::Duration;

use serde_json::json;

use super::{Ctx, emit, names};
use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

/// An ended helper stays parked this long (or until its session ends), then retires.
pub const PARKED_FOR: Duration = Duration::from_secs(24 * 3600);
/// A retired holder's given name is not handed out again for this long.
pub const COOL_OFF: Duration = Duration::from_secs(72 * 3600);
/// Generations of a full name tried once the whole pool is used ("Mika Okafor II").
const GENERATIONS: u32 = 9;

/// Where a resident is in its life, derived from its run and session facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Life {
    Live,
    /// Every incarnation ended, but it may come back: its session is live, or it ended under a day ago.
    Parked {
        since: Ts,
    },
    Retired {
        at: Ts,
    },
}

impl Life {
    pub fn living(self) -> bool {
        !matches!(self, Life::Retired { .. })
    }
}

/// A helper's resident id.
pub fn helper_id(agent_id: &str) -> String {
    format!("a_{agent_id}")
}

/// A session's resident id.
pub fn session_id(session_id: &str) -> String {
    format!("s_{session_id}")
}

/// A resident's life now: live while a run is, parked for a day after (less if its session ended), then retired.
pub fn life(r: &dyn Reader, res: &Resident, now: Ts) -> Result<Life> {
    let session = r.session(&res.session_id)?;
    let (live, end) = match (&res.agent_id, res.kind) {
        (Some(agent), ResidentKind::Helper) => match r.run_by_agent(agent)? {
            Some(run) => (run.exec_state.is_live(), run.ended_at.unwrap_or(run.last_seen_at)),
            None => (false, res.born_at),
        },
        _ => match &session {
            Some(s) => (s.ended_at.is_none(), s.ended_at.unwrap_or(s.last_seen_at)),
            None => (false, res.born_at),
        },
    };
    Ok(life_of(live, end, session.and_then(|s| s.ended_at), now))
}

fn life_of(live: bool, end: Ts, session_end: Option<Ts>, now: Ts) -> Life {
    if live {
        return Life::Live;
    }
    let retire = match session_end {
        Some(s) => s.max(end).min(end.plus(PARKED_FOR)),
        None => end.plus(PARKED_FOR),
    };
    if now < retire { Life::Parked { since: end } } else { Life::Retired { at: retire } }
}

/// Whether `given` is held: by a living resident, by one retired less than the cool-off ago, or by a live session.
fn held(r: &dyn Reader, given: &str, sessions: &[String], now: Ts) -> Result<bool> {
    if sessions.iter().any(|s| s.eq_ignore_ascii_case(given)) {
        return Ok(true);
    }
    for res in r.residents_named(given)? {
        match life(r, &res, now)? {
            Life::Retired { at } if at.plus(COOL_OFF) <= now => {}
            _ => return Ok(true),
        }
    }
    Ok(false)
}

/// The first free given name and unused full name, walking the pool from where `agent_id` hashes.
fn choose(r: &dyn Reader, agent_id: &str, now: Ts) -> Result<(String, String)> {
    let p = pool::pool();
    let sessions: Vec<String> = r.live_sessions()?.into_iter().filter_map(|s| s.name).collect();
    let g0 = (pool::hash(agent_id) % p.given.len() as u64) as usize;
    let f0 = (pool::hash(&format!("{agent_id}#family")) % p.family.len() as u64) as usize;
    for generation in 1..=GENERATIONS {
        for i in 0..p.given.len() {
            let given = p.given[(g0 + i) % p.given.len()];
            if held(r, given, &sessions, now)? {
                continue;
            }
            for j in 0..p.family.len() {
                let full = full_name(given, p.family[(f0 + j) % p.family.len()], generation);
                if r.resident_by_full_name(&full)?.is_none() {
                    return Ok((given.to_string(), full));
                }
            }
        }
    }
    Err(Error::internal("every name in the pool is in use"))
}

/// A name when the pool has none free: `Helper<n>`, the first number no resident has had.
fn numbered(r: &dyn Reader) -> Result<(String, String)> {
    for n in 1..=100_000u32 {
        let given = format!("Helper{n}");
        if r.residents_named(&given)?.is_empty() {
            return Ok((given.clone(), given));
        }
    }
    Err(Error::internal("no numbered name is free"))
}

fn full_name(given: &str, family: &str, generation: u32) -> String {
    const NUMERALS: [&str; 9] = ["", " II", " III", " IV", " V", " VI", " VII", " VIII", " IX"];
    format!("{given} {family}{}", NUMERALS[(generation as usize - 1).min(8)])
}

/// Names a subagent's run once: its resident if it has one, else a new name minted now (`resident.named`).
pub fn mint(tx: &mut dyn Tx, ctx: &Ctx, run: &Run) -> Result<Resident> {
    let agent = run.agent_id.as_deref().ok_or_else(|| Error::internal("only a subagent's run is named"))?;
    if let Some(res) = tx.resident_by_agent(agent)? {
        return Ok(res);
    }
    let session = run.session_id.clone().ok_or_else(|| Error::internal("a subagent's run has a session"))?;
    let (name, full) = match choose(&*tx, agent, ctx.now) {
        Ok(chosen) => chosen,
        Err(_) => numbered(&*tx)?,
    };
    let id = helper_id(agent);
    let handle = names::legacy_handle(&*tx, run)?;
    let ev = ctx.event(ty::RESIDENT_NAMED).subject(id.as_str()).dedupe(format!("resident.named:{agent}")).data(json!({
        "kind": ResidentKind::Helper.as_str(),
        "name": name,
        "full_name": full,
        "handle": handle,
        "role": names::role(run),
        "session_id": session,
        "agent_id": agent,
    }));
    emit(tx, ctx, ev)?;
    tx.resident_by_agent(agent)?.ok_or_else(|| Error::internal("the new resident was not stored"))
}

/// The projection of `resident.named`.
pub fn project(tx: &mut dyn Tx, ev: &Event) -> Result<()> {
    let s = |k: &str| ev.data.get(k).and_then(serde_json::Value::as_str).map(str::to_string);
    let need = |k: &str| s(k).ok_or_else(|| Error::internal(format!("resident.named without data.{k}")));
    let res = Resident {
        id: ev.subject.clone().ok_or_else(|| Error::internal("resident.named without a subject"))?,
        kind: need("kind")?.parse()?,
        name: need("name")?,
        full_name: need("full_name")?,
        session_id: need("session_id")?,
        agent_id: s("agent_id"),
        role: s("role"),
        handle: need("handle")?,
        born_at: ev.ts,
        seq: ev.seq,
    };
    tx.put_resident(&res)
}

/// The living helpers called `name`, case-insensitively: what a bare `--to Mika` reaches.
pub fn living_named(r: &dyn Reader, name: &str, now: Ts) -> Result<Vec<Resident>> {
    let mut out = Vec::new();
    for res in r.residents_named(name)? {
        if life(r, &res, now)?.living() {
            out.push(res);
        }
    }
    Ok(out)
}

/// How a helper introduces itself: "Mika, Haru's builder".
pub fn introduce(res: &Resident, parent: &str) -> String {
    match res.role.as_deref() {
        Some(role) => format!("{}, {parent}'s {role}", res.name),
        None => format!("{}, of {parent}", res.name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(h: u64) -> Ts {
        Ts::from_unix_ms(1_800_000_000_000).plus(Duration::from_secs(h * 3600))
    }

    #[test]
    fn a_helper_parks_for_a_day_then_retires() {
        assert_eq!(life_of(true, at(0), None, at(5)), Life::Live);
        assert_eq!(life_of(false, at(0), None, at(23)), Life::Parked { since: at(0) });
        assert_eq!(life_of(false, at(0), None, at(24)), Life::Retired { at: at(24) });
    }

    #[test]
    fn its_session_ending_retires_it_early() {
        assert_eq!(life_of(false, at(0), Some(at(2)), at(3)), Life::Retired { at: at(2) });
        assert_eq!(life_of(false, at(0), Some(at(2)), at(1)), Life::Parked { since: at(0) });
        assert_eq!(life_of(false, at(4), Some(at(2)), at(5)), Life::Retired { at: at(4) }, "never before it ended");
    }

    #[test]
    fn generations_number_the_full_name() {
        assert_eq!(full_name("Mika", "Okafor", 1), "Mika Okafor");
        assert_eq!(full_name("Mika", "Okafor", 2), "Mika Okafor II");
    }
}
