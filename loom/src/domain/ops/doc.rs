//! CER-351: the documents agents opened for the owner in the board's reader, newest first.

use serde::Serialize;
use serde_json::json;

use crate::clock::Ts;
use crate::doc::Kind;
use crate::domain::event::ty;
use crate::error::Result;
use crate::store::{EventQuery, Reader, Tx};

use super::{Ctx, emit};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Opened {
    pub path: String,
    pub kind: Option<Kind>,
    pub opened_at: Ts,
    pub by: String,
    pub work_id: Option<String>,
}

pub fn opened(tx: &mut dyn Tx, ctx: &Ctx, path: &str, kind: Kind, work: Option<&str>) -> Result<()> {
    let work = work.map(|w| super::need_work(tx, w).map(|w| w.id)).transpose()?;
    let work = work.as_deref();
    emit(tx, ctx, ctx.event(ty::DOC_OPENED).subject(path).work(work).data(json!({ "kind": kind })))?;
    Ok(())
}

/// Each document once, at its newest opening.
pub fn recent(r: &dyn Reader, limit: usize) -> Result<Vec<Opened>> {
    let q =
        EventQuery { kinds: vec![ty::DOC_OPENED.into()], newest_first: true, limit: Some(500), ..Default::default() };
    let mut seen = std::collections::HashSet::new();
    Ok(r.events(&q)?
        .into_iter()
        .filter_map(|e| {
            let path = e.subject?;
            seen.insert(path.clone()).then(|| Opened {
                kind: serde_json::from_value(e.data["kind"].clone()).ok(),
                path,
                opened_at: e.ts,
                by: e.actor_id,
                work_id: e.work_id,
            })
        })
        .take(limit)
        .collect())
}
