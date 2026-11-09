//! Saved board views (filters, grouping, layout), shared by every browser on this laptop. UI state in `meta`,
//! not events: nothing derives from them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::domain::model::ViewLayout;
use crate::error::{Error, Result};
use crate::store::{Reader, Tx};

pub const KEY: &str = "ui.views";
const MAX_VIEWS: usize = 50;
const MAX_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedView {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub filters: BTreeMap<String, String>,
    #[serde(default)]
    pub group: String,
    pub layout: ViewLayout,
}

pub fn get(r: &dyn Reader) -> Result<Vec<SavedView>> {
    Ok(r.meta(KEY)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

pub fn put(tx: &mut dyn Tx, ctx: &Ctx, views: Vec<SavedView>) -> Result<Vec<SavedView>> {
    if !ctx.is_human() {
        return Err(Error::refused("saved views are the owner's"));
    }
    if views.len() > MAX_VIEWS {
        return Err(Error::usage(format!("at most {MAX_VIEWS} saved views")));
    }
    let mut ids = BTreeSet::new();
    for v in &views {
        let id_ok = !v.id.is_empty() && v.id.len() <= 64;
        if !id_ok || !ids.insert(v.id.as_str()) {
            return Err(Error::usage(format!("each view needs a unique id of 1 to 64 characters: {:?}", v.id)));
        }
        if v.name.trim().is_empty() || v.name.chars().count() > 80 {
            return Err(Error::usage("each view needs a name of 1 to 80 characters"));
        }
    }
    let text = serde_json::to_string(&views)?;
    if text.len() > MAX_BYTES {
        return Err(Error::usage("saved views are limited to 32 KB"));
    }
    tx.set_meta(KEY, &text)?;
    Ok(views)
}
