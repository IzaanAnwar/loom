//! `loom work rekey`: moves items to another key, by id or a whole project. Each keeps its number while the key has
//! it free (`item_key::plan_ids`); its old id stays an alias, so links, branches, PR bodies and messages that name it
//! still reach it. It changes the id in every record, so the owner runs it.

use serde::Serialize;
use serde_json::json;

use crate::domain::event::ty;
use crate::domain::item_key::{self, ItemKeys};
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
    /// Items named that were already under the key.
    pub unchanged: Vec<String>,
}

pub fn rekey(tx: &mut dyn Tx, ctx: &Ctx, what: Rekey, to: &str, dry_run: bool) -> Result<RekeyReport> {
    let ctx = if dry_run {
        ctx.clone()
    } else {
        ctx.as_owner(&format!(
            "`loom work rekey` changes items' ids in every record, so the owner runs it from a terminal (this caller is {})",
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
    let items = match what {
        Rekey::Items(ids) => ids.iter().map(|id| need_work(&*tx, id)).collect::<Result<Vec<_>>>()?,
        Rekey::Project(name) => {
            item_key::project(ctx.cfg, name)?;
            let mut items = Vec::new();
            for w in tx.works(&WorkQuery::default())? {
                let in_project =
                    w.repo.as_deref().and_then(|r| item_key::project_of(ctx.cfg, r)).is_some_and(|(n, _)| n == name);
                if in_project && item_key::key_of(&w.id) != key && !super::team::is_team_outcome(&*tx, &w.id)? {
                    items.push(w);
                }
            }
            items
        }
    };
    let ids: Vec<String> = items.iter().map(|w| w.id.clone()).collect();
    let holder = |id: &str| tx.resolve_work_id(id);
    let planned = item_key::plan_ids(&ids, key, &holder, tx.max_item_number(key)? + 1)?;
    let unchanged = ids.iter().filter(|id| !planned.iter().any(|(from, _)| from == *id)).cloned().collect();
    let mut moves = Vec::new();
    for (from, to) in planned {
        let title = items.iter().find(|w| w.id == from).map(|w| w.title.clone()).unwrap_or_default();
        if !dry_run {
            tx.rekey_work(&from, &to, ctx.now)?;
            refresh_around(tx, &to)?;
            emit(
                tx,
                &ctx,
                ctx.event(ty::WORK_REKEYED).work(Some(&to)).subject(from.clone()).data(json!({"from": from, "to": to})),
            )?;
        }
        moves.push(RekeyMove { from, to, title });
    }
    Ok(RekeyReport { key: key.to_string(), dry_run, moves, unchanged })
}

/// The projections that name a moved item (its own, its dependents' blocked reasons, its children's and parent's
/// rollups) recomputed with its new id, as a replay of the log would.
fn refresh_around(tx: &mut dyn Tx, id: &str) -> Result<()> {
    let mut ids = vec![id.to_string()];
    ids.extend(tx.dependents(id)?);
    ids.extend(tx.works(&WorkQuery { parent_id: Some(id.to_string()), ..Default::default() })?.into_iter().map(|w| w.id));
    ids.extend(tx.work(id)?.and_then(|w| w.parent_id));
    for w in ids {
        crate::domain::project::refresh_work(tx, &w)?;
    }
    Ok(())
}
