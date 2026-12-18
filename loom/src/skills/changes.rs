//! What a recorded change did: the skill's uses, asks and mistakes before it and after it.

use serde::Serialize;

use super::catalog::{Catalog, Target};
use super::history::Sessions;
use super::record::{Change, MistakeFact};
use super::turns::{Ask, resolved};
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
    /// Mistakes recorded with it loaded.
    pub mistakes: usize,
}

pub fn effect(c: &Change, cat: &Catalog, sessions: &Sessions, asks: &[Ask], mistakes: &[MistakeFact]) -> ChangeEffect {
    // An archived skill is no longer installed: the catalog keeps its id for this.
    let target = cat.by_skill_name(&c.skill, None).unwrap_or_else(|| Target::Gone(c.skill.clone()));
    let id = cat.id_of(&target);
    let period = |after: bool| {
        let side = |t: Ts| (t >= c.at) == after;
        let uses = sessions.values().flat_map(|s| resolved(cat, s)).filter(|(t, x)| side(*t) && *x == target).count();
        let mine: Vec<&Ask> = asks.iter().filter(|a| a.skill == id && side(a.at)).collect();
        Period {
            uses,
            asked: mine.len(),
            asked_not_used: mine.iter().filter(|a| !a.used).count(),
            mistakes: mistakes.iter().filter(|m| side(m.at) && m.skills.contains(&id)).count(),
        }
    };
    ChangeEffect { change: c.clone(), before: period(false), after: period(true) }
}
