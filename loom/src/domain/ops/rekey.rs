//! `loom work rekey`: shows items under another key, by id or a whole project. Each keeps its number while the key
//! has it free (`item_key::plan_ids`). An item keeps the id it was created with in every record and event; the rekey
//! gives it a label (`store::label`), and every label it ever had keeps naming it, so links, branches, PR bodies and
//! messages that name it still reach it and nothing is rewritten.

use serde::Serialize;
use serde_json::json;

use crate::domain::event::ty;
use crate::domain::item_key::{self, ItemKeys, Labels};
use crate::domain::model::Work;
use crate::error::{Error, Result};
use crate::store::{Tx, WorkQuery};

use super::{Ctx, emit, need_work};

/// Which items move.
pub enum Rekey<'a> {
    Items(&'a [String]),
    /// Every item of the project's repos not already under the target key.
    Project(&'a str),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RekeyMove {
    pub from: String,
    pub to: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RekeyReport {
    pub key: String,
    pub dry_run: bool,
    pub moves: Vec<RekeyMove>,
    /// Items named that were already under the key, by their label.
    pub unchanged: Vec<String>,
}

pub fn rekey(tx: &mut dyn Tx, ctx: &Ctx, what: Rekey, to: &str, dry_run: bool) -> Result<RekeyReport> {
    let ctx = if dry_run {
        ctx.clone()
    } else {
        ctx.as_owner(&format!(
            "`loom work rekey` changes the ids people see for items, so the owner runs it from a terminal (this caller is {})",
            ctx.actor.id
        ))?
    };
    let configured = ItemKeys::of(ctx.cfg);
    let key = configured.canonical(to).ok_or_else(|| {
        Error::usage(format!(
            "{to} is not a configured key ({}): give a project that key in [work.projects] first",
            configured.keys().join(", ")
        ))
    })?;
    super::team::refuse_hub_key(&*tx, key)?;
    let labels = Labels::load(&*tx)?;
    let items = match what {
        Rekey::Items(ids) => ids.iter().map(|id| need_work(&*tx, id)).collect::<Result<Vec<_>>>()?,
        Rekey::Project(name) => {
            item_key::project(ctx.cfg, name)?;
            let mut items = Vec::new();
            for w in tx.works(&WorkQuery::default())? {
                let in_project =
                    w.repo.as_deref().and_then(|r| item_key::project_of(ctx.cfg, r)).is_some_and(|(n, _)| n == name);
                let under_key = item_key::key_of(labels.show(&w.id)).eq_ignore_ascii_case(key);
                if in_project && !under_key && !super::team::is_team_outcome(&*tx, &w.id)? {
                    items.push(w);
                }
            }
            items
        }
    };
    let shown: Vec<String> = items.iter().map(|w| labels.show(&w.id).to_string()).collect();
    // An item already under the key by its first id is home: a move there returns it to that id, never a new label.
    let home = |w: &Work| item_key::key_of(&w.id).eq_ignore_ascii_case(key);
    let away: Vec<String> =
        items.iter().zip(&shown).filter(|(w, _)| !home(w)).map(|(_, label)| label.clone()).collect();
    // Who holds a number under the key, in any spelling, by the label it is shown with: an item's own earlier label
    // is free to it.
    let holder = |label: &str| -> Result<Option<String>> {
        let Some(n) = item_key::number_of(label) else { return Ok(None) };
        Ok(tx.number_holder(key, n)?.map(|id| labels.show(&id).to_string()))
    };
    let planned = item_key::plan_ids(&away, key, &holder, tx.max_item_number(key)? + 1)?;
    let mut moves = Vec::new();
    let mut unchanged = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for (w, from) in items.iter().zip(&shown) {
        if seen.contains(&w.id.as_str()) {
            continue;
        }
        seen.push(&w.id);
        let to = if home(w) {
            (*from != w.id).then(|| w.id.clone())
        } else {
            planned.iter().find(|(f, _)| f == from).map(|(_, to)| to.clone())
        };
        let Some(to) = to else {
            unchanged.push(from.clone());
            continue;
        };
        if !dry_run {
            let n = item_key::number_of(&to).ok_or_else(|| Error::internal(format!("{to} has no number")))?;
            let label = ctx.event(ty::WORK_REKEYED).work(Some(&w.id)).subject(w.id.clone());
            emit(tx, &ctx, label.data(json!({"label": to, "n": n})))?;
        }
        moves.push(RekeyMove { from: from.clone(), to, title: w.title.clone() });
    }
    Ok(RekeyReport { key: key.to_string(), dry_run, moves, unchanged })
}
