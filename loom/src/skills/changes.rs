//! What a recorded change did: the skill's uses, asks and corrected turns before it and after it.

use serde::Serialize;

use super::catalog::{Catalog, Target, short_name};
use super::history::Sessions;
use super::record::Change;
use super::turns::{Ask, Turn, resolved};
use crate::clock::Ts;

/// A recorded change and the skill's numbers before and after it.
#[derive(Debug, Serialize)]
pub struct ChangeEffect {
    #[serde(flatten)]
    pub change: Change,
    pub before: Period,
    pub after: Period,
}

#[derive(Debug, Default, Serialize)]
pub struct Period {
    pub uses: usize,
    pub asked: usize,
    pub asked_not_used: usize,
    pub turns: usize,
    pub corrected: usize,
}

pub fn effect(c: &Change, cat: &Catalog, sessions: &Sessions, asks: &[Ask], turns: &[Turn]) -> ChangeEffect {
    // An archived skill is no longer installed: its earlier invocations are found by name.
    let target = cat.by_skill_name(&c.skill).unwrap_or_else(|| Target::Gone(c.skill.clone()));
    let short = short_name(&c.skill).to_string();
    let period = |after: bool| {
        let side = |t: Ts| (t >= c.at) == after;
        let uses = sessions.values().flat_map(|s| resolved(cat, s)).filter(|(t, x)| side(*t) && *x == target).count();
        let mine: Vec<&Ask> = asks.iter().filter(|a| a.skill == short && side(a.at)).collect();
        let with: Vec<&Turn> = turns.iter().filter(|t| side(t.at) && t.skills.contains(&target)).collect();
        Period {
            uses,
            asked: mine.len(),
            asked_not_used: mine.iter().filter(|a| !a.used).count(),
            turns: with.len(),
            corrected: with.iter().filter(|t| t.corrected).count(),
        }
    };
    ChangeEffect { change: c.clone(), before: period(false), after: period(true) }
}
